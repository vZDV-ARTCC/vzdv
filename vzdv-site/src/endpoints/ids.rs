//! Endpoints for the integrated IDS.

use crate::{
    endpoints::{
        ids_layout,
        ids_ntml::{self, NtmlView},
        ids_presets::TRACON_PRESETS,
        ids_routes::{self, PlanCheck, RouteChecks},
        ids_traffic::{
            AirportMatcher, AirportPlan, Feed, FeedRead, FlightPlanCounts, ListedPlan, TrafficState,
        },
    },
    flashed_messages,
    shared::{AppError, AppState, CacheEntry, SESSION_USER_INFO_KEY, UserInfo},
    vatis_jwt::Verdict,
};
use axum::{
    Router,
    extract::{DefaultBodyLimit, Json as JsonE, Path, Query, State, rejection::QueryRejection},
    http::HeaderMap,
    response::{Html, IntoResponse, Json as JsonR, Redirect, Response},
    routing::{get, post},
};
use chrono::{DateTime, TimeDelta, Utc};
use itertools::Itertools;
use log::{debug, error, warn};
use minijinja::context;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{
        Arc, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, Notify, RwLock};
use tower_sessions::Session;
use vzdv::{
    aviation::{AirportWeather, MetarPart, highlight_metar, is_variable_wind},
    config::{Airport, ConfigIDS, VatisJwtMode},
    ids::{
        AirportProcedure, ArrGate, AtisType, DepCorridor, FlowSide, FlowSource, NO_RULE,
        ResolvedFlow, arrival_landings, ids_ident,
    },
    ids_documents::EXTERNAL_KEY,
    runways::{AirportRunways, ChoiceReason, HeadingSource, RunwayInUse, Wind},
    sql::{self, Atis, Resource},
    vatsim::feed::{self, FEED_TTL},
};

/// Longest accepted text field in a vATIS update.
const MAX_ATIS_TEXT: usize = 8 * 1024;
/// How long a fresh vATIS update counts as online before the VATSIM feed lists the station.
const ATIS_GRACE: TimeDelta = TimeDelta::minutes(5);
pub(super) const FEED_CACHE_KEY: &str = "VATSIM_FEED_IDS";

/// An IDS update POSTed by vATIS. Its client-side timestamp is ignored.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VatisUpdate {
    facility: String,
    #[serde(default)]
    preset: String,
    #[serde(default)]
    atis_letter: String,
    atis_type: AtisType,
    airport_conditions: Option<String>,
    notams: Option<String>,
    text_atis: Option<String>,
    version: Option<String>,
}

impl VatisUpdate {
    /// vATIS sends an update with no letter or preset when the station disconnects.
    fn is_disconnect(&self) -> bool {
        self.atis_letter.is_empty() && self.preset.is_empty()
    }

    fn problem(&self) -> Option<&'static str> {
        let mut letter = self.atis_letter.chars();
        if !matches!((letter.next(), letter.next()), (Some('A'..='Z'), None)) {
            return Some("ATIS letter must be a single letter");
        }
        if self.preset.is_empty() || self.preset.len() > 100 {
            return Some("preset must be 1-100 characters");
        }
        let too_long = [&self.airport_conditions, &self.notams, &self.text_atis]
            .iter()
            .any(|text| text.as_ref().is_some_and(|t| t.len() > MAX_ATIS_TEXT));
        too_long.then_some("ATIS text is too long")
    }
}

/// Most characters of an unconfigured facility that [`facility_for_log`] keeps.
const FACILITY_LOG_CHARS: usize = 16;

/// How the log names a vATIS update's facility that isn't in `ids.json`: at
/// most [`FACILITY_LOG_CHARS`] characters of what was sent, each one that
/// isn't an ASCII letter, digit, `_` or `-` shown as `?`, plus the length
/// in bytes of what was sent if it was cut.
fn facility_for_log(raw: &str) -> String {
    let shown: String = raw
        .chars()
        .take(FACILITY_LOG_CHARS)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '?'
            }
        })
        .collect();
    if raw.chars().count() > FACILITY_LOG_CHARS {
        format!("{shown:?} (cut from {} bytes)", raw.len())
    } else {
        format!("{shown:?}")
    }
}

/// Check vATIS's token according to the configured mode, returning the status
/// to respond with if the update is rejected. `facility` names the facility
/// in the log: its key in `ids.json`, or [`facility_for_log`].
async fn check_vatis_token(
    state: &AppState,
    headers: &HeaderMap,
    facility: &str,
) -> Option<StatusCode> {
    let mode = state.config.ids.vatis_jwt;
    if mode == VatisJwtMode::Off {
        return None;
    }
    let verdict = state.vatis_keys.verify(headers).await;
    if verdict == Verdict::Valid {
        return None;
    }
    if mode == VatisJwtMode::Enforce {
        warn!("Rejected vATIS update for {facility}: {verdict:?}");
        return Some(StatusCode::UNAUTHORIZED);
    }
    warn!("Accepting vATIS update for {facility} despite failed token check: {verdict:?}");
    None
}

/// Receive HTTP POST events from vATIS being ran by facility controllers.
///
/// Each station's latest update replaces its previous one.
async fn receive_vatis_post(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    JsonE(update): JsonE<VatisUpdate>,
) -> Result<StatusCode, AppError> {
    // Only the facility's key in ids.json is logged and stored; an unconfigured
    // facility is logged in its sanitized form.
    let facility = state
        .ids_config
        .0
        .get_key_value(&update.facility.to_uppercase())
        .map(|(key, _)| key.as_str());
    let label = facility.map_or_else(|| facility_for_log(&update.facility), str::to_string);
    if let Some(status) = check_vatis_token(&state, &headers, &label).await {
        return Ok(status);
    }
    let Some(facility) = facility else {
        debug!("Ignoring vATIS update for unconfigured facility {label}");
        return Ok(StatusCode::UNPROCESSABLE_ENTITY);
    };
    if update.is_disconnect() {
        sqlx::query(sql::DELETE_ATIS_FOR)
            .bind(facility)
            .bind(update.atis_type)
            .execute(&state.db)
            .await?;
        debug!("{facility} {:?} ATIS disconnected", update.atis_type);
    } else {
        if let Some(problem) = update.problem() {
            warn!("Rejected vATIS update for {facility}: {problem}");
            return Ok(StatusCode::UNPROCESSABLE_ENTITY);
        }
        sqlx::query(sql::UPSERT_ATIS_ENTRY)
            .bind(facility)
            .bind(&update.preset)
            .bind(&update.atis_letter)
            .bind(update.atis_type)
            .bind(update.airport_conditions.unwrap_or_default())
            .bind(update.notams.unwrap_or_default())
            .bind(Utc::now())
            .bind(update.version.unwrap_or_default())
            .bind(update.text_atis.unwrap_or_default())
            .execute(&state.db)
            .await?;
        debug!("New ATIS data stored for {facility}");
    }
    state.ids_cache.invalidate();
    Ok(StatusCode::OK)
}

async fn show_atis_data(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Response, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Err(status) = roster_access(&user_info) {
        return Ok(access_denied(status));
    }
    let data: Vec<Atis> = sqlx::query_as(sql::GET_ALL_ATIS_ENTRIES)
        .fetch_all(&state.db)
        .await?;
    Ok(JsonR(data).into_response())
}

/// The VATSIM v3 data feed, from the process's shared reader. The feed
/// types of `vatsim_utils` leave out the prefiles, so it is parsed here.
async fn fetch_feed() -> anyhow::Result<Feed> {
    let read = feed::feed().read().await?;
    if read.stale {
        anyhow::bail!("the VATSIM data feed could not be read lately");
    }
    Ok(serde_json::from_slice(read.snapshot.body())?)
}

/// The online ATISes and the airports flight plans touch, from the VATSIM
/// data feed, read at most once per [`FEED_TTL`]. `None` if the feed can't
/// be read.
async fn read_feed(state: &AppState) -> Option<FeedRead> {
    let cache_key = FEED_CACHE_KEY.to_string();
    if let Some(cached) = state.cache.get(&cache_key)
        && cached.inserted.elapsed() < FEED_TTL
    {
        return serde_json::from_str(&cached.data).ok();
    }
    let feed = match tokio::time::timeout(Duration::from_secs(10), fetch_feed()).await {
        Ok(Ok(feed)) => feed,
        Ok(Err(e)) => {
            warn!("IDS traffic not updated: {e}");
            return None;
        }
        Err(_) => {
            warn!("Timed out reading the VATSIM data feed");
            return None;
        }
    };
    let matcher = AirportMatcher::new(&state.config.airports.all, &state.runways);
    let read = FeedRead::new(&feed, &matcher, Utc::now());
    debug!(
        "Read the VATSIM data feed: {} pilots, {} prefiles, {} ATIS; flight plans touch {} config airports: {}",
        read.pilots,
        read.prefiles,
        read.online_atis.len(),
        read.traffic.len(),
        read.describe_traffic()
    );
    if let Ok(json) = serde_json::to_string(&read) {
        state.cache.insert(cache_key, CacheEntry::new(json));
    }
    Some(read)
}

/// Drop ATISes whose station isn't on VATSIM, e.g. when vATIS crashed
/// without sending its disconnect update.
fn live_atis(atis: Vec<Atis>, online: Option<&HashSet<String>>, now: DateTime<Utc>) -> Vec<Atis> {
    let Some(online) = online else {
        return atis;
    };
    atis.into_iter()
        .filter(|a| {
            online.contains(&a.atis_type.callsign(&a.facility)) || now - a.timestamp < ATIS_GRACE
        })
        .collect()
}

/// An airport's runways and flow names for display.
#[derive(Debug, Clone, Serialize)]
struct FlowSummary {
    dep_rwys: String,
    arr_rwys: String,
    /// The flows as their vATIS presets name them (see [`FlowSide::name`]).
    dep_name: Option<String>,
    arr_name: Option<String>,
    /// For a converging arrival flow, the variant whose runways and gates are shown,
    /// like `SOUTH EAST VISUAL (MORE SOUTH)`. Only the gate table names it.
    arr_variant: Option<String>,
    dep_source: Option<FlowSource>,
    arr_source: Option<FlowSource>,
    /// Airport this one's flow was matched to (`tryMatch`).
    match_icao: Option<String>,
}

impl FlowSummary {
    fn new(procedure: &AirportProcedure, flow: &ResolvedFlow) -> Self {
        let rwys = |side: &Option<FlowSide>| {
            side.as_ref()
                .map(|side| vzdv::ids::sorted_rwy_names(&side.rwys).join(", "))
                .unwrap_or_default()
        };
        let matched = [&flow.dep, &flow.arr].iter().any(|side| {
            side.as_ref()
                .is_some_and(|s| s.source == FlowSource::Matched)
        });
        Self {
            dep_rwys: rwys(&flow.dep),
            arr_rwys: rwys(&flow.arr),
            dep_name: flow.dep_name().map(String::from),
            arr_name: flow.arr_name().map(String::from),
            arr_variant: flow.arr.as_ref().and_then(|side| side.variant.clone()),
            dep_source: flow.dep.as_ref().map(|side| side.source),
            arr_source: flow.arr.as_ref().map(|side| side.source),
            match_icao: procedure
                .try_match_icao()
                .filter(|_| matched)
                .map(String::from),
        }
    }
}

/// An airport's current weather for display.
#[derive(Debug, Clone, Serialize, Default)]
pub(crate) struct WeatherSummary {
    pub(crate) conditions: Option<String>,
    pub(crate) wind: Option<String>,
    pub(crate) altimeter: Option<String>,
    pub(crate) raw_metar: Option<String>,
    /// The METAR with its low ceilings and visibilities marked.
    pub(crate) metar_parts: Vec<MetarPart>,
}

impl WeatherSummary {
    pub(crate) fn new(weather: Option<&AirportWeather>) -> Self {
        let Some(weather) = weather else {
            return Self::default();
        };
        Self {
            conditions: weather.conditions.map(|c| format!("{c:?}")),
            wind: weather.wind.map(|wind @ (dir, mag, gust)| {
                // a variable wind's direction of 0 isn't a direction
                let dir = if is_variable_wind(wind) {
                    "VRB".to_string()
                } else {
                    format!("{dir:03}")
                };
                if gust > 0 {
                    format!("{dir}@{mag}G{gust}")
                } else {
                    format!("{dir}@{mag}")
                }
            }),
            altimeter: weather.altimeter.map(|a| format!("{a:.2}")),
            raw_metar: Some(weather.raw.clone()),
            metar_parts: highlight_metar(&weather.raw),
        }
    }
}

/// A single row in the IDS overview table.
#[derive(Debug, Clone, Serialize)]
struct IdsRow {
    icao: String,
    is_split: bool,
    #[serde(flatten)]
    flow: FlowSummary,
    #[serde(flatten)]
    weather: WeatherSummary,
    /// Weather-based flow, when it differs from an ATIS-selected one.
    suggestion: Option<String>,
    atis_info: String,
    issue: Option<String>,
    /// Whether the config lists the airport as towered.
    towered: bool,
    /// Whether a flight plan or prefile touches it in the latest feed read.
    has_traffic: bool,
    #[serde(flatten)]
    flight_plans: FlightPlanCounts,
    /// For an airport without a procedure, where its runways come from:
    /// "Estimated from the wind", or why there's no estimate.
    estimate_note: Option<String>,
}

/// A single row in the departure detail table.
#[derive(Debug, Clone, Serialize)]
struct DepRow {
    corridor: String,
    /// Departure corridor direction.
    direction: String,
    /// Runway for this corridor.
    rwy: String,
    /// Gate names assigned to this corridor.
    gates: Vec<String>,
}

/// A single row in the arrival-gate table: a gate of the current arrival flow and a
/// runway its arrivals land on. A gate whose STARs land on different runways has a
/// row for each.
#[derive(Debug, Clone, Serialize)]
struct ArrRow {
    /// Gate and runway, like `SW 35L`: unique in the table.
    key: String,
    /// The direction arrivals come in from (`NE`, `SE`, ...).
    gate: String,
    /// Runway these arrivals land on.
    rwy: String,
    /// The gate's STARs that land on this runway.
    stars: Vec<String>,
}

/// One online ATIS on the detail page.
#[derive(Debug, Clone, Serialize)]
struct AtisDetail {
    atis_type: AtisType,
    label: &'static str,
    letter: String,
    preset: String,
    /// Zulu time the update was received.
    received: String,
    age: String,
    airport_conditions: String,
    notams: String,
    text_atis: String,
}

/// Per-airport detail data passed to the template.
#[derive(Debug, Clone, Serialize)]
struct AirportDetail {
    icao: String,
    is_split: bool,
    #[serde(flatten)]
    flow: FlowSummary,
    #[serde(flatten)]
    weather: WeatherSummary,
    /// Weather-based flow.
    suggestion: Option<String>,
    /// Whether the suggestion differs from an ATIS-selected flow.
    suggestion_differs: bool,
    issue: Option<String>,
    #[serde(flatten)]
    flight_plans: FlightPlanCounts,
    /// The flight plans the counts count, for the table at the bottom of the
    /// page; `None` while the feed can't be read.
    plans: Option<Vec<AirportPlan>>,
    dep_rows: Vec<DepRow>,
    /// The gates of the current arrival flow, a row per gate and runway. Empty
    /// when `ids.json` gives the flow no gates; the page then hides the table.
    arr_rows: Vec<ArrRow>,
    atis: Vec<AtisDetail>,
}

/// An airport's details for a widget on the overview (vzdv-work#106): its [`AirportDetail`]
/// without its flight plans, which the page takes from the overview's own list (`plans`).
/// Nothing in it is worked out again.
#[derive(Debug, Serialize)]
struct WidgetDetail<'a> {
    icao: &'a str,
    is_split: bool,
    #[serde(flatten)]
    flow: &'a FlowSummary,
    #[serde(flatten)]
    weather: &'a WeatherSummary,
    suggestion: &'a Option<String>,
    suggestion_differs: bool,
    issue: &'a Option<String>,
    #[serde(flatten)]
    flight_plans: FlightPlanCounts,
    dep_rows: &'a [DepRow],
    arr_rows: &'a [ArrRow],
    atis: &'a [AtisDetail],
}

impl<'a> WidgetDetail<'a> {
    fn of(detail: &'a AirportDetail) -> Self {
        Self {
            icao: &detail.icao,
            is_split: detail.is_split,
            flow: &detail.flow,
            weather: &detail.weather,
            suggestion: &detail.suggestion,
            suggestion_differs: detail.suggestion_differs,
            issue: &detail.issue,
            flight_plans: detail.flight_plans,
            dep_rows: &detail.dep_rows,
            arr_rows: &detail.arr_rows,
            atis: &detail.atis,
        }
    }
}

/// The most airport widgets a controller's page has (vzdv-work#106; the decision record's
/// Decision 4): the poll carries at most this many airports' details, and a layout holds at
/// most this many widgets.
pub(crate) const MAX_WIDGETS: usize = 4;

/// The airports a widget may show: those with a procedure in `ids.json`, the airports with the
/// full airport page (the design's Q2).
pub(crate) fn widget_airport(ids_config: &ConfigIDS, icao: &str) -> bool {
    ids_config.0.contains_key(icao)
}

/// The overview poll's question: `?airports=KASE,KEGE` asks for those airports' widget details too.
#[derive(Debug, Deserialize)]
struct DataQuery {
    airports: Option<String>,
}

/// The airports a poll asks details for, in its order: each one a widget may show, each once,
/// at most [`MAX_WIDGETS`]; none for an empty or missing list. Else why not.
fn asked_airports<'q>(
    ids_config: &ConfigIDS,
    list: Option<&'q str>,
) -> Result<Vec<&'q str>, String> {
    let Some(list) = list.filter(|list| !list.is_empty()) else {
        return Ok(Vec::new());
    };
    let asked: Vec<&str> = list.split(',').collect();
    if asked.len() > MAX_WIDGETS {
        return Err(format!(
            "{} airports is more than {MAX_WIDGETS}.",
            asked.len()
        ));
    }
    for (i, icao) in asked.iter().enumerate() {
        if !widget_airport(ids_config, icao) {
            // only a short plain form of what was sent goes back
            let shown: String = icao
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .take(8)
                .collect();
            return Err(format!(
                "{shown} is not an airport with details in the IDS."
            ));
        }
        if asked[..i].contains(icao) {
            return Err(format!("{icao} is asked for twice."));
        }
    }
    Ok(asked)
}

/// The one airport whose departure corridor and arrival gate tables the overview
/// shows, as its own page does (vzdv-work#46).
const GATE_PANEL_AIRPORT: &str = "KDEN";

/// [`GATE_PANEL_AIRPORT`]'s gates on the overview: the flows and the departure and
/// arrival rows of its [`AirportDetail`], as its own page has them, in the same order.
/// Nothing in it is worked out again.
#[derive(Debug, Clone, Serialize)]
struct GatePanel {
    icao: String,
    dep_name: Option<String>,
    arr_name: Option<String>,
    arr_variant: Option<String>,
    dep_rows: Vec<DepRow>,
    arr_rows: Vec<ArrRow>,
}

impl GatePanel {
    fn of(detail: &AirportDetail) -> Self {
        Self {
            icao: detail.icao.clone(),
            dep_name: detail.flow.dep_name.clone(),
            arr_name: detail.flow.arr_name.clone(),
            arr_variant: detail.flow.arr_variant.clone(),
            dep_rows: detail.dep_rows.clone(),
            arr_rows: detail.arr_rows.clone(),
        }
    }
}

pub(super) fn zulu(time: DateTime<Utc>) -> String {
    time.format("%H%MZ").to_string()
}

pub(super) fn age(since: DateTime<Utc>, now: DateTime<Utc>) -> String {
    match (now - since).num_minutes().max(0) {
        0 => "just now".to_string(),
        minutes @ 1..=59 => format!("{minutes} min ago"),
        minutes => format!("{}h {:02}m ago", minutes / 60, minutes % 60),
    }
}

/// Describe a flow, e.g. "SOUTH VMC" or "D SOUTH EAST / A SOUTH EAST".
fn describe(flow: &ResolvedFlow, is_split: bool) -> Option<String> {
    if !is_split {
        return flow.dep_name().map(String::from);
    }
    if flow.dep.is_none() && flow.arr.is_none() {
        return None;
    }
    Some(format!(
        "D {} / A {}",
        flow.dep_name().unwrap_or("—"),
        flow.arr_name().unwrap_or("—")
    ))
}

/// Whether an ATIS-selected side differs from the weather-based suggestion.
fn atis_disagrees(current: &ResolvedFlow, suggested: &ResolvedFlow) -> bool {
    let differs = |side: &Option<FlowSide>, suggested: Option<&str>| {
        side.as_ref().is_some_and(|side| {
            side.source == FlowSource::Atis && suggested.is_some_and(|s| s != side.name)
        })
    };
    differs(&current.dep, suggested.dep_name()) || differs(&current.arr, suggested.arr_name())
}

/// Build the departure rows by resolving each corridor name against the
/// airport's `dep_corridors` definition (validated when the config loads).
fn build_dep_rows(side: &FlowSide, dep_corridors: &HashMap<String, DepCorridor>) -> Vec<DepRow> {
    let mut rows: Vec<_> = side
        .rwys
        .iter()
        .flat_map(|(rwy, corridors)| corridors.iter().map(move |corridor| (rwy, corridor)))
        .filter_map(|(rwy, corridor)| {
            let info = dep_corridors.get(corridor)?;
            Some(DepRow {
                corridor: corridor.clone(),
                direction: info.direction.clone(),
                rwy: rwy.clone(),
                gates: info.gates.clone(),
            })
        })
        .collect();
    rows.sort_by(|a, b| {
        a.direction
            .cmp(&b.direction)
            .then_with(|| a.rwy.cmp(&b.rwy))
            .then_with(|| a.corridor.cmp(&b.corridor))
    });
    rows
}

/// Build the arrival rows: one for each gate and runway the flow lands its STARs on,
/// with those STARs, from the airport's `arr_gates` (validated when the config
/// loads). A flow without gates has no rows.
fn build_arr_rows(side: &FlowSide, arr_gates: &HashMap<String, ArrGate>) -> Vec<ArrRow> {
    arrival_landings(&side.rwys, arr_gates)
        .into_iter()
        .map(|landing| ArrRow {
            key: format!("{} {}", landing.gate, landing.rwy),
            gate: landing.gate,
            rwy: landing.rwy,
            stars: landing.stars,
        })
        .collect()
}

/// What the IDS knows about the facility's airports, fixed at start-up.
struct Facility<'a> {
    procedures: &'a ConfigIDS,
    /// `[airports] all`.
    airports: &'a [Airport],
    /// By config code.
    runways: &'a BTreeMap<String, AirportRunways>,
}

impl<'a> Facility<'a> {
    fn of(state: &'a AppState) -> Self {
        Self {
            procedures: &state.ids_config,
            airports: &state.config.airports.all,
            runways: &state.runways,
        }
    }

    /// The config airport with this IDS identifier.
    fn airport(&self, ident: &str) -> Option<&'a Airport> {
        self.airports.iter().find(|a| ids_ident(&a.code) == ident)
    }

    /// Config airports without a procedure, with their IDS identifiers.
    fn without_procedure(&self) -> impl Iterator<Item = (String, &'a Airport)> {
        self.airports
            .iter()
            .map(|airport| (ids_ident(&airport.code), airport))
            .filter(|(ident, _)| !self.procedures.0.contains_key(ident))
    }
}

/// The runway the wind favors at an airport without a procedure, for display.
#[derive(Debug, Clone, Serialize)]
struct RunwayEstimate {
    /// The end the wind favors, like "26", or a whole runway, like "08/26",
    /// when it favors neither end.
    runway: String,
    /// The wind the choice was made from, like "260° at 15 kt" or, for a
    /// variable wind, "VRB at 5 kt".
    wind: String,
    /// Why this runway, like "Most headwind"; `None` for a light wind or one
    /// straight across the runway, which show the wind alone.
    basis: Option<String>,
    /// Like "Headwind 15 kt" or "Tailwind 2 kt"; `None` for a whole runway.
    along: Option<String>,
    /// Like "Crosswind 4 kt".
    crosswind: Option<String>,
    /// The chosen end's heading, like "263° true".
    heading: Option<String>,
    /// Where that heading came from, like "from OurAirports".
    heading_source: Option<String>,
}

impl RunwayEstimate {
    fn new(choice: &RunwayInUse) -> Self {
        let wind = match choice.wind {
            Wind::Calm => "Calm".to_string(),
            Wind::Variable { speed_kt } => format!("VRB at {speed_kt} kt"),
            Wind::From {
                direction_true,
                speed_kt,
            } => format!("{direction_true:03}° at {speed_kt} kt"),
        };
        let basis = match choice.reason {
            ChoiceReason::Headwind => Some("Most headwind"),
            ChoiceReason::Calm => Some("Calm wind: the longest runway"),
            ChoiceReason::Variable => Some("Variable wind: the longest runway"),
            // the wind alone, without a reason
            ChoiceReason::Light | ChoiceReason::Crosswind => None,
        };
        let end = choice.end.as_ref();
        Self {
            runway: choice.runway.clone(),
            wind,
            basis: basis.map(str::to_string),
            along: end.map(|end| {
                // whole knots; a fraction of a knot of tailwind is no tailwind
                let knots = end.headwind_kt.round() as i64;
                if knots < 0 {
                    format!("Tailwind {} kt", -knots)
                } else {
                    format!("Headwind {knots} kt")
                }
            }),
            crosswind: end.map(|end| format!("Crosswind {} kt", end.crosswind_kt.round() as i64)),
            heading: end.map(|end| match end.heading_source {
                HeadingSource::RunwayNumber => format!("{:03.0}° magnetic", end.heading_true),
                _ => format!("{:03.0}° true", end.heading_true),
            }),
            heading_source: end.map(|end| {
                match end.heading_source {
                    HeadingSource::File => "from OurAirports",
                    HeadingSource::Thresholds => "from the runway threshold positions",
                    HeadingSource::RunwayNumber => {
                        "from the runway number; magnetic, not converted to true"
                    }
                }
                .to_string()
            }),
        }
    }
}

/// The page of an airport without a procedure.
#[derive(Debug, Clone, Serialize)]
struct EstimateDetail {
    icao: String,
    name: String,
    location: String,
    towered: bool,
    has_traffic: bool,
    #[serde(flatten)]
    flight_plans: FlightPlanCounts,
    /// As on the page of an airport with a procedure.
    plans: Option<Vec<AirportPlan>>,
    #[serde(flatten)]
    weather: WeatherSummary,
    runway: Option<RunwayEstimate>,
    /// "Estimated from the wind", or why there's no estimate.
    estimate_note: String,
}

/// Estimate the runway in use at an airport without a procedure.
fn estimate(
    ident: String,
    airport: &Airport,
    runways: Option<&AirportRunways>,
    weather: Option<&AirportWeather>,
    traffic: &TrafficState,
) -> EstimateDetail {
    let choice = runways.and_then(|r| r.runway_in_use_from_metar(weather?.wind));
    let estimate_note = match (runways, weather, &choice) {
        (_, _, Some(_)) => "Estimated from the wind",
        (None, _, None) => "No runway data",
        (Some(_), None, None) => "No METAR to estimate from",
        (Some(_), Some(w), None) if w.wind.is_none() => "No wind in the METAR",
        (Some(_), Some(_), None) => "No usable runway data",
    };
    EstimateDetail {
        icao: ident,
        name: airport.name.clone(),
        location: airport.location.clone(),
        towered: airport.towered,
        has_traffic: traffic.has_traffic(&airport.code),
        flight_plans: traffic.counts(&airport.code),
        plans: traffic.plans_at(&airport.code),
        weather: WeatherSummary::new(weather),
        runway: choice.as_ref().map(RunwayEstimate::new),
        estimate_note: estimate_note.to_string(),
    }
}

impl EstimateDetail {
    fn row(&self) -> IdsRow {
        let runway = self
            .runway
            .as_ref()
            .map(|r| r.runway.clone())
            .unwrap_or_default();
        IdsRow {
            icao: self.icao.clone(),
            is_split: false,
            flow: FlowSummary {
                dep_rwys: runway.clone(),
                arr_rwys: runway,
                dep_name: None,
                arr_name: None,
                arr_variant: None,
                dep_source: None,
                arr_source: None,
                match_icao: None,
            },
            weather: self.weather.clone(),
            suggestion: None,
            atis_info: "—".to_string(),
            issue: None,
            towered: self.towered,
            has_traffic: self.has_traffic,
            flight_plans: self.flight_plans,
            estimate_note: Some(self.estimate_note.clone()),
        }
    }
}

/// Everything known about one airport while building a snapshot.
struct AirportState<'a> {
    icao: &'a str,
    towered: bool,
    has_traffic: bool,
    flight_plans: FlightPlanCounts,
    plans: Option<Vec<AirportPlan>>,
    procedure: &'a AirportProcedure,
    weather: Option<&'a AirportWeather>,
    flow: &'a ResolvedFlow,
    suggested: ResolvedFlow,
    /// The airport's ATISes, in `AtisType` order.
    atis: Vec<&'a Atis>,
}

impl AirportState<'_> {
    fn is_split(&self) -> bool {
        matches!(self.procedure, AirportProcedure::Split(_))
    }

    /// Every problem hit while resolving the flow, for the airport's own page.
    fn issue(&self) -> Option<String> {
        (!self.flow.issues.is_empty()).then(|| self.flow.issues.join("; "))
    }

    /// The problems the overview's row shows: all but [`NO_RULE`], which the Flow
    /// cell's dash already says (vzdv-work#67). The airport's own page keeps it.
    fn row_issue(&self) -> Option<String> {
        let issues: Vec<&str> = self
            .flow
            .issues
            .iter()
            .map(String::as_str)
            .filter(|issue| *issue != NO_RULE)
            .collect();
        (!issues.is_empty()).then(|| issues.join("; "))
    }

    fn row(&self) -> IdsRow {
        let atis_info = if self.atis.is_empty() {
            "No ATIS".to_string()
        } else {
            self.atis
                .iter()
                .map(|a| {
                    let label = match a.atis_type {
                        AtisType::Combined => "ATIS",
                        AtisType::Departure => "DEP",
                        AtisType::Arrival => "ARR",
                    };
                    format!("{label} {} {}", a.atis_letter, zulu(a.timestamp))
                })
                .join(", ")
        };
        IdsRow {
            icao: self.icao.to_string(),
            is_split: self.is_split(),
            flow: FlowSummary::new(self.procedure, self.flow),
            weather: WeatherSummary::new(self.weather),
            suggestion: atis_disagrees(self.flow, &self.suggested)
                .then(|| describe(&self.suggested, self.is_split()))
                .flatten(),
            atis_info,
            issue: self.row_issue(),
            towered: self.towered,
            has_traffic: self.has_traffic,
            flight_plans: self.flight_plans,
            estimate_note: None,
        }
    }

    fn detail(&self, now: DateTime<Utc>) -> AirportDetail {
        let (dep_rows, arr_rows) = match self.procedure {
            AirportProcedure::Split(proc) => (
                self.flow
                    .dep
                    .as_ref()
                    .map(|side| build_dep_rows(side, &proc.dep_corridors))
                    .unwrap_or_default(),
                self.flow
                    .arr
                    .as_ref()
                    .map(|side| build_arr_rows(side, &proc.arr_gates))
                    .unwrap_or_default(),
            ),
            // combined flows have no corridors or gates; the summary covers them
            AirportProcedure::Combined(_) => (Vec::new(), Vec::new()),
        };
        let atis = self
            .atis
            .iter()
            .map(|a| AtisDetail {
                atis_type: a.atis_type,
                label: match a.atis_type {
                    AtisType::Combined => "ATIS",
                    AtisType::Departure => "Departure ATIS",
                    AtisType::Arrival => "Arrival ATIS",
                },
                letter: a.atis_letter.clone(),
                preset: a.preset.clone(),
                received: zulu(a.timestamp),
                age: age(a.timestamp, now),
                airport_conditions: a.airport_conditions.clone(),
                notams: a.notams.clone(),
                text_atis: a.text_atis.clone(),
            })
            .collect();
        AirportDetail {
            icao: self.icao.to_string(),
            is_split: self.is_split(),
            flow: FlowSummary::new(self.procedure, self.flow),
            weather: WeatherSummary::new(self.weather),
            suggestion: describe(&self.suggested, self.is_split()),
            suggestion_differs: atis_disagrees(self.flow, &self.suggested),
            issue: self.issue(),
            flight_plans: self.flight_plans,
            plans: self.plans.clone(),
            dep_rows,
            arr_rows,
            atis,
        }
    }
}

const REFRESH_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Default)]
pub struct IdsCache {
    current: RwLock<Option<CachedSnapshot>>,
    /// Which airports without a procedure flight plans keep on the list.
    traffic: std::sync::Mutex<TrafficState>,
    /// Held while rebuilding so only one refresh runs at a time.
    refreshing: Mutex<()>,
    /// Set by vATIS updates so the next read rebuilds.
    dirty: AtomicBool,
    /// Wakes the refresh task early.
    changed: Notify,
}

impl IdsCache {
    /// Mark the snapshot stale and wake the refresh task.
    pub fn invalidate(&self) {
        self.dirty.store(true, Ordering::Release);
        self.changed.notify_one();
    }

    async fn fresh(&self) -> Option<Arc<IdsSnapshot>> {
        if self.dirty.load(Ordering::Acquire) {
            return None;
        }
        self.current
            .read()
            .await
            .as_ref()
            .filter(|entry| entry.inserted.elapsed() < REFRESH_INTERVAL)
            .map(|entry| entry.snapshot.clone())
    }

    async fn latest(&self) -> Option<Arc<IdsSnapshot>> {
        self.current
            .read()
            .await
            .as_ref()
            .map(|entry| entry.snapshot.clone())
    }
}

struct CachedSnapshot {
    inserted: Instant,
    snapshot: Arc<IdsSnapshot>,
    weather: Vec<AirportWeather>,
}

#[derive(Clone)]
pub(super) struct IdsSnapshot {
    pub(super) updated_at: DateTime<Utc>,
    pub(super) warning: Option<String>,
    /// Airports with a procedure and the listed ones without, in the table's
    /// default order: most flight plans first, then by identifier.
    rows: Vec<IdsRow>,
    /// Airports with a procedure.
    airports: HashMap<String, AirportDetail>,
    /// Every config airport without a procedure, listed or not.
    estimates: HashMap<String, EstimateDetail>,
    /// The flight plans the table's counts count, by callsign, for the list
    /// under it; `None` while the feed can't be read.
    pub(super) plans: Option<Vec<ListedPlan>>,
    /// The current flows of the airports with a procedure.
    pub(super) flows: HashMap<String, ResolvedFlow>,
    /// What the route rules say about `plans`, for the route validation page.
    pub(super) routes: Arc<RouteChecks>,
    /// The NTML panel and log; `None` when the feed is off.
    ntml: Option<Arc<NtmlView>>,
}

impl IdsSnapshot {
    /// The overview's gate panel, from [`GATE_PANEL_AIRPORT`]'s detail; `None`
    /// if it has no procedure.
    fn gate_panel(&self) -> Option<GatePanel> {
        self.airports.get(GATE_PANEL_AIRPORT).map(GatePanel::of)
    }

    /// What the route rules say about each of `plans`, by key, for the
    /// overview's list and its card (vzdv-work#100).
    fn plan_checks(&self) -> BTreeMap<&str, &PlanCheck> {
        let plans = self.plans.iter().flatten();
        self.routes.of(plans.map(|plan| &plan.key))
    }

    /// The same for the flight plans on an airport's page.
    fn airport_plan_checks(&self, icao: &str) -> BTreeMap<&str, &PlanCheck> {
        let detail = self.airports.get(icao).map(|detail| &detail.plans);
        let plans = detail.or_else(|| self.estimates.get(icao).map(|detail| &detail.plans));
        let plans = plans.into_iter().flatten().flatten();
        self.routes.of(plans.map(|plan| &plan.key))
    }
}

fn build_snapshot(
    facility: &Facility,
    weather: &[AirportWeather],
    atis: &[Atis],
    traffic: &TrafficState,
    warning: Option<String>,
    now: DateTime<Utc>,
) -> IdsSnapshot {
    let config = facility.procedures;
    let weather_map: HashMap<String, &AirportWeather> = weather
        .iter()
        .map(|w| (format!("K{}", w.name), w))
        .collect();

    // airports without `tryMatch` first, so the ones matching them see their flows
    let mut flows: HashMap<String, ResolvedFlow> = HashMap::new();
    for (icao, procedure) in config
        .0
        .iter()
        .sorted_by_key(|(_, procedure)| procedure.try_match_icao().is_some())
    {
        let flow = procedure.resolve(icao, weather_map.get(icao).copied(), atis, &flows);
        flows.insert(icao.clone(), flow);
    }

    let mut rows = Vec::new();
    let mut airports = HashMap::new();
    for (icao, procedure) in &config.0 {
        let weather = weather_map.get(icao).copied();
        let config_airport = facility.airport(icao);
        // flight plans name config airports; this one has none if it isn't one
        let code = config_airport.map_or("", |a| a.code.as_str());
        let airport = AirportState {
            icao,
            towered: config_airport.is_some_and(|a| a.towered),
            has_traffic: traffic.has_traffic(code),
            flight_plans: traffic.counts(code),
            plans: traffic.plans_at(code),
            procedure,
            weather,
            flow: &flows[icao],
            suggested: procedure.resolve(icao, weather, &[], &flows),
            atis: atis
                .iter()
                .filter(|a| a.facility == *icao)
                .sorted_by_key(|a| a.atis_type)
                .collect(),
        };
        rows.push(airport.row());
        airports.insert(icao.clone(), airport.detail(now));
    }

    // METARs are keyed "K" and the station without its first letter
    let estimates: HashMap<String, EstimateDetail> = facility
        .without_procedure()
        .map(|(ident, airport)| {
            let detail = estimate(
                ident.clone(),
                airport,
                facility.runways.get(&airport.code),
                weather_map.get(&format!("K{}", airport.code)).copied(),
                traffic,
            );
            (ident, detail)
        })
        .collect();
    rows.extend(
        facility
            .without_procedure()
            .filter(|(_, airport)| traffic.listed(&airport.code))
            .filter_map(|(ident, _)| estimates.get(&ident).map(EstimateDetail::row)),
    );
    // the table's default order: total, highest first (unknown last), then by identifier
    rows.sort_by(|a, b| {
        b.flight_plans
            .total
            .cmp(&a.flight_plans.total)
            .then_with(|| a.icao.cmp(&b.icao))
    });
    IdsSnapshot {
        updated_at: now,
        warning,
        rows,
        airports,
        estimates,
        plans: traffic
            .flight_plans()
            .map(|plans| plans.iter().map(ListedPlan::of).collect()),
        flows,
        routes: Arc::default(),
        ntml: None,
    }
}

/// The NTML panel and log when the feed is on. If the stored messages can't
/// be read, the last ones built are kept.
async fn ntml_view(state: &AppState, now: DateTime<Utc>) -> Option<Arc<NtmlView>> {
    state.config.discord.ntml_channel_id()?;
    match ids_ntml::load(&state.db, now).await {
        Ok((posts, latest)) => {
            let facility = Facility::of(state);
            let idents: Vec<String> = facility
                .procedures
                .0
                .keys()
                .cloned()
                .chain(facility.without_procedure().map(|(ident, _)| ident))
                .collect();
            let idents: Vec<&str> = idents.iter().map(String::as_str).collect();
            Some(Arc::new(ids_ntml::view(&posts, latest, &idents, now)))
        }
        Err(e) => {
            error!("Could not read the NTML messages: {e}");
            let latest = state.ids_cache.latest().await;
            latest.and_then(|snapshot| snapshot.ntml.clone())
        }
    }
}

pub(super) async fn get_snapshot(state: &AppState) -> Result<Arc<IdsSnapshot>, AppError> {
    let cache = &state.ids_cache;
    if let Some(snapshot) = cache.fresh().await {
        return Ok(snapshot);
    }
    let _refreshing = match cache.refreshing.try_lock() {
        Ok(guard) => guard,
        Err(_) => {
            // another request is already rebuilding; don't wait on its METAR fetch
            if let Some(snapshot) = cache.latest().await {
                return Ok(snapshot);
            }
            cache.refreshing.lock().await
        }
    };
    if let Some(snapshot) = cache.fresh().await {
        return Ok(snapshot);
    }
    // cleared before reading so updates landing mid-rebuild trigger another
    cache.dirty.store(false, Ordering::Release);

    let atis: Vec<Atis> = match sqlx::query_as(sql::GET_ALL_ATIS_ENTRIES)
        .fetch_all(&state.db)
        .await
    {
        Ok(atis) => atis,
        Err(e) => {
            let mut current = cache.current.write().await;
            let Some(entry) = current.as_mut() else {
                return Err(e.into());
            };
            error!("Could not refresh IDS ATIS data: {e}");
            let mut snapshot = (*entry.snapshot).clone();
            snapshot.warning = Some(
                "IDS could not be refreshed; showing the last available snapshot.".to_string(),
            );
            entry.snapshot = Arc::new(snapshot);
            entry.inserted = Instant::now();
            return Ok(entry.snapshot.clone());
        }
    };
    let weather_result = tokio::time::timeout(
        Duration::from_secs(10),
        crate::shared::get_all_weather(state),
    )
    .await
    .map_err(anyhow::Error::from)
    .and_then(|result| result);
    let (weather, warning) = match weather_result {
        Ok(weather) => (weather, None),
        Err(e) => {
            error!("Could not refresh IDS weather: {e}");
            let weather = cache
                .current
                .read()
                .await
                .as_ref()
                .map(|entry| entry.weather.clone())
                .unwrap_or_default();
            let warning = if weather.is_empty() {
                "Weather unavailable; using ATIS where possible."
            } else {
                "Weather could not be refreshed; runway estimates use the last available weather."
            };
            (weather, Some(warning.to_string()))
        }
    };
    let now = Utc::now();
    let feed = read_feed(state).await;
    let traffic = {
        let mut traffic = cache.traffic.lock().unwrap_or_else(PoisonError::into_inner);
        // without a new read the list stays as it is, and the counts are unknown
        match &feed {
            Some(feed) => traffic.update(feed, state.config.ids.traffic_linger()),
            None => traffic.feed_unreadable(),
        }
        traffic.clone()
    };
    let atis = live_atis(atis, feed.as_ref().map(|feed| &feed.online_atis), now);
    let mut snapshot = build_snapshot(
        &Facility::of(state),
        &weather,
        &atis,
        &traffic,
        warning,
        now,
    );
    snapshot.ntml = ntml_view(state, now).await;
    snapshot.routes = Arc::new(ids_routes::check_plans(state, &snapshot).await);
    let snapshot = Arc::new(snapshot);
    *cache.current.write().await = Some(CachedSnapshot {
        inserted: Instant::now(),
        snapshot: snapshot.clone(),
        weather,
    });
    Ok(snapshot)
}

/// Rebuild the snapshot every minute, or right after a vATIS update.
pub async fn refresh_snapshots(state: Arc<AppState>) {
    loop {
        if let Err(e) = get_snapshot(&state).await {
            error!("Could not refresh IDS snapshot: {e}");
        }
        tokio::select! {
            _ = tokio::time::sleep(REFRESH_INTERVAL) => {}
            _ = state.ids_cache.changed.notified() => {}
        }
    }
}

pub(crate) fn roster_access(user_info: &Option<UserInfo>) -> Result<(), StatusCode> {
    match user_info {
        Some(user) if user.on_roster => Ok(()),
        Some(_) => Err(StatusCode::FORBIDDEN),
        None => Err(StatusCode::UNAUTHORIZED),
    }
}

pub(crate) fn access_denied(status: StatusCode) -> Response {
    (
        status,
        JsonR(json!({"error": "IDS access requires an active roster membership."})),
    )
        .into_response()
}

/// The overview's poll. With `?airports=KASE,KEGE` (vzdv-work#106; the decision record's
/// Decision 4, option A) it also carries those airports' widget details, `airports`, from the
/// same snapshot: no other request, database read or feed read for any number of widgets.
/// Without it, the answer is the one before #106.
async fn data_home(
    State(state): State<Arc<AppState>>,
    session: Session,
    query: Result<Query<DataQuery>, QueryRejection>,
) -> Result<Response, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Err(status) = roster_access(&user_info) {
        return Ok(access_denied(status));
    }
    let asked = query
        .map_err(|_| "Not a question this page asks.".to_string())
        .and_then(|Query(query)| {
            asked_airports(&state.ids_config, query.airports.as_deref())
                .map(|asked| asked.into_iter().map(String::from).collect::<Vec<_>>())
        });
    let asked = match asked {
        Ok(asked) => asked,
        Err(problem) => {
            return Ok(
                (StatusCode::BAD_REQUEST, JsonR(json!({ "error": problem }))).into_response(),
            );
        }
    };
    let snapshot = get_snapshot(&state).await?;
    let mut data = json!({
        "updated_at": snapshot.updated_at,
        "warning": snapshot.warning,
        "rows": snapshot.rows,
        "plans": snapshot.plans,
        "checks": snapshot.plan_checks(),
        "ntml": snapshot.ntml.as_ref().map(|view| &view.panel),
        "kden_gates": snapshot.gate_panel(),
        // from what the background task read: no request to the source here
        "weather_warnings": state.weather_warnings.list(Utc::now()),
    });
    if !asked.is_empty() {
        let details: BTreeMap<&str, Option<WidgetDetail>> = asked
            .iter()
            .map(|icao| {
                (
                    icao.as_str(),
                    snapshot.airports.get(icao).map(WidgetDetail::of),
                )
            })
            .collect();
        data["airports"] = json!(details);
    }
    Ok(JsonR(data).into_response())
}

async fn data_airport(
    State(state): State<Arc<AppState>>,
    session: Session,
    Path(icao): Path<String>,
) -> Result<Response, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Err(status) = roster_access(&user_info) {
        return Ok(access_denied(status));
    }
    let icao = icao.to_uppercase();
    let Some(page) = AirportPage::of(&state, &icao) else {
        return Ok((
            StatusCode::NOT_FOUND,
            JsonR(json!({"error": "Airport is not configured in the IDS."})),
        )
            .into_response());
    };
    let snapshot = get_snapshot(&state).await?;
    let mut data = json!({
        "updated_at": snapshot.updated_at,
        "warning": snapshot.warning,
    });
    match page {
        AirportPage::Procedure => data["detail"] = json!(snapshot.airports.get(&icao)),
        AirportPage::Estimate => data["estimate"] = json!(snapshot.estimates.get(&icao)),
    }
    data["checks"] = json!(snapshot.airport_plan_checks(&icao));
    Ok(JsonR(data).into_response())
}

/// Which page an airport has.
pub(super) enum AirportPage {
    /// An airport in `ids.json`.
    Procedure,
    /// Any other config airport: weather, a runway estimate and charts.
    Estimate,
}

impl AirportPage {
    pub(super) fn of(state: &AppState, icao: &str) -> Option<Self> {
        let facility = Facility::of(state);
        if facility.procedures.0.contains_key(icao) {
            Some(Self::Procedure)
        } else {
            facility.airport(icao).map(|_| Self::Estimate)
        }
    }
}

/// Show the detail page for a single airport.
async fn page_airport(
    State(state): State<Arc<AppState>>,
    session: Session,
    Path(icao): Path<String>,
) -> Result<Response, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if roster_access(&user_info).is_err() {
        return Ok(Redirect::to("/").into_response());
    }
    let icao = icao.to_uppercase();
    let Some(page) = AirportPage::of(&state, &icao) else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let snapshot = get_snapshot(&state).await?;
    let (name, detail) = match page {
        AirportPage::Procedure => (
            "ids/airport.jinja",
            minijinja::Value::from_serialize(snapshot.airports.get(&icao)),
        ),
        AirportPage::Estimate => (
            "ids/estimate.jinja",
            minijinja::Value::from_serialize(snapshot.estimates.get(&icao)),
        ),
    };
    // an IDS airport's page always has the section; another airport's only with an entry
    let (documents, external) =
        if matches!(page, AirportPage::Procedure) || state.ids_documents.0.contains_key(&icao) {
            let resources = resources(&state).await?;
            (
                airport_documents(&state, &icao, &resources),
                airport_documents(&state, EXTERNAL_KEY, &resources),
            )
        } else {
            (minijinja::Value::UNDEFINED, minijinja::Value::UNDEFINED)
        };
    let template = state.templates.get_template(name)?;
    let flashed_messages = flashed_messages::drain_flashed_messages(session).await?;
    let rendered = template.render(context! {
        user_info, flashed_messages, detail, documents, external,
        checks => snapshot.airport_plan_checks(&icao),
        updated_at => snapshot.updated_at.to_rfc3339(),
        updated_z => snapshot.updated_at.format("%H:%M:%SZ").to_string(),
        warning => snapshot.warning,
    })?;
    Ok(Html(rendered).into_response())
}

/// The facility's documents, from the resources page's table.
pub(super) async fn resources(state: &AppState) -> Result<Vec<Resource>, AppError> {
    Ok(sqlx::query_as(sql::GET_ALL_RESOURCES)
        .fetch_all(&state.db)
        .await?)
}

/// The airport's SOPs and LOAs among the resources, as `ids_documents.json`
/// lists them (or, for [`EXTERNAL_KEY`], ZDV's LOAs with the neighbouring
/// centers); a title that matches no resource is left out and logged.
fn airport_documents(state: &AppState, icao: &str, resources: &[Resource]) -> minijinja::Value {
    let documents = state.ids_documents.documents_for(icao, resources);
    for title in &documents.unknown {
        warn!("IDS documents for {icao}: no resource is titled \"{title}\"");
    }
    minijinja::Value::from_serialize(&documents.found)
}

/// Each airport's own SOPs and LOAs, by identifier, for the overview's dialog:
/// every airport in `ids.json`, and the mapping's other airports with a page.
fn all_airport_documents(state: &AppState, resources: &[Resource]) -> Vec<minijinja::Value> {
    let mapped = state
        .ids_documents
        .0
        .keys()
        .filter(|icao| AirportPage::of(state, icao).is_some());
    state
        .ids_config
        .0
        .keys()
        .chain(mapped)
        .unique()
        .sorted()
        .map(|icao| context! { icao, documents => airport_documents(state, icao, resources) })
        .collect()
}

/// Log, at start-up, the airports of `ids_documents.json` without an IDS page,
/// and the airports of `ids.json` without an entry in it.
pub fn warn_documents_gaps(state: &AppState) {
    let gaps = state
        .ids_documents
        .coverage_gaps(&state.ids_config, |icao| {
            AirportPage::of(state, icao).is_some()
        });
    for icao in &gaps.without_page {
        warn!("IDS documents lists {icao}, which has no IDS page");
    }
    for icao in &gaps.without_entry {
        warn!("IDS documents has no entry for {icao}, so it lists no SOPs or LOAs of its own");
    }
}

/// The list's filter choices for the overview and the route validation page: the
/// TRACON presets by name, with the IDS identifiers of their airports.
pub(super) fn filter_presets() -> (Vec<&'static str>, String) {
    let names = TRACON_PRESETS.iter().map(|preset| preset.name).collect();
    let idents: BTreeMap<&str, Vec<String>> = TRACON_PRESETS
        .iter()
        .map(|preset| {
            (
                preset.name,
                preset.codes.iter().map(|c| ids_ident(c)).collect(),
            )
        })
        .collect();
    (names, serde_json::to_string(&idents).unwrap_or_default())
}

/// Show the base IDS page.
async fn page_home(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Response, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if roster_access(&user_info).is_err() {
        return Ok(Redirect::to("/").into_response());
    }
    let snapshot = get_snapshot(&state).await?;
    let template = state.templates.get_template("ids/base.jinja")?;
    let flashed_messages = flashed_messages::drain_flashed_messages(session).await?;
    let (presets, presets_json) = filter_presets();
    let resources = resources(&state).await?;
    let documents = all_airport_documents(&state, &resources);
    let external = airport_documents(&state, EXTERNAL_KEY, &resources);
    // the controller's panel layout from their account, read once per page load (never in the poll)
    let account = match &user_info {
        Some(user) => Some(ids_layout::account_layout(&state.db, user.cid).await),
        None => None,
    };
    // the airports a widget may show (vzdv-work#106), for the Layout menu's "Airport details", and
    // whether one of them has corridor and gate tables (a split airport, KDEN): the widget's template
    // holds them only then
    let widget_airports: Vec<&String> = state.ids_config.0.keys().sorted().collect();
    let widget_gates = state
        .ids_config
        .0
        .values()
        .any(|procedure| matches!(procedure, AirportProcedure::Split(_)));
    let rendered = template.render(context! {
        user_info, flashed_messages, presets, presets_json, documents, external, account,
        widget_airports, widget_gates, max_widgets => MAX_WIDGETS,
        layout_presets => ids_layout::PRESETS,
        rows => snapshot.rows,
        plans => snapshot.plans,
        checks => snapshot.plan_checks(),
        ntml => snapshot.ntml.as_ref().map(|view| &view.panel),
        kden_gates => snapshot.gate_panel(),
        // as `/ids/data` has it: from what the background task read
        weather_warnings => state.weather_warnings.list(Utc::now()),
        updated_at => snapshot.updated_at.to_rfc3339(),
        updated_z => snapshot.updated_at.format("%H:%M:%SZ").to_string(),
        warning => snapshot.warning,
    })?;
    Ok(Html(rendered).into_response())
}

/// Show the full NTML log, or that the feed is off.
async fn page_ntml(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Response, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if roster_access(&user_info).is_err() {
        return Ok(Redirect::to("/").into_response());
    }
    let snapshot = get_snapshot(&state).await?;
    let template = state.templates.get_template("ids/ntml.jinja")?;
    let flashed_messages = flashed_messages::drain_flashed_messages(session).await?;
    let rendered = template.render(context! {
        user_info, flashed_messages,
        feed_on => snapshot.ntml.is_some(),
        lines => snapshot.ntml.as_ref().map(|view| &view.log),
        last_message => snapshot.ntml.as_ref().map(|view| &view.panel.last_message),
        updated_at => snapshot.updated_at.to_rfc3339(),
        updated_z => snapshot.updated_at.format("%H:%M:%SZ").to_string(),
        warning => snapshot.warning,
    })?;
    Ok(Html(rendered).into_response())
}

/// This file's routes and templates.
pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/ids", get(page_home))
        .route("/ids/data", get(data_home))
        .route("/ids/ntml", get(page_ntml))
        .route("/ids/routes", get(ids_routes::page_routes))
        .route("/ids/routes/flights", get(ids_routes::page_routes_flights))
        .route("/ids/{icao}", get(page_airport))
        .route("/ids/{icao}/data", get(data_airport))
        .route(
            "/ids/vatis/submit",
            post(receive_vatis_post).layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route("/ids/vatis/current", get(show_atis_data))
        .merge(super::ids_lookup::router())
        .merge(super::ids_layout::router())
        .layer(axum::middleware::map_response(
            |mut response: Response| async move {
                response.headers_mut().insert(
                    axum::http::header::CACHE_CONTROL,
                    axum::http::HeaderValue::from_static("private, no-store"),
                );
                response
            },
        ))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::endpoints::ids_warnings;
    use crate::vatis_jwt::{
        VatisKeys,
        tests::{TEST_JWKS, token},
    };
    use axum::{
        Extension,
        body::{Body, to_bytes},
        http::Request,
    };
    use tower::ServiceExt;
    use tower_sessions::MemoryStore;

    /// The main content's panels (`data-panel`, vzdv-work#76), as static/ids_layout.js names them,
    /// the weather warnings first (vzdv-work#108); the seventh, `ntml` (vzdv-work#105), is the NTML
    /// sidebar after it.
    const PANELS: [&str; 6] = ["warnings", "kden", "airports", "plans", "charts", "weather"];

    /// Where the `div` that `html` starts with closes: the index of its `</div>`.
    fn closing_div(html: &str) -> usize {
        assert!(html.starts_with("<div"));
        let mut depth = 0;
        let mut at = 0;
        loop {
            let open = html[at..].find("<div").map(|i| at + i);
            let close = at + html[at..].find("</div>").expect("the div closes");
            match open {
                Some(open) if open < close => {
                    depth += 1;
                    at = open + 4;
                }
                _ => {
                    depth -= 1;
                    if depth == 0 {
                        return close;
                    }
                    at = close + 6;
                }
            }
        }
    }

    pub(crate) fn user(on_roster: bool, is_home: bool) -> UserInfo {
        UserInfo {
            cid: 123,
            first_name: "Test".into(),
            last_name: "Controller".into(),
            is_home,
            on_roster,
            is_some_staff: false,
            is_named_staff: false,
            is_training_staff: false,
            is_event_staff: false,
            is_admin: false,
        }
    }

    pub(crate) fn session() -> Session {
        Session::new(None, Arc::new(MemoryStore::default()), None)
    }

    async fn state_with(mode: VatisJwtMode) -> Arc<AppState> {
        build_state(mode, |_| {}).await
    }

    /// [`state`], with `change` made to it (its config or runways, say) before
    /// it is shared.
    pub(crate) async fn state_where(change: impl FnOnce(&mut AppState)) -> Arc<AppState> {
        build_state(VatisJwtMode::Log, change).await
    }

    async fn build_state(mode: VatisJwtMode, change: impl FnOnce(&mut AppState)) -> Arc<AppState> {
        let db = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::raw_sql(sql::CREATE_TABLES)
            .execute(&db)
            .await
            .unwrap();
        let mut templates = crate::load_templates().unwrap();
        templates.set_loader(minijinja::path_loader(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/templates"
        )));
        let mut config = vzdv::config::Config::default();
        config.ids.vatis_jwt = mode;
        // the example config's airports and weather list
        let example = example_config();
        config.airports = example.airports;
        config.weather = example.weather;
        let mut state = AppState {
            config,
            sectors_config: serde_json::from_str(include_str!("../../../splits.json")).unwrap(),
            ids_config: serde_json::from_str(include_str!("../../../ids.json")).unwrap(),
            ids_documents: serde_json::from_str(include_str!("../../../ids_documents.json"))
                .unwrap(),
            runways: serde_json::from_str::<vzdv::runways::RunwayData>(include_str!(
                "../../../runways.json"
            ))
            .unwrap()
            .airports,
            ids_cache: IdsCache::default(),
            ids_lookups: crate::endpoints::ids_lookup::LookupCache::default(),
            vatis_keys: VatisKeys::from_jwks(TEST_JWKS),
            // the shipped rules
            route_checker: crate::route_checker::tests::loaded("../ids.json"),
            navdata: None,
            // never read unless a test starts its task
            weather_warnings: Default::default(),
            db,
            templates,
            cache: mini_moka::sync::Cache::new(30),
        };
        change(&mut state);
        let state = Arc::new(state);
        let weather = [
            vzdv::aviation::parse_metar("KDEN 030253Z 18005KT 10SM CLR A2992").unwrap(),
            vzdv::aviation::parse_metar("KAPA 030253Z 18005KT 10SM CLR A2992").unwrap(),
        ];
        state.cache.insert(
            "METAR_FULL".into(),
            CacheEntry::new(serde_json::to_string(&weather).unwrap()),
        );
        set_online(&state, &["KAPA_ATIS"]);
        state
    }

    pub(crate) fn example_config() -> vzdv::config::Config {
        vzdv::config::Config::load_from_disk(std::path::Path::new("../vzdv.example.toml")).unwrap()
    }

    /// A state in `log` mode, so test updates need no token.
    pub(crate) async fn state() -> Arc<AppState> {
        state_with(VatisJwtMode::Log).await
    }

    /// Stub the VATSIM feed's online ATIS list, with no flight plans.
    fn set_online(state: &AppState, callsigns: &[&str]) {
        set_feed(
            state,
            &FeedRead {
                read_at: Utc::now(),
                online_atis: callsigns.iter().map(|c| c.to_string()).collect(),
                traffic: BTreeMap::new(),
                flight_plans: Vec::new(),
                pilots: 0,
                prefiles: 0,
            },
        );
    }

    /// Stub the latest read of the VATSIM feed.
    pub(crate) fn set_feed(state: &AppState, read: &FeedRead) {
        state.cache.insert(
            FEED_CACHE_KEY.into(),
            CacheEntry::new(serde_json::to_string(read).unwrap()),
        );
    }

    /// Read a feed sample the way the site reads the VATSIM feed.
    pub(crate) fn feed_read(
        state: &AppState,
        feed: serde_json::Value,
        read_at: DateTime<Utc>,
    ) -> FeedRead {
        let feed: Feed = serde_json::from_value(feed).unwrap();
        let matcher = AirportMatcher::new(&state.config.airports.all, &state.runways);
        FeedRead::new(&feed, &matcher, read_at)
    }

    pub(crate) async fn register_user(state: &AppState, on_roster: bool, home: &str) {
        sqlx::query(sql::INSERT_USER_SIMPLE)
            .bind(123)
            .bind("Test")
            .bind("Controller")
            .bind(1)
            .bind(home)
            .execute(&state.db)
            .await
            .unwrap();
        sqlx::query(sql::SET_CONTROLLER_ON_ROSTER)
            .bind(123)
            .bind(on_roster)
            .execute(&state.db)
            .await
            .unwrap();
    }

    async fn send(state: &Arc<AppState>, session: &Session, request: Request<Body>) -> Response {
        router()
            .layer(axum::middleware::from_fn_with_state(
                state.clone(),
                crate::middleware::extend_session,
            ))
            .layer(Extension(session.clone()))
            .with_state(state.clone())
            .oneshot(request)
            .await
            .unwrap()
    }

    pub(crate) async fn request(state: &Arc<AppState>, session: &Session, path: &str) -> Response {
        send(
            state,
            session,
            Request::builder().uri(path).body(Body::empty()).unwrap(),
        )
        .await
    }

    /// POST a vATIS update, signed like vATIS when `signed` is true.
    async fn post_vatis(
        state: &Arc<AppState>,
        changes: serde_json::Value,
        signed: bool,
    ) -> StatusCode {
        let bearer = signed.then(|| token(json!({})));
        post_vatis_token(state, changes, bearer.as_deref()).await
    }

    /// POST a vATIS update with this bearer token, or with none.
    async fn post_vatis_token(
        state: &Arc<AppState>,
        changes: serde_json::Value,
        bearer: Option<&str>,
    ) -> StatusCode {
        let mut body = json!({
            "facility": "KAPA", "preset": "NORTH VMC", "atisLetter": "B", "atisType": "combined",
            "airportConditions": "VISUAL APCHS IN USE.", "notams": "TWY A CLSD.",
            "textAtis": "CENTENNIAL ATIS INFO B 1453Z.", "timestamp": "2026-10-02T14:53:00.1234567Z",
            "version": "4.2.0"
        });
        for (key, value) in changes.as_object().unwrap() {
            body[key] = value.clone();
        }
        let mut builder =
            Request::post("/ids/vatis/submit").header("content-type", "application/json");
        if let Some(bearer) = bearer {
            builder = builder.header("authorization", format!("Bearer {bearer}"));
        }
        let request = builder.body(Body::from(body.to_string())).unwrap();
        send(state, &session(), request).await.status()
    }

    async fn stored_atis(state: &AppState) -> Vec<Atis> {
        sqlx::query_as(sql::GET_ALL_ATIS_ENTRIES)
            .fetch_all(&state.db)
            .await
            .unwrap()
    }

    pub(crate) async fn body_text(response: Response) -> String {
        String::from_utf8(
            to_bytes(response.into_body(), 1_000_000)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap()
    }

    pub(crate) async fn response_json(response: Response) -> serde_json::Value {
        assert_eq!(response.headers()["content-type"], "application/json");
        assert_eq!(response.headers()["cache-control"], "private, no-store");
        serde_json::from_slice(&to_bytes(response.into_body(), 1_000_000).await.unwrap()).unwrap()
    }

    pub(crate) async fn expire(state: &AppState) {
        state
            .ids_cache
            .current
            .write()
            .await
            .as_mut()
            .unwrap()
            .inserted = Instant::now() - REFRESH_INTERVAL;
    }

    async fn insert_atis(state: &AppState, preset: &str, received: DateTime<Utc>) {
        sqlx::query(sql::UPSERT_ATIS_ENTRY)
            .bind("KAPA")
            .bind(preset)
            .bind("B")
            .bind(AtisType::Combined)
            .bind("")
            .bind("")
            .bind(received)
            .bind("test")
            .bind("")
            .execute(&state.db)
            .await
            .unwrap();
    }

    fn row<'a>(snapshot: &'a IdsSnapshot, icao: &str) -> &'a IdsRow {
        snapshot.rows.iter().find(|row| row.icao == icao).unwrap()
    }

    #[tokio::test]
    async fn roster_gate_protects_pages_and_json_before_cache_access() {
        let state = state().await;
        for logged_in in [false, true] {
            let session = session();
            if logged_in {
                session
                    .insert(SESSION_USER_INFO_KEY, user(true, true))
                    .await
                    .unwrap();
            }
            for path in ["/ids", "/ids/KDEN"] {
                let response = request(&state, &session, path).await;
                assert_eq!(response.status(), StatusCode::SEE_OTHER);
                assert_eq!(response.headers()["location"], "/");
            }
            for path in ["/ids/data", "/ids/KDEN/data", "/ids/vatis/current"] {
                let response = request(&state, &session, path).await;
                assert_eq!(
                    response.status(),
                    if logged_in {
                        StatusCode::FORBIDDEN
                    } else {
                        StatusCode::UNAUTHORIZED
                    }
                );
                assert!(response_json(response).await.get("error").is_some());
            }
        }
        assert!(state.ids_cache.current.read().await.is_none());
    }

    #[tokio::test]
    async fn roster_members_get_shared_json_and_removal_revokes_access() {
        for home in ["ZDV", "ZLA"] {
            let state = state().await;
            register_user(&state, true, home).await;
            let session = session();
            let mut legacy = serde_json::to_value(user(false, home == "ZDV")).unwrap();
            legacy.as_object_mut().unwrap().remove("on_roster");
            session.insert(SESSION_USER_INFO_KEY, legacy).await.unwrap();
            let response = request(&state, &session, "/ids/data").await;
            assert_eq!(response.status(), StatusCode::OK);
            let overview = response_json(response).await;
            assert_eq!(overview["rows"].as_array().unwrap().len(), 15);
            assert!(
                session
                    .get::<UserInfo>(SESSION_USER_INFO_KEY)
                    .await
                    .unwrap()
                    .unwrap()
                    .on_roster
            );
            let detail = response_json(request(&state, &session, "/ids/kden/data").await).await;
            assert_eq!(detail["updated_at"], overview["updated_at"]);
            assert_eq!(detail["detail"]["icao"], "KDEN");
            assert!(detail["detail"]["dep_rows"][0]["corridor"].is_string());
            assert!(detail["detail"]["arr_rows"].is_array());
            assert_eq!(
                request(&state, &session, "/ids/ZZZZ/data").await.status(),
                StatusCode::NOT_FOUND
            );
            for (path, template) in [
                ("/ids", "ids-airports-template"),
                ("/ids/KDEN", "ids-dep-template"),
                ("/ids/KAPA", "ids-atis-template"),
            ] {
                let response = request(&state, &session, path).await;
                assert_eq!(response.status(), StatusCode::OK);
                let html = body_text(response).await;
                assert!(html.contains("/static/ids_page.js"));
                assert!(html.contains("/static/ids_tools.js"));
                assert!(html.contains(&format!("id=\"{template}\"")), "{path}");
                // the panel layout's module (vzdv-work#76): on the overview only
                assert_eq!(
                    html.contains("/static/ids_layout.js"),
                    path == "/ids",
                    "{path}"
                );
                // its library (vzdv-work#77): this site's own copy, named by the module, which asks for it
                // only when a grid is wanted; no tag loads it, and nothing of it comes from another site
                for file in ["gridstack-all.js", "gridstack.min.css"] {
                    assert_eq!(
                        html.contains(&format!("=\"/static/vendor/{file}?v=")),
                        path == "/ids",
                        "{path} {file}"
                    );
                }
                assert!(!html.contains("src=\"/static/vendor/"), "{path}");
                assert!(!html.contains("href=\"/static/vendor/"), "{path}");
                assert!(!html.contains("gridstack@"), "{path}");
            }
            sqlx::query(sql::SET_CONTROLLER_ON_ROSTER)
                .bind(123)
                .bind(false)
                .execute(&state.db)
                .await
                .unwrap();
            assert_eq!(
                request(&state, &session, "/ids/data").await.status(),
                StatusCode::FORBIDDEN
            );
            assert!(
                !session
                    .get::<UserInfo>(SESSION_USER_INFO_KEY)
                    .await
                    .unwrap()
                    .unwrap()
                    .on_roster
            );
        }
    }

    #[tokio::test]
    async fn concurrent_reads_share_cache_and_refresh_after_expiry() {
        let state = state().await;
        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..10 {
            let state = state.clone();
            tasks.spawn(async move { get_snapshot(&state).await.unwrap() });
        }
        let first = tasks.join_next().await.unwrap().unwrap();
        while let Some(result) = tasks.join_next().await {
            assert!(Arc::ptr_eq(&first, &result.unwrap()));
        }
        insert_atis(&state, "NORTH VMC", Utc::now()).await;
        assert!(Arc::ptr_eq(&first, &get_snapshot(&state).await.unwrap()));
        expire(&state).await;
        let second = get_snapshot(&state).await.unwrap();
        assert!(!Arc::ptr_eq(&first, &second));
        let row = row(&second, "KAPA");
        assert_eq!(row.flow.dep_name.as_deref(), Some("NORTH VMC"));
        assert_eq!(row.flow.dep_source, Some(FlowSource::Atis));
        assert!(row.atis_info.starts_with("ATIS B "), "{}", row.atis_info);
    }

    #[tokio::test]
    async fn weather_failure_retains_weather_while_atis_updates() {
        let state = state().await;
        let first = get_snapshot(&state).await.unwrap();
        insert_atis(&state, "NORTH VMC", Utc::now()).await;
        state
            .cache
            .insert("METAR_FULL".into(), CacheEntry::new("invalid JSON".into()));
        expire(&state).await;
        let second = get_snapshot(&state).await.unwrap();
        assert!(
            second
                .warning
                .as_ref()
                .unwrap()
                .contains("last available weather")
        );
        let row = row(&second, "KAPA");
        assert_eq!(row.weather.wind.as_deref(), Some("180@5"));
        assert!(row.atis_info.starts_with("ATIS B "));
        assert!(second.updated_at >= first.updated_at);
        assert!(Arc::ptr_eq(&second, &get_snapshot(&state).await.unwrap()));
    }

    /// A variable wind shows as VRB, never as a direction of 000; calm and
    /// north winds keep their directions.
    #[test]
    fn variable_winds_show_as_vrb() {
        for (wind, expected) in [
            ("VRB05KT", "VRB@5"),
            ("VRB05G15KT", "VRB@5G15"),
            ("VRB02KT", "VRB@2"),
            ("00000KT", "000@0"),
            ("36005KT", "360@5"),
        ] {
            let metar = format!("KAPA 081853Z {wind} 10SM SCT055 16/02 A3027");
            let weather = vzdv::aviation::parse_metar(&metar).unwrap();
            let summary = WeatherSummary::new(Some(&weather));
            assert_eq!(summary.wind.as_deref(), Some(expected), "{metar}");
        }
    }

    /// The overview and detail pages, and the JSON they refresh from, show a
    /// variable wind as VRB.
    #[tokio::test]
    async fn variable_winds_show_as_vrb_on_the_pages_and_in_their_data() {
        let state = state().await;
        register_user(&state, true, "ZDV").await;
        let session = session();
        session
            .insert(SESSION_USER_INFO_KEY, user(true, true))
            .await
            .unwrap();
        let weather = [
            "KDEN 081853Z 36005KT 10SM CLR A2992",
            "KAPA 081853Z VRB05KT 10SM CLR A2992",
            "KCOS 081853Z VRB05G15KT 10SM CLR A2992",
            "KBJC 081853Z VRB02KT 10SM CLR A2992",
            "KCYS 081853Z 00000KT 10SM CLR A2992",
        ]
        .map(|metar| vzdv::aviation::parse_metar(metar).unwrap());
        state.cache.insert(
            "METAR_FULL".into(),
            CacheEntry::new(serde_json::to_string(&weather).unwrap()),
        );
        let expected = [
            ("KDEN", "360@5"),
            ("KAPA", "VRB@5"),
            ("KCOS", "VRB@5G15"),
            ("KBJC", "VRB@2"),
            ("KCYS", "000@0"),
        ];

        let overview = response_json(request(&state, &session, "/ids/data").await).await;
        let rows = overview["rows"].as_array().unwrap();
        let html = body_text(request(&state, &session, "/ids").await).await;
        for (icao, wind) in expected {
            let row = rows.iter().find(|row| row["icao"] == icao).unwrap();
            assert_eq!(row["wind"], wind, "{icao}");
            assert!(
                html.contains(&format!("<span data-field=\"wind\">{wind}</span>")),
                "{icao} {wind}"
            );

            let path = format!("/ids/{icao}/data");
            let detail = response_json(request(&state, &session, &path).await).await;
            assert_eq!(detail["detail"]["wind"], wind, "{path}");
            let page = body_text(request(&state, &session, &format!("/ids/{icao}")).await).await;
            assert!(page.contains(&format!("{wind} · 29.92")), "{icao} {wind}");
        }
        assert!(!html.contains("000@5"));
    }

    /// Incomplete METARs show what's known and say why there's no flow.
    #[tokio::test]
    async fn incomplete_metars_leave_the_flow_undetermined() {
        let state = state().await;
        let weather = [
            // no wind
            vzdv::aviation::parse_metar("KAPA 042211Z AUTO 10SM CLR 15/M04 A3070 RMK AO2").unwrap(),
            // no visibility
            vzdv::aviation::parse_metar(
                "KDEN 042215Z AUTO 27009KT CLR 29/03 A3028 RMK AO2 T02940034 PWINO",
            )
            .unwrap(),
        ];
        let snapshot = build_snapshot(
            &Facility::of(&state),
            &weather,
            &[],
            &TrafficState::default(),
            None,
            Utc::now(),
        );

        let apa = row(&snapshot, "KAPA");
        assert_eq!(apa.weather.wind, None);
        assert_eq!(apa.weather.conditions.as_deref(), Some("VFR"));
        assert_eq!(apa.weather.altimeter.as_deref(), Some("30.70"));
        assert_eq!(apa.flow.dep_rwys, "");
        assert_eq!(apa.flow.dep_source, None);
        assert_eq!(apa.issue.as_deref(), Some("METAR has no wind"));

        let den = row(&snapshot, "KDEN");
        assert_eq!(den.weather.wind.as_deref(), Some("270@9"));
        assert_eq!(den.weather.conditions, None);
        assert_eq!(den.flow.dep_rwys, "");
        assert_eq!(den.flow.arr_rwys, "");
        assert_eq!(den.issue.as_deref(), Some("METAR has no visibility"));
        assert_eq!(snapshot.airports["KDEN"].suggestion, None);
    }

    /// A weather none of the airport's rules takes: the overview's row shows the
    /// Flow cell's dash and nothing under it, in the page and in the data it polls,
    /// while the airport's own page still says why. Other problems still show in
    /// the row (vzdv-work#67).
    #[tokio::test]
    async fn overview_rows_leave_out_no_flow_matches() {
        let state = state().await;
        // a variable wind above calm: no rule of KCOS, KAPA or KDEN takes it, and
        // KAPA has no KDEN flow to follow
        set_weather(
            &state,
            &[
                "KCOS 191853Z VRB05KT 10SM SCT055 16/02 A3027",
                "KAPA 191853Z VRB05KT 10SM SCT055 16/02 A3027",
                "KDEN 191853Z VRB05KT 10SM FEW085 24/07 A3034",
            ],
        );
        // and KAPA's ATIS names a preset the IDS doesn't know, a real problem
        insert_atis(&state, "BOGUS", Utc::now()).await;
        let bogus = "ATIS preset 'BOGUS' is not configured";
        let session = roster_session(&state).await;

        let snapshot = get_snapshot(&state).await.unwrap();
        let cos = row(&snapshot, "KCOS");
        assert_eq!(cos.flow.dep_rwys, "");
        assert_eq!(cos.flow.arr_rwys, "");
        assert_eq!(cos.flow.dep_name, None);
        assert_eq!(cos.weather.wind.as_deref(), Some("VRB@5"));
        assert_eq!(cos.weather.altimeter.as_deref(), Some("30.27"));
        assert_eq!(cos.issue, None);
        assert_eq!(row(&snapshot, "KDEN").issue, None);
        assert_eq!(row(&snapshot, "KAPA").issue.as_deref(), Some(bogus));
        // the airport pages keep every problem
        assert_eq!(snapshot.airports["KCOS"].issue.as_deref(), Some(NO_RULE));
        assert_eq!(snapshot.airports["KDEN"].issue.as_deref(), Some(NO_RULE));
        assert_eq!(
            snapshot.airports["KAPA"].issue,
            Some(format!("{bogus}; {NO_RULE}"))
        );

        // the data the overview polls
        let overview = response_json(request(&state, &session, "/ids/data").await).await;
        let polled = |icao: &str| {
            overview["rows"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["icao"] == icao)
                .unwrap()["issue"]
                .clone()
        };
        assert!(polled("KCOS").is_null());
        assert!(polled("KDEN").is_null());
        assert_eq!(polled("KAPA"), bogus);

        // the overview: the dash, and an empty, hidden line under it
        let html = body_text(request(&state, &session, "/ids").await).await;
        assert!(!html.contains(NO_RULE));
        let tr = |icao: &str| {
            let start = html.find(&format!("<tr data-key=\"{icao}\"")).unwrap();
            &html[start..start + html[start..].find("</tr>").unwrap()]
        };
        for icao in ["KCOS", "KDEN"] {
            assert!(
                tr(icao).contains(
                    "<div data-field=\"issue\" class=\"small text-warning\" hidden></div>"
                ),
                "{icao}"
            );
        }
        assert!(tr("KCOS").contains("<span data-field=\"flow_name\">—</span>"));
        // the page escapes the quotes
        assert!(
            tr("KAPA")
                .contains("<div data-field=\"issue\" class=\"small text-warning\">ATIS preset ")
        );

        // the airport's own page and its data still say it
        let page = body_text(request(&state, &session, "/ids/KCOS").await).await;
        assert!(page.contains(&format!(
            "<div id=\"ids-issue\" class=\"alert alert-warning\">{NO_RULE}</div>"
        )));
        let detail = response_json(request(&state, &session, "/ids/KCOS/data").await).await;
        assert_eq!(detail["detail"]["issue"], NO_RULE);
    }

    #[tokio::test]
    async fn database_failure_retains_snapshot_and_limits_retries() {
        let state = state().await;
        let first = get_snapshot(&state).await.unwrap();
        state.db.close().await;
        expire(&state).await;
        let second = get_snapshot(&state).await.unwrap();
        assert!(second.warning.is_some());
        assert_eq!(first.updated_at, second.updated_at);
        assert_eq!(first.rows[0].flow.dep_rwys, second.rows[0].flow.dep_rwys);
        assert!(Arc::ptr_eq(&second, &get_snapshot(&state).await.unwrap()));
    }

    #[tokio::test]
    async fn templates_render_empty_issue_and_escaped_states() {
        let state = state().await;
        let snapshot = get_snapshot(&state).await.unwrap();
        let render = |name: &str, ctx: minijinja::Value| {
            state
                .templates
                .get_template(name)
                .unwrap()
                .render(ctx)
                .unwrap()
        };
        let mut row = snapshot.rows[0].clone();
        row.atis_info = "<img src=x onerror=alert(1)>".into();
        let html = render(
            "ids/base.jinja",
            context! {
                rows => vec![row], user_info => user(true, false),
                updated_at => snapshot.updated_at.to_rfc3339(), warning => "\"<warning>"
            },
        );
        assert!(!html.contains("<img src=x"));
        assert!(html.contains("&lt;img"));
        // the Columns menu keeps each controller's choice apart
        assert!(html.contains("id=\"ids-columns\" class=\"dropdown\" data-user=\"123\""));
        // the table only marks runways from an online ATIS
        let html = render(
            "ids/base.jinja",
            context! { rows => snapshot.rows.clone(), updated_at => "" },
        );
        assert!(
            snapshot
                .rows
                .iter()
                .any(|row| row.flow.dep_source == Some(FlowSource::Weather))
        );
        assert!(
            snapshot
                .rows
                .iter()
                .any(|row| row.flow.dep_source == Some(FlowSource::Matched))
        );
        assert!(!html.contains(">EST<") && !html.contains(">MATCH<"));
        assert!(html.contains("aria-label=\"Show KDEN charts\""));
        let mut row = snapshot.rows[0].clone();
        row.weather = WeatherSummary::new(Some(
            &vzdv::aviation::parse_metar("KDEN 041853Z 22013KT 2SM BR OVC004 A3034").unwrap(),
        ));
        let html = render(
            "ids/base.jinja",
            context! { rows => vec![row], updated_at => "" },
        );
        assert!(html.contains(
            "22013KT <span class=\"metar-ifr\" title=\"IFR\">2SM</span> BR <span class=\"metar-lifr\" title=\"LIFR\">OVC004</span> A3034"
        ));
        let empty = render(
            "ids/base.jinja",
            context! {
                rows => Vec::<IdsRow>::new(), user_info => user(false, true),
                updated_at => snapshot.updated_at.to_rfc3339(),
            },
        );
        assert!(empty.contains("No IDS airport data configured"));
        assert!(!empty.contains("href=\"/ids\">IDS"));
        let mut detail = snapshot.airports["KDEN"].clone();
        detail.issue = Some("No METAR available".into());
        detail.dep_rows.clear();
        let html = render(
            "ids/airport.jinja",
            context! { detail, updated_at => snapshot.updated_at.to_rfc3339() },
        );
        assert!(html.contains("No METAR available"));
        assert!(html.contains(
            "id=\"ids-dep-table\" class=\"table table-bordered table-sm align-middle\" hidden"
        ));
        assert!(html.contains("id=\"ids-dep-template\""));
        assert!(html.contains("No ATIS online."));
        // combined airports have no corridor or gate tables
        let html = render(
            "ids/airport.jinja",
            context! { detail => snapshot.airports["KAPA"].clone(), updated_at => "" },
        );
        assert!(!html.contains("ids-dep-template"));
        assert!(html.contains("ids-atis-template"));
    }

    /// A panel as `/ids/data` sends it, with one item in each list.
    fn ntml_panel_json() -> serde_json::Value {
        json!({
            "legs": [{"key": "mit:1:0:0:ZDV", "status": "upcoming", "status_label": "Upcoming",
                "destination": "PHX", "fixes": "GUP", "restriction": "30 MIT", "window": "0030-0400Z",
                "pair": "ZAB:ZDV", "raw": "20/2345 PHX via GUP 30 MIT 0030-0400 ZAB:ZDV"}],
            "configs": [{"key": "config:DEN", "airport": "DEN", "text": "VMC · ARR 16L", "time": "0040Z",
                "stale": true, "raw": "21/0040 DEN VMC ARR:16L"}],
            "notes": [{"key": "note:2:0:0:-", "time": "0035Z", "text": "<b>SNOW</b>", "raw": "21/0035 <b>SNOW</b>"}],
            "last_message": "Last message 0040Z (5 min ago)",
            "read_as_notes": "1 entry read as a note in 36 h",
        })
    }

    /// Store one #ntml post, as `vzdv-bot` does.
    async fn insert_ntml(state: &AppState, id: &str, content: &str, posted_at: DateTime<Utc>) {
        sqlx::query(sql::INSERT_NTML_MESSAGE)
            .bind(id)
            .bind(None::<String>)
            .bind(content)
            .bind(posted_at)
            .bind(None::<DateTime<Utc>>)
            .execute(&state.db)
            .await
            .unwrap();
    }

    /// The feed off (the example config): no panel on `/ids`, none in its
    /// data, and `/ids/ntml` says so. On: the panel from the stored posts.
    #[tokio::test]
    async fn ntml_panel_and_log_follow_the_feed_setting() {
        let session = session();
        session
            .insert(SESSION_USER_INFO_KEY, user(true, true))
            .await
            .unwrap();
        let state = state().await;
        register_user(&state, true, "ZDV").await;
        let html = body_text(request(&state, &session, "/ids").await).await;
        assert!(html.contains("id=\"ids-airports-table\""));
        assert!(!html.contains("id=\"ids-ntml"));
        let data = response_json(request(&state, &session, "/ids/data").await).await;
        assert!(data["ntml"].is_null());
        let response = request(&state, &session, "/ids/ntml").await;
        assert_eq!(response.status(), StatusCode::OK);
        let html = body_text(response).await;
        assert!(html.contains("The NTML feed is off"));
        assert!(!html.contains("id=\"ids-ntml-log\""));

        let state =
            state_where(|state| state.config.discord.ntml_channel = 1570618021616025730).await;
        register_user(&state, true, "ZDV").await;
        // nothing stored yet
        let html = body_text(request(&state, &session, "/ids").await).await;
        assert!(html.contains("id=\"ids-ntml\""));
        // the sidebar's folding is kept for each controller (vzdv-work#83)
        assert!(html.contains("aria-labelledby=\"ids-ntml-title\" data-user=\"123\""));
        assert!(html.contains("No active or upcoming entries for ZDV."));
        assert!(html.contains("No message received yet"));
        let html = body_text(request(&state, &session, "/ids/ntml").await).await;
        assert!(html.contains("No message in the last 36 hours."));
        // a restriction without a window is in effect from its post
        let posted = Utc::now() - TimeDelta::minutes(5);
        let line = format!("{} DEN via LANDR 20 MIT ZDV:ZKC", posted.format("%d/%H%M"));
        insert_ntml(&state, "1", &format!("```{line}```"), posted).await;
        // the template escapes the header's slash
        let line = line.replace('/', "&#x2f;");
        insert_ntml(&state, "2", "[Original Message Deleted]", posted).await;
        sqlx::query(sql::MARK_NTML_MESSAGE_DELETED)
            .bind("2")
            .bind(posted)
            .execute(&state.db)
            .await
            .unwrap();
        expire(&state).await;
        let data = response_json(request(&state, &session, "/ids/data").await).await;
        let legs = data["ntml"]["legs"].as_array().unwrap();
        assert_eq!(legs.len(), 1);
        assert_eq!(legs[0]["status"], "active");
        assert_eq!(legs[0]["pair"], "ZDV:ZKC");
        assert_eq!(legs[0]["window"], "No window");
        assert_eq!(
            data["ntml"]["last_message"],
            format!("Last message {} (5 min ago)", posted.format("%H%MZ"))
        );
        let html = body_text(request(&state, &session, "/ids").await).await;
        assert!(html.contains("<td data-field=\"restriction\">20 MIT</td>"));
        assert!(html.contains("id=\"ids-ntml-legs-empty\" class=\"text-muted mb-0\" hidden"));
        let html = body_text(request(&state, &session, "/ids/ntml").await).await;
        assert!(html.contains(&line));
        assert!(html.contains("Message deleted"));
        assert!(!html.contains("The NTML feed is off"));
    }

    /// `/ids/ntml` answers a visitor who may not see `/ids` the way `/ids` does.
    #[tokio::test]
    async fn ntml_log_has_the_overviews_access() {
        let state = state_where(|state| state.config.discord.ntml_channel = 1).await;
        register_user(&state, false, "ZDV").await;
        for logged_in in [false, true] {
            let session = session();
            if logged_in {
                // on the roster in the session, but not in the database
                session
                    .insert(SESSION_USER_INFO_KEY, user(true, true))
                    .await
                    .unwrap();
            }
            let overview = request(&state, &session, "/ids").await;
            let log = request(&state, &session, "/ids/ntml").await;
            assert_eq!(log.status(), overview.status());
            assert_eq!(log.status(), StatusCode::SEE_OTHER);
            assert_eq!(log.headers()["location"], overview.headers()["location"]);
            assert_eq!(body_text(log).await, body_text(overview).await);
        }
    }

    /// The log shows a kind the template doesn't name by its name and raw
    /// line, a deleted post as one line, and escapes what the channel says.
    #[tokio::test]
    async fn ntml_log_template_shows_every_line() {
        let state = state().await;
        let template = state.templates.get_template("ids/ntml.jinja").unwrap();
        let line = |kind: &str, raw: &str, deleted: bool| {
            json!({"time": "21/0040Z", "deleted": deleted, "kind": kind, "raw": raw,
                "status": "", "warnings": ["no facility pair"]})
        };
        let lines = vec![
            line("", "", true),
            line("delay", "21/0040 DEN DELAYS 45 MIN ZDV:ZKC", false),
            line("note", "21/0035 <script>alert(1)</script>", false),
            line(
                "restriction",
                "21/0030 PHX via GUP 30 MIT 0030-0400 ZAB:ZDV",
                false,
            ),
        ];
        let html = template
            .render(context! { feed_on => true, lines, last_message => "Last message 0040Z (5 min ago)", updated_at => "" })
            .unwrap();
        assert!(html.contains("Message deleted"));
        assert!(html.contains("<td>delay</td>"));
        assert!(html.contains("21&#x2f;0040 DEN DELAYS 45 MIN ZDV:ZKC"));
        assert!(html.contains("<td>Restriction</td>"));
        assert!(html.contains("no facility pair"));
        assert!(!html.contains("<script>alert"));
        assert!(html.contains("&lt;script&gt;"));
        // and the panel escapes too
        let html = state
            .templates
            .get_template("ids/base.jinja")
            .unwrap()
            .render(context! { rows => Vec::<IdsRow>::new(), updated_at => "", ntml => ntml_panel_json() })
            .unwrap();
        assert!(!html.contains("<b>SNOW"));
        assert!(html.contains("&lt;b&gt;SNOW&lt;&#x2f;b&gt;"));
        assert!(html.contains("<a href=\"/ids/ntml\">Full log</a>"));
    }

    /// Every element static/ids_page.js and ids_tools.js use exists in the rendered pages.
    #[tokio::test]
    async fn templates_have_every_element_the_script_updates() {
        let state = state().await;
        insert_atis(&state, "NORTH VMC", Utc::now()).await;
        let snapshot = get_snapshot(&state).await.unwrap();
        let render = |name: &str, ctx: minijinja::Value| {
            state
                .templates
                .get_template(name)
                .unwrap()
                .render(ctx)
                .unwrap()
        };
        let common = [
            "ids-page",
            "ids-status",
            "ids-warning",
            "ids-updated",
            "ids-clock",
            "ids-date",
            "ids-tools",
            "ids-charts-form",
            "ids-charts-result",
            "ids-weather-result",
        ];
        let overview = render(
            "ids/base.jinja",
            context! { rows => snapshot.rows.clone(), updated_at => "" },
        );
        let overview_ids = [
            "ids-airports-table",
            "ids-airports-rows",
            "ids-airports-empty",
            "ids-airports-template",
            "ids-filters",
            "ids-filter-traffic",
            "ids-filter-set",
            "ids-filter-empty",
            "ids-airports-head",
            "ids-sort-icao",
            "ids-sort-departures",
            "ids-sort-arrivals",
            "ids-sort-total",
            "ids-sort-departures-compact",
            "ids-sort-arrivals-compact",
            "ids-sort-total-compact",
            "ids-sort-dep_rwys",
            "ids-sort-arr_rwys",
            "ids-sort-flow",
            "ids-sort-atis_info",
            "ids-sort-conditions",
            "ids-sort-wind",
            "ids-sort-altimeter",
            "ids-sort-raw_metar",
        ];
        let overview_fields = [
            "airport-link",
            "charts",
            "dep_rwys",
            "dep_source",
            "arr_rwys",
            "arr_source",
            "split",
            "dep_name",
            "arr_name",
            "flow_name",
            "suggestion",
            "issue",
            "atis_info",
            "conditions",
            "wind",
            "altimeter",
            "raw_metar",
            "departures",
            "arrivals",
            "total",
            "fp_departures",
            "fp_arrivals",
            "fp_total",
        ];
        let flight_plan_ids = [
            "ids-flight-plans",
            "ids-fp-departures",
            "ids-fp-arrivals",
            "ids-fp-total",
            "ids-fp-unknown",
        ];
        let airport_ids = [
            "ids-issue",
            "ids-dep-rwys",
            "ids-dep-source",
            "ids-dep-name",
            "ids-arr-rwys",
            "ids-arr-source",
            "ids-arr-name",
            "ids-suggestion",
            "ids-suggested-flow",
            "ids-conditions",
            "ids-weather",
            "ids-metar",
            "ids-atis-rows",
            "ids-atis-empty",
            "ids-atis-template",
        ];
        let dep_ids = [
            "ids-dep-table",
            "ids-dep-rows",
            "ids-dep-empty",
            "ids-dep-template",
        ];
        let arr_ids = [
            "ids-arr-section",
            "ids-arr-variant",
            "ids-arr-table",
            "ids-arr-rows",
            "ids-arr-template",
        ];
        let airport_fields = [
            "direction",
            "rwy",
            "gates",
            "gate",
            "stars",
            "label",
            "letter",
            "preset",
            "received",
            "airport_conditions",
            "notams",
            "text_atis",
        ];
        let has = |html: &str, attr: &str, values: &[&str]| {
            for value in values {
                assert!(
                    html.contains(&format!("{attr}=\"{value}\"")),
                    "missing {attr} {value}"
                );
            }
        };
        has(&overview, "id", &common);
        has(&overview, "id", &overview_ids);
        has(&overview, "data-field", &overview_fields);
        // the Columns menu: every heading and cell names its column, and the airport's can't be hidden
        has(
            &overview,
            "id",
            &[
                "ids-columns",
                "ids-columns-button",
                "ids-columns-count",
                "ids-columns-menu",
                "ids-columns-list",
                "ids-columns-show-all",
            ],
        );
        // arranging the panels (vzdv-work#77): every element static/ids_layout.js uses. The bar waits for the
        // script, and the Columns menu is placed against the window, so a panel's edge never cuts it off
        has(
            &overview,
            "id",
            &[
                "ids-main",
                "ids-title",
                "ids-layout-bar",
                "ids-layout-arrange",
                "ids-layout-menu",
                "ids-layout-menu-button",
                "ids-layout-done",
                "ids-layout-reset",
                "ids-layout-reset-ask",
                "ids-layout-reset-confirm",
                "ids-layout-reset-keep",
                "ids-layout-keys",
                "ids-layout-live",
                "ids-layout-error",
                // a save the account has not got yet (vzdv-work#79)
                "ids-layout-local",
                // the panel picker (vzdv-work#82): the four panels that can be removed, the airport table always shown
                "ids-layout-panels",
                "ids-layout-panels-title",
                "ids-layout-show-airports",
                "ids-layout-always",
                "ids-layout-show-kden",
                "ids-layout-show-plans",
                "ids-layout-show-charts",
                "ids-layout-show-weather",
                // NTML, a panel since vzdv-work#105, with a switch like the others
                "ids-layout-show-ntml",
                "ids-layout-keys-fixed",
                // the facility's layouts (vzdv-work#80) and the question before one replaces the controller's
                "ids-layout-facility",
                "ids-layout-facility-title",
                "ids-layout-facility-list",
                "ids-layout-choose-ask",
                "ids-layout-choose-text",
                "ids-layout-choose-confirm",
                "ids-layout-choose-keep",
                // the controller's own layouts (vzdv-work#81): the list, "Save this arrangement as a layout",
                // the limit's line, the name field and the question before a delete
                "ids-layout-own",
                "ids-layout-own-title",
                "ids-layout-own-list",
                "ids-layout-save-as",
                "ids-layout-limit",
                "ids-layout-name",
                "ids-layout-name-input",
                "ids-layout-name-save",
                "ids-layout-name-cancel",
                "ids-layout-name-error",
                "ids-layout-delete-ask",
                "ids-layout-delete-text",
                "ids-layout-delete-confirm",
                "ids-layout-delete-keep",
                "ids-layout-reset-own",
            ],
        );
        // the limit's line says it as the design does
        assert!(overview.contains(">You have 10 layouts. Delete one to save another.<"));
        // the menu's parts in the design's order: Facility layouts, My layouts, Panels, Reset to default
        let at = |id: &str| overview.find(&format!("id=\"{id}\"")).unwrap();
        assert!(at("ids-layout-facility") < at("ids-layout-own"));
        assert!(at("ids-layout-own") < at("ids-layout-panels"));
        assert!(at("ids-layout-panels") < at("ids-layout-reset"));
        // NTML is a panel (vzdv-work#105): listed last in the Panels list, under the weather lookup
        assert!(at("ids-layout-show-weather") < at("ids-layout-show-ntml"));
        assert!(at("ids-layout-show-ntml") < at("ids-layout-reset"));
        assert!(overview.contains(
            r#"id="ids-layout-show-airports" checked aria-disabled="true" aria-describedby="ids-layout-always""#
        ));
        assert!(overview.contains("<span id=\"ids-layout-bar\" class=\"ids-layout-bar\" hidden>"));
        assert!(
            overview
                .contains("aria-labelledby=\"ids-title\"><span id=\"ids-title\">vZDV IDS</span>")
        );
        assert!(overview.contains(
            "data-bs-toggle=\"dropdown\" data-bs-auto-close=\"outside\" data-bs-popper-config='{\"strategy\":\"fixed\"}'"
        ));
        let columns = [
            "departures",
            "arrivals",
            "total",
            "dep_rwys",
            "arr_rwys",
            "flow",
            "atis_info",
            "conditions",
            "wind",
            "altimeter",
            "raw_metar",
        ];
        // the rows and the template's row
        let rows = snapshot.rows.len() + 1;
        for column in columns {
            let marks = overview
                .matches(&format!("data-column=\"{column}\""))
                .count();
            // its heading and a cell in each row; a count also has its part of the line under
            // each airport, and its sort button under the airport's heading
            let expected = if ["departures", "arrivals", "total"].contains(&column) {
                2 * rows + 2
            } else {
                rows + 1
            };
            assert_eq!(marks, expected, "{column}");
        }
        assert!(overview.contains(
            "id=\"ids-sort-icao\" data-column=\"icao\" data-column-label=\"Airport\" data-column-fixed=\"true\""
        ));
        // the NTML sidebar, when the feed is on
        let ntml_ids = [
            "ids-ntml",
            "ids-ntml-title",
            "ids-ntml-toggle",
            "ids-ntml-content",
            "ids-ntml-last",
            "ids-ntml-read-as-notes",
            "ids-ntml-legs-table",
            "ids-ntml-legs-rows",
            "ids-ntml-legs-empty",
            "ids-ntml-legs-template",
            "ids-ntml-configs-table",
            "ids-ntml-configs-rows",
            "ids-ntml-configs-empty",
            "ids-ntml-configs-template",
            "ids-ntml-notes-table",
            "ids-ntml-notes-rows",
            "ids-ntml-notes-empty",
            "ids-ntml-notes-template",
        ];
        let ntml_fields = [
            "status",
            "destination",
            "fixes",
            "restriction",
            "window",
            "pair",
            "airport",
            "text",
            "time",
            "stale",
        ];
        for id in ntml_ids {
            assert!(
                !overview.contains(&format!("id=\"{id}\"")),
                "unexpected {id}"
            );
        }
        let panel = ntml_panel_json();
        let with_panel = render(
            "ids/base.jinja",
            context! { rows => snapshot.rows.clone(), updated_at => "", ntml => panel.clone() },
        );
        has(&with_panel, "id", &common);
        has(&with_panel, "id", &overview_ids);
        has(&with_panel, "id", &ntml_ids);
        has(&with_panel, "data-field", &ntml_fields);
        // vzdv-work#83: a labelled landmark of its own beside the main content, after it and outside
        // it (every `div` opened in the main content is closed before the sidebar), inside the page
        // the script updates; its button folds it, open at first
        let at = |id: &str| with_panel.find(&format!("id=\"{id}\"")).unwrap();
        assert!(with_panel.contains(
            "<aside id=\"ids-ntml\" class=\"ids-sidebar\" aria-labelledby=\"ids-ntml-title\""
        ));
        assert!(at("ids-page") < at("ids-main"));
        assert!(at("ids-tools") < at("ids-ntml"));
        let main = &with_panel[with_panel.find("<div id=\"ids-main\"").unwrap()..at("ids-ntml")];
        assert_eq!(main.matches("<div").count(), main.matches("</div>").count());
        assert!(with_panel.contains("aria-controls=\"ids-ntml-content\" aria-expanded=\"true\""));
        // KDEN's gates, when it has a procedure: its page's corridor and gate tables, with the same
        // ids, and the line over them; the arrival section stays (no `ids-arr-section`) and says
        // when the flow has no gates
        let gate_ids = [
            "ids-kden",
            "ids-kden-title",
            "ids-kden-dep-name",
            "ids-kden-arr-name",
            "ids-kden-none",
            "ids-kden-body",
            "ids-arr-empty",
        ];
        let gate_fields = ["direction", "rwy", "gates", "gate", "stars"];
        for id in gate_ids
            .iter()
            .chain(&dep_ids)
            .chain(&arr_ids)
            .chain(&["ids-dep-name", "ids-arr-name"])
        {
            assert!(
                !overview.contains(&format!("id=\"{id}\"")),
                "unexpected {id}"
            );
        }
        for ntml in [None, Some(panel)] {
            let feed = ntml.is_some();
            let with_gates = render(
                "ids/base.jinja",
                context! {
                    rows => snapshot.rows.clone(), updated_at => "", ntml,
                    kden_gates => snapshot.gate_panel(),
                    weather_warnings => state.weather_warnings.list(Utc::now()),
                },
            );
            has(&with_gates, "id", &common);
            has(&with_gates, "id", &overview_ids);
            has(&with_gates, "id", &gate_ids);
            has(&with_gates, "id", &dep_ids);
            has(&with_gates, "id", &arr_ids[1..]);
            has(&with_gates, "data-field", &gate_fields);
            assert!(!with_gates.contains("id=\"ids-arr-section\""));
            // in the head, where the NTML panel was until vzdv-work#69: after the clock, before
            // the filters and the airport table; one copy of /ids/KDEN's tables. The NTML sidebar
            // is not in the head (vzdv-work#83): it follows the whole main content
            let at = |id: &str| with_gates.find(&format!("id=\"{id}\"")).unwrap();
            assert!(at("ids-clock") < at("ids-warnings"));
            assert!(at("ids-warnings") < at("ids-kden"));
            assert!(at("ids-kden") < at("ids-filters"));
            assert!(at("ids-filters") < at("ids-airports-table"));
            if feed {
                assert!(at("ids-tools") < at("ids-ntml"));
            }
            assert_eq!(with_gates.matches("id=\"ids-dep-table\"").count(), 1);
            assert_eq!(with_gates.matches("id=\"ids-arr-table\"").count(), 1);
            // vzdv-work#76: the main content's six parts are panels, each named once, all inside
            // the main content; the NTML sidebar follows the main content's end, and is the panel
            // `ntml` since vzdv-work#105 (named on the sidebar itself, once)
            let page = &with_gates[at("ids-page")..];
            let main_start = page.find("<div id=\"ids-main\"").unwrap();
            let main_end = main_start + closing_div(&page[main_start..]);
            for name in PANELS {
                let attribute = format!(" data-panel=\"{name}\"");
                assert_eq!(page.matches(&attribute).count(), 1, "{name}");
                let at_panel = page.find(&attribute).unwrap();
                assert!(main_start < at_panel && at_panel < main_end, "{name}");
            }
            assert_eq!(
                page.matches(" data-panel=").count(),
                PANELS.len() + usize::from(feed)
            );
            if feed {
                let at_sidebar = page.find("<aside id=\"ids-ntml\"").unwrap();
                let sidebar = &page[at_sidebar..];
                let sidebar = &sidebar[..sidebar.find('>').unwrap()];
                assert!(sidebar.contains(" data-panel=\"ntml\""));
                assert!(main_end < at_sidebar);
            } else {
                assert!(!page.contains(" data-panel=\"ntml\""));
            }
            // the stale-data warning is in none: between the KDEN panel and the airports panel
            let at_attribute = |name: &str| page.find(&format!(" data-panel=\"{name}\"")).unwrap();
            assert!(at_attribute("kden") < page.find("id=\"ids-warning\"").unwrap());
            assert!(page.find("id=\"ids-warning\"").unwrap() < at_attribute("airports"));
            assert!(at_attribute("airports") < page.find("id=\"ids-filters\"").unwrap());
            assert!(page.find("id=\"ids-airports-table\"").unwrap() < at_attribute("plans"));
        }
        // the panels of the page without KDEN's tables and the weather warnings: the other four
        let page = &overview[overview.find("id=\"ids-page\"").unwrap()..];
        assert_eq!(page.matches(" data-panel=").count(), PANELS.len() - 2);
        assert!(!page.contains(" data-panel=\"kden\""));
        assert!(!page.contains(" data-panel=\"warnings\""));
        // KDEN (a split airport) and KAPA
        for detail in [
            snapshot.airports["KDEN"].clone(),
            snapshot.airports["KAPA"].clone(),
        ] {
            let html = render(
                "ids/airport.jinja",
                context! { detail => detail.clone(), updated_at => "" },
            );
            has(&html, "id", &common);
            has(&html, "id", &airport_ids);
            has(&html, "id", &flight_plan_ids);
            // the overview's panels are its own (vzdv-work#76), and arranging them (vzdv-work#77)
            assert!(!html.contains(" data-panel="));
            assert!(!html.contains("ids-layout"));
            if detail.is_split {
                has(&html, "id", &dep_ids);
                has(&html, "id", &arr_ids);
                has(&html, "data-field", &airport_fields);
            }
        }
        // airports without a procedure, with and without a runway estimate
        let estimate_ids = [
            "ids-est",
            "ids-est-rwy",
            "ids-est-wind",
            "ids-est-reason",
            "ids-est-basis",
            "ids-est-end",
            "ids-est-along",
            "ids-est-crosswind",
            "ids-est-heading",
            "ids-est-source",
            "ids-est-none",
            "ids-conditions",
            "ids-weather",
            "ids-metar",
        ];
        let mut with_runway = snapshot.estimates["KGXY"].clone();
        with_runway.runway = Some(RunwayEstimate {
            runway: "28".into(),
            wind: "280° at 15 kt".into(),
            basis: Some("Most headwind".into()),
            along: Some("Headwind 15 kt".into()),
            crosswind: Some("Crosswind 1 kt".into()),
            heading: Some("285° true".into()),
            heading_source: Some("from OurAirports".into()),
        });
        for detail in [snapshot.estimates["KLIC"].clone(), with_runway] {
            let html = render("ids/estimate.jinja", context! { detail, updated_at => "" });
            has(&html, "id", &common);
            has(&html, "id", &estimate_ids);
            assert!(!html.contains(" data-panel="));
            has(&html, "id", &flight_plan_ids);
            assert!(html.contains("data-action=\"charts\""));
        }
    }

    /// On /ids the Charts lookup comes before Weather; the airport and estimate pages keep Weather first.
    #[tokio::test]
    async fn tools_put_charts_first_on_the_overview_only() {
        let state = state().await;
        let snapshot = get_snapshot(&state).await.unwrap();
        let render = |name: &str, ctx: minijinja::Value| {
            state
                .templates
                .get_template(name)
                .unwrap()
                .render(ctx)
                .unwrap()
        };
        let charts_first = |html: &str| {
            html.find("id=\"ids-charts-form\"").unwrap()
                < html.find("id=\"ids-weather-form\"").unwrap()
        };
        let overview = render(
            "ids/base.jinja",
            context! { rows => snapshot.rows.clone(), updated_at => "" },
        );
        assert!(charts_first(&overview));
        let with_panel = render(
            "ids/base.jinja",
            context! { rows => snapshot.rows.clone(), updated_at => "", ntml => ntml_panel_json() },
        );
        assert!(charts_first(&with_panel));
        let airport = render(
            "ids/airport.jinja",
            context! { detail => snapshot.airports["KDEN"].clone(), updated_at => "" },
        );
        assert!(!charts_first(&airport));
        let estimate = render(
            "ids/estimate.jinja",
            context! { detail => snapshot.estimates["KLIC"].clone(), updated_at => "" },
        );
        assert!(!charts_first(&estimate));
    }

    /// KDEN's arrival-gate table has a row for each gate of the arrival flow in use and
    /// each runway its STARs land on, with those STARs. Every KDEN flow has gates; for
    /// a flow without any, the table would be hidden with its heading, while the
    /// arrival runways at the top of the page stay.
    #[tokio::test]
    async fn kden_arrival_gate_table_shows_the_gates_of_the_arrival_flow_in_use() {
        let state = state().await;
        let AirportProcedure::Split(kden) = &state.ids_config.0["KDEN"] else {
            panic!("KDEN is a split airport");
        };
        let snapshot = get_snapshot(&state).await.unwrap();
        let render = |detail: AirportDetail| {
            state
                .templates
                .get_template("ids/airport.jinja")
                .unwrap()
                .render(context! { detail, updated_at => "" })
                .unwrap()
        };
        let flow_rows = |name: &str| {
            let side = FlowSide {
                name: name.to_string(),
                variant: None,
                rwys: kden.arr_flows[name].rwys.clone(),
                source: FlowSource::Atis,
            };
            build_arr_rows(&side, &kden.arr_gates)
        };
        let arr_body = |html: &str| {
            let tbody = &html[html.find("<tbody id=\"ids-arr-rows\">").unwrap()..];
            tbody[..tbody.find("</tbody>").unwrap()].to_string()
        };

        // every configured arrival flow the page can show (a converging flow is
        // shown as one of its variants), as if an arrival ATIS selected it
        let mut shown = 0;
        for (name, flow) in kden.arr_flows.iter().sorted_by_key(|(name, _)| *name) {
            if !flow.variants.is_empty() {
                continue;
            }
            shown += 1;
            let rows = flow_rows(name);
            assert!(!rows.is_empty(), "{name} has no gates");
            let mut detail = snapshot.airports["KDEN"].clone();
            detail.arr_rows = rows.clone();
            let html = render(detail);
            assert!(!tag(&html, "ids-arr-section").contains("hidden"), "{name}");
            assert!(!tag(&html, "ids-arr-table").contains("hidden"), "{name}");
            let gates: Vec<_> = rows.iter().map(|row| row.gate.as_str()).dedup().collect();
            assert_eq!(gates, ["NE", "NW", "SE", "SW"], "{name}");
            assert!(rows.iter().map(|row| &row.key).all_unique(), "{name}");
            let tbody = arr_body(&html);
            assert_eq!(tbody.matches("<tr data-key=").count(), rows.len(), "{name}");
            for row in &rows {
                assert_eq!(row.key, format!("{} {}", row.gate, row.rwy), "{name}");
                assert!(flow.rwys.contains_key(&row.rwy), "{name}: {}", row.key);
                assert!(!row.stars.is_empty(), "{name}: {}", row.key);
                let gate_stars = &kden.arr_gates[&row.gate].stars;
                assert!(
                    row.stars.iter().all(|star| gate_stars.contains(star)),
                    "{name}: {}",
                    row.key
                );
                let key = format!("<tr data-key=\"{}\">", row.key);
                let tr = &tbody[tbody.find(&key).unwrap()..];
                let tr = &tr[..tr.find("</tr>").unwrap()];
                assert_eq!(cell(tr, "gate"), row.gate, "{name}: {}", row.key);
                assert_eq!(cell(tr, "rwy"), row.rwy, "{name}: {}", row.key);
                assert_eq!(
                    cell(tr, "stars"),
                    row.stars.join(" "),
                    "{name}: {}",
                    row.key
                );
            }
            // every STAR of every gate lands somewhere
            for (gate, info) in &kden.arr_gates {
                for star in &info.stars {
                    assert!(
                        rows.iter()
                            .any(|row| row.gate == *gate && row.stars.contains(star)),
                        "{name}: {star}"
                    );
                }
            }
        }
        assert_eq!(shown, 20);
        // a flow without gates: the section is hidden, heading and all
        let mut detail = snapshot.airports["KDEN"].clone();
        detail.arr_rows = Vec::new();
        let html = render(detail);
        assert!(tag(&html, "ids-arr-section").contains("hidden"));
        assert!(!arr_body(&html).contains("<tr"));
        let row = |gate: &str, rwy: &str, stars: &[&str]| serde_json::json!({ "key": format!("{gate} {rwy}"), "gate": gate, "rwy": rwy, "stars": stars });
        let east_all = serde_json::json!([
            row("NE", "8", &["AALLE", "LAWGR", "LANDR"]),
            row("NW", "8", &["FLATI", "LONGZ", "RAMMS", "TOMSN"]),
            row("SE", "7", &["CLASH", "NIIXX", "DANDD", "QUAIL"]),
            row("SW", "7", &["SSKII", "TBARR", "LARKS", "POWDR"]),
        ]);
        assert_eq!(
            serde_json::to_value(flow_rows("EAST ALL")).unwrap(),
            east_all
        );
        // a gate whose STARs land on different runways has a row for each runway,
        // its non-RNAV STARs on both
        let north_imc = serde_json::json!([
            row("NE", "35R", &["AALLE", "LAWGR", "LANDR"]),
            row("NW", "34R", &["FLATI", "LONGZ", "RAMMS", "TOMSN"]),
            row("SE", "35L", &["NIIXX", "DANDD", "QUAIL"]),
            row("SE", "35R", &["CLASH", "DANDD", "QUAIL"]),
            row("SW", "35L", &["TBARR", "LARKS", "POWDR"]),
            row("SW", "35R", &["SSKII", "LARKS", "POWDR"]),
        ]);
        assert_eq!(
            serde_json::to_value(flow_rows("NORTH IMC")).unwrap(),
            north_imc
        );

        // the served page: the stubbed 180° wind at 5 kt selects SOUTH CALM
        register_user(&state, true, "ZDV").await;
        let session = session();
        session
            .insert(SESSION_USER_INFO_KEY, user(true, true))
            .await
            .unwrap();
        let data = response_json(request(&state, &session, "/ids/KDEN/data").await).await;
        assert_eq!(data["detail"]["arr_name"], "SOUTH CALM");
        assert_eq!(data["detail"]["arr_variant"], serde_json::Value::Null);
        let south_calm = serde_json::json!([
            row("NE", "17R", &["AALLE", "LAWGR", "LANDR"]),
            row("NW", "16L", &["LONGZ", "RAMMS", "TOMSN"]),
            row("NW", "17R", &["FLATI", "RAMMS", "TOMSN"]),
            row("SE", "17R", &["CLASH", "NIIXX", "DANDD", "QUAIL"]),
            row("SW", "16R", &["SSKII", "TBARR", "LARKS", "POWDR"]),
        ]);
        assert_eq!(data["detail"]["arr_rows"], south_calm);
        let html = body_text(request(&state, &session, "/ids/KDEN").await).await;
        assert!(!tag(&html, "ids-arr-section").contains("hidden"));
        assert!(html.contains("Arrival Gates"));
        // not a converging flow: no half to name
        assert!(tag(&html, "ids-arr-variant").contains("hidden"));
        for key in ["NE 17R", "NW 16L", "NW 17R", "SE 17R", "SW 16R"] {
            assert!(html.contains(&format!("<tr data-key=\"{key}\">")), "{key}");
        }

        // an arrival ATIS on SOUTH EAST, a converging flow, with the 180° wind outside
        // its band: the first variant for VFR, with an issue that says so
        let state = self::state().await;
        set_online(&state, &["KAPA_ATIS", "KDEN_A_ATIS"]);
        sqlx::query(sql::UPSERT_ATIS_ENTRY)
            .bind("KDEN")
            .bind("SOUTH EAST")
            .bind("C")
            .bind(AtisType::Arrival)
            .bind("")
            .bind("")
            .bind(Utc::now())
            .bind("test")
            .bind("")
            .execute(&state.db)
            .await
            .unwrap();
        register_user(&state, true, "ZDV").await;
        let data = response_json(request(&state, &session, "/ids/KDEN/data").await).await;
        // named as the vATIS preset names it (vzdv-work#17), with the half's runways
        // and gates
        assert_eq!(data["detail"]["arr_name"], "SOUTH EAST");
        assert_eq!(
            data["detail"]["arr_variant"],
            "SOUTH EAST VISUAL (MORE SOUTH)"
        );
        assert_eq!(data["detail"]["arr_rwys"], "16L, 16R, 17R");
        let south_east = serde_json::json!([
            row("NE", "16L", &["AALLE", "LAWGR", "LANDR"]),
            row("NE", "17R", &["AALLE", "LAWGR", "LANDR"]),
            row("NW", "16L", &["FLATI", "LONGZ", "RAMMS", "TOMSN"]),
            row("NW", "16R", &["FLATI", "LONGZ", "RAMMS", "TOMSN"]),
            row("SE", "17R", &["CLASH", "NIIXX", "DANDD", "QUAIL"]),
            row("SW", "16R", &["SSKII", "TBARR", "LARKS", "POWDR"]),
        ]);
        assert_eq!(data["detail"]["arr_rows"], south_east);
        assert!(
            data["detail"]["issue"]
                .as_str()
                .unwrap()
                .contains("Arrival flow SOUTH EAST has no variant for this wind")
        );
        let html = body_text(request(&state, &session, "/ids/KDEN").await).await;
        assert!(!tag(&html, "ids-arr-section").contains("hidden"));
        assert!(html.contains("<tr data-key=\"NW 16L\">"));
        assert!(html.contains("Departure Corridors"));
        assert!(html.contains("id=\"ids-arr-rwys\""));
        assert!(html.contains("<div id=\"ids-arr-name\" class=\"text-muted\">SOUTH EAST</div>"));
        // the gate table says which half it shows
        assert!(!tag(&html, "ids-arr-variant").contains("hidden"));
        assert!(html.contains(">Half for this weather: SOUTH EAST VISUAL (MORE SOUTH)</p>"));
        // the overview's Flow column names it the same way
        let overview = response_json(request(&state, &session, "/ids/data").await).await;
        let kden_row = overview["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["icao"] == "KDEN")
            .unwrap();
        assert_eq!(kden_row["arr_name"], "SOUTH EAST");
        assert_eq!(kden_row["arr_rwys"], "16L, 16R, 17R");
        let html = body_text(request(&state, &session, "/ids").await).await;
        assert!(
            html.contains(
                "<span data-field=\"arr_name\" class=\"text-muted\">ARR: SOUTH EAST</span>"
            )
        );
        assert!(!html.contains("ARR: SOUTH EAST VISUAL"));
    }

    #[tokio::test]
    async fn configured_departure_rows_have_stable_unique_keys() {
        let state = state().await;
        for procedure in state.ids_config.0.values() {
            if let AirportProcedure::Split(procedure) = procedure {
                for (name, flow) in &procedure.dep_flows {
                    let side = FlowSide {
                        name: name.clone(),
                        variant: None,
                        rwys: flow.rwys.clone(),
                        source: FlowSource::Atis,
                    };
                    let rows = build_dep_rows(&side, &procedure.dep_corridors);
                    let keys: HashSet<_> = rows.iter().map(|row| &row.corridor).collect();
                    assert_eq!(keys.len(), rows.len());
                    assert_eq!(rows.len(), flow.rwys.values().flatten().count());
                }
            }
        }
    }

    #[tokio::test]
    async fn vatis_updates_replace_previous_and_disconnect_clears() {
        let state = state().await;
        let first = get_snapshot(&state).await.unwrap();
        assert_eq!(row(&first, "KAPA").atis_info, "No ATIS");

        assert_eq!(post_vatis(&state, json!({}), true).await, StatusCode::OK);
        assert_eq!(
            post_vatis(
                &state,
                json!({ "atisLetter": "C", "preset": "SOUTH VMC" }),
                true
            )
            .await,
            StatusCode::OK
        );
        let stored = stored_atis(&state).await;
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].atis_letter, "C");
        assert_eq!(stored[0].text_atis, "CENTENNIAL ATIS INFO B 1453Z.");
        // received time, not vATIS's clock
        assert!(Utc::now() - stored[0].timestamp < TimeDelta::minutes(1));

        // the update invalidates the cached snapshot right away
        let updated = get_snapshot(&state).await.unwrap();
        assert!(!Arc::ptr_eq(&first, &updated));
        assert!(row(&updated, "KAPA").atis_info.starts_with("ATIS C "));
        let detail = &updated.airports["KAPA"];
        assert_eq!(detail.atis.len(), 1);
        assert_eq!(detail.atis[0].airport_conditions, "VISUAL APCHS IN USE.");
        assert_eq!(detail.atis[0].age, "just now");

        let disconnect = json!({
            "preset": "", "atisLetter": "", "airportConditions": "", "notams": "", "textAtis": ""
        });
        assert_eq!(post_vatis(&state, disconnect, true).await, StatusCode::OK);
        assert!(stored_atis(&state).await.is_empty());
        let cleared = get_snapshot(&state).await.unwrap();
        assert_eq!(row(&cleared, "KAPA").atis_info, "No ATIS");
        assert_eq!(
            row(&cleared, "KAPA").flow.dep_source,
            Some(FlowSource::Matched)
        );
    }

    #[tokio::test]
    async fn vatis_updates_are_validated() {
        let state = state().await;
        for (changes, status) in [
            (
                json!({ "facility": "KBKF" }),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                json!({ "atisLetter": "BB" }),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                json!({ "atisLetter": "b" }),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (json!({ "preset": "" }), StatusCode::UNPROCESSABLE_ENTITY),
            (
                json!({ "textAtis": "X".repeat(MAX_ATIS_TEXT + 1) }),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                json!({ "atisType": "Combined" }),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
        ] {
            assert_eq!(
                post_vatis(&state, changes.clone(), true).await,
                status,
                "{changes}"
            );
        }
        assert!(stored_atis(&state).await.is_empty());
        // facility case doesn't matter
        assert_eq!(
            post_vatis(&state, json!({ "facility": "kapa" }), true).await,
            StatusCode::OK
        );
        assert_eq!(stored_atis(&state).await[0].facility, "KAPA");
    }

    #[tokio::test]
    async fn token_mode_controls_unsigned_updates() {
        let state = state_with(VatisJwtMode::Enforce).await;
        assert_eq!(
            post_vatis(&state, json!({}), false).await,
            StatusCode::UNAUTHORIZED
        );
        assert!(stored_atis(&state).await.is_empty());
        assert_eq!(post_vatis(&state, json!({}), true).await, StatusCode::OK);

        for mode in [VatisJwtMode::Log, VatisJwtMode::Off] {
            let state = state_with(mode).await;
            assert_eq!(post_vatis(&state, json!({}), false).await, StatusCode::OK);
            assert_eq!(stored_atis(&state).await.len(), 1);
        }
    }

    /// Log lines captured by [`capture_logs`], as "[LEVEL target] message".
    static LINES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

    struct Capture;

    /// The SQL statements sqlx ran on a connection whose worker thread's name starts with
    /// [`COUNTED_THREADS`], as sqlx logs them (target `sqlx::query`, from that thread).
    static STATEMENTS: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());
    /// The worker threads of a pool whose statements a test counts ([`counted_pool`]).
    const COUNTED_THREADS: &str = "counted-sqlite-";

    impl log::Log for Capture {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }

        fn log(&self, record: &log::Record) {
            if record.target() == "sqlx::query" {
                let thread = std::thread::current();
                if let Some(name) = thread
                    .name()
                    .filter(|name| name.starts_with(COUNTED_THREADS))
                {
                    STATEMENTS
                        .lock()
                        .unwrap()
                        .push((name.to_owned(), record.args().to_string()));
                }
                return;
            }
            LINES.lock().unwrap().push(format!(
                "[{} {}] {}",
                record.level(),
                record.target(),
                record.args()
            ));
        }

        fn flush(&self) {}
    }

    static CAPTURE: Capture = Capture;

    /// A database like the tests' (in memory, its tables made), whose statements are counted
    /// in [`STATEMENTS`] (see [`capture_logs`]): its connection's worker thread is named so, with
    /// the pool's own number. Gives the pool and that number, for [`statements`].
    pub(crate) async fn counted_pool() -> (sqlx::SqlitePool, String) {
        static POOLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        capture_logs();
        let tag = format!(
            "{COUNTED_THREADS}{}-",
            POOLS.fetch_add(1, Ordering::Relaxed)
        );
        let name = tag.clone();
        let options = sqlx::sqlite::SqliteConnectOptions::new()
            .in_memory(true)
            .thread_name(move |id| format!("{name}{id}"));
        let db = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        sqlx::raw_sql(sql::CREATE_TABLES)
            .execute(&db)
            .await
            .unwrap();
        (db, tag)
    }

    /// The statements run so far on the [`counted_pool`] `tag`, in order.
    pub(crate) fn statements(tag: &str) -> Vec<String> {
        STATEMENTS
            .lock()
            .unwrap()
            .iter()
            .filter(|(thread, _)| thread.starts_with(tag))
            .map(|(_, statement)| statement.clone())
            .collect()
    }

    /// Send log lines, debug and up, to [`LINES`]; safe to call from every test.
    pub(crate) fn capture_logs() {
        static INSTALL: std::sync::Once = std::sync::Once::new();
        INSTALL.call_once(|| {
            log::set_logger(&CAPTURE).expect("no other logger is installed in these tests");
            log::set_max_level(log::LevelFilter::Debug);
        });
    }

    /// The captured log lines that mention `needle`.
    pub(crate) fn logged(needle: &str) -> Vec<String> {
        LINES
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.contains(needle))
            .cloned()
            .collect()
    }

    #[test]
    fn facility_for_log_keeps_only_a_short_plain_form() {
        // a facility like the configured ones is kept whole
        let config: ConfigIDS = serde_json::from_str(include_str!("../../../ids.json")).unwrap();
        for key in config.0.keys() {
            assert_eq!(facility_for_log(key), format!("{key:?}"));
        }
        assert_eq!(facility_for_log("kbkf_2-x"), r#""kbkf_2-x""#);
        assert_eq!(facility_for_log(""), r#""""#);
        // anything but ASCII letters, digits, '_' and '-' is replaced
        assert_eq!(facility_for_log("<b>K\n</b>"), r#""?b?K???b?""#);
        assert_eq!(facility_for_log("KÄPA \"x\""), r#""K?PA??x?""#);
        // at most 16 characters, with the length sent in bytes when cut
        assert_eq!(
            facility_for_log(&"A".repeat(16)),
            format!("{:?}", "A".repeat(16))
        );
        assert_eq!(
            facility_for_log("ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
            r#""ABCDEFGHIJKLMNOP" (cut from 26 bytes)"#
        );
        assert_eq!(
            facility_for_log(&"é".repeat(17)),
            format!("{:?} (cut from 34 bytes)", "?".repeat(16))
        );
    }

    /// Markup and line breaks in an unconfigured facility don't reach the log
    /// in any token mode, and the logs page shows log lines as escaped text.
    #[tokio::test]
    async fn unconfigured_facility_is_logged_sanitized_and_logs_page_escapes() {
        static DIRS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        capture_logs();
        let mut lines = Vec::new();
        for (marker, mode, status) in [
            ("Q58M0", VatisJwtMode::Off, StatusCode::UNPROCESSABLE_ENTITY),
            ("Q58M1", VatisJwtMode::Log, StatusCode::UNPROCESSABLE_ENTITY),
            ("Q58M2", VatisJwtMode::Enforce, StatusCode::UNAUTHORIZED),
        ] {
            let state = state_with(mode).await;
            let facility = format!("<b>{marker}</b>\n[ERROR] x");
            assert_eq!(
                post_vatis(&state, json!({ "facility": facility }), false).await,
                status,
                "{mode:?}"
            );
            assert!(stored_atis(&state).await.is_empty());
            let marked = logged(marker);
            assert!(!marked.is_empty(), "{mode:?}: nothing logged");
            for line in &marked {
                assert!(
                    !line.contains(['<', '>', '\n']),
                    "{mode:?}: markup or a line break logged: {line:?}"
                );
            }
            lines.extend(marked);
        }

        let dir = std::env::temp_dir().join(format!(
            "vzdv-site-logs-test-{}-{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        lines.push("<b>x</b>".to_string());
        std::fs::write(dir.join("vzdv_site.log"), lines.join("\n")).unwrap();
        let state = state().await;
        let admin = Some(UserInfo {
            is_admin: true,
            ..user(true, true)
        });
        let page = crate::endpoints::admin::render_logs_page(&state, &admin, &dir, 200);
        std::fs::remove_dir_all(&dir).unwrap();
        let page = page.unwrap();
        // minijinja's escape filter also escapes '/'
        assert!(page.contains("&lt;b&gt;x&lt;&#x2f;b&gt;"), "{page}");
        assert!(!page.contains("<b>"), "{page}");
        for marker in ["Q58M0", "Q58M1", "Q58M2"] {
            assert!(page.contains(marker), "{marker} not shown");
        }
    }

    #[tokio::test]
    async fn default_mode_needs_a_valid_token_to_change_or_clear_the_atis() {
        // the mode of a config file that doesn't set it, and of the example config
        let mode = vzdv::config::Config::default().ids.vatis_jwt;
        assert_eq!(mode, VatisJwtMode::Enforce);
        assert_eq!(example_config().ids.vatis_jwt, VatisJwtMode::Enforce);
        let state = state_with(mode).await;
        let now = Utc::now().timestamp();
        let refused = [
            None,
            Some(token(json!({ "exp": now - 600 }))),
            Some(token(json!({ "aud": "someone-else" }))),
            Some("not.a.token".to_string()),
        ];
        for bearer in &refused {
            assert_eq!(
                post_vatis_token(&state, json!({}), bearer.as_deref()).await,
                StatusCode::UNAUTHORIZED,
                "{bearer:?}"
            );
        }
        assert!(stored_atis(&state).await.is_empty());

        assert_eq!(post_vatis(&state, json!({}), true).await, StatusCode::OK);
        let shown = get_snapshot(&state).await.unwrap();
        assert!(row(&shown, "KAPA").atis_info.starts_with("ATIS B "));

        // neither a new letter nor an update without letter and preset (which
        // clears the ATIS) gets through without a valid token, and neither
        // marks the IDS for a rebuild
        let disconnect = json!({
            "preset": "", "atisLetter": "", "airportConditions": "", "notams": "", "textAtis": ""
        });
        for changes in [json!({ "atisLetter": "Q" }), disconnect.clone()] {
            for bearer in &refused {
                assert_eq!(
                    post_vatis_token(&state, changes.clone(), bearer.as_deref()).await,
                    StatusCode::UNAUTHORIZED,
                    "{changes} {bearer:?}"
                );
            }
        }
        let stored = stored_atis(&state).await;
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].atis_letter, "B");
        assert!(!state.ids_cache.dirty.load(Ordering::Acquire));

        // with a valid token the same update clears it
        assert_eq!(post_vatis(&state, disconnect, true).await, StatusCode::OK);
        assert!(stored_atis(&state).await.is_empty());
    }

    #[tokio::test]
    async fn offline_atis_is_ignored_after_grace_period() {
        let state = state().await;
        set_online(&state, &[]);
        insert_atis(&state, "NORTH VMC", Utc::now() - TimeDelta::minutes(30)).await;
        let snapshot = get_snapshot(&state).await.unwrap();
        assert_eq!(row(&snapshot, "KAPA").atis_info, "No ATIS");

        // a fresh update counts even before the feed lists the station
        insert_atis(&state, "NORTH VMC", Utc::now()).await;
        expire(&state).await;
        let snapshot = get_snapshot(&state).await.unwrap();
        assert!(row(&snapshot, "KAPA").atis_info.starts_with("ATIS B "));

        // without the feed, trust the stored data
        let now = Utc::now();
        let atis = stored_atis(&state).await;
        assert_eq!(
            live_atis(atis.clone(), None, now + TimeDelta::hours(1)).len(),
            1
        );
        let online = HashSet::from(["KAPA_ATIS".to_string()]);
        assert_eq!(
            live_atis(atis, Some(&online), now + TimeDelta::hours(1)).len(),
            1
        );
    }

    #[tokio::test]
    async fn suggestion_shows_when_atis_disagrees_with_weather() {
        let state = state().await;
        // KDEN is south in the stubbed weather, so KAPA matches it south
        insert_atis(&state, "NORTH VMC", Utc::now()).await;
        let snapshot = get_snapshot(&state).await.unwrap();
        let apa = row(&snapshot, "KAPA");
        assert_eq!(apa.suggestion.as_deref(), Some("SOUTH VMC"));
        assert!(snapshot.airports["KAPA"].suggestion_differs);

        insert_atis(&state, "SOUTH VMC", Utc::now()).await;
        expire(&state).await;
        let snapshot = get_snapshot(&state).await.unwrap();
        assert_eq!(row(&snapshot, "KAPA").suggestion, None);
        assert_eq!(
            snapshot.airports["KAPA"].suggestion.as_deref(),
            Some("SOUTH VMC")
        );
        let den = &snapshot.airports["KDEN"];
        assert_eq!(
            den.suggestion.as_deref(),
            Some("D SOUTH CALM / A SOUTH CALM")
        );
        assert_eq!(den.flow.dep_source, Some(FlowSource::Weather));
    }

    /// The airports with a procedure in `ids.json`, as the list shows them.
    const PROCEDURE_AIRPORTS: [&str; 15] = [
        "KAPA", "KASE", "KBJC", "KCFO", "KCOS", "KCPR", "KCYS", "KDEN", "KEGE", "KFMN", "KFNL",
        "KGJT", "KGUR", "KPUB", "KRAP",
    ];

    /// Stub the METARs of the one weather request.
    fn set_weather(state: &AppState, metars: &[&str]) {
        let weather: Vec<_> = metars
            .iter()
            .map(|metar| vzdv::aviation::parse_metar(metar).unwrap())
            .collect();
        state.cache.insert(
            "METAR_FULL".into(),
            CacheEntry::new(serde_json::to_string(&weather).unwrap()),
        );
    }

    fn idents(snapshot: &IdsSnapshot) -> Vec<&str> {
        snapshot.rows.iter().map(|row| row.icao.as_str()).collect()
    }

    pub(crate) async fn roster_session(state: &AppState) -> Session {
        register_user(state, true, "ZDV").await;
        let session = session();
        session
            .insert(SESSION_USER_INFO_KEY, user(true, true))
            .await
            .unwrap();
        session
    }

    /// Put the facility's SOPs and LOAs (the resources page's, December 2026)
    /// in the resource table.
    pub(crate) async fn insert_facility_documents(state: &AppState) {
        for line in include_str!("../../../vzdv/tests/data/facility_documents.tsv").lines() {
            let [category, name, file_name, updated] =
                line.split('\t').collect::<Vec<_>>().try_into().unwrap();
            let updated = chrono::NaiveDate::parse_from_str(updated, "%Y-%m-%d")
                .unwrap()
                .and_hms_opt(0, 0, 0)
                .unwrap()
                .and_utc();
            sqlx::query(sql::CREATE_NEW_RESOURCE)
                .bind(category)
                .bind(name)
                .bind(file_name)
                .bind(None::<String>)
                .bind(updated)
                .execute(&state.db)
                .await
                .unwrap();
        }
    }

    /// The page's HTML with each run of whitespace as one space.
    pub(crate) fn squeezed(html: &str) -> String {
        html.split_whitespace().join(" ")
    }

    /// The `<section>` with this id, up to its end.
    fn section_with_id<'a>(html: &'a str, id: &str) -> &'a str {
        let start = html
            .find(&format!("<section id=\"{id}\""))
            .unwrap_or_else(|| panic!("no section {id}"));
        let rest = &html[start..];
        &rest[..rest.find("</section>").unwrap()]
    }

    /// A fixture document as a list shows it: name, file name, date posted.
    type Listed = (&'static str, &'static str, &'static str);

    const KBJC_DOCUMENTS: [Listed; 4] = [
        (
            "BJC ATCT - 7110.10A",
            "8d0f7597-9996-42f3-bdac-9f7c302b2e4a_bjc-atct-711010a.pdf",
            "12/26/2023",
        ),
        (
            "D01 TRACON - 7110.1E",
            "e2822f8b-2286-4a32-b8bc-c40343aa986a_D01 TRACON SOP - 7110.1E.pdf",
            "04/05/2026",
        ),
        (
            "Satellite-D01",
            "4442af92-a1ac-471e-8e68-4dfc950c14eb_Satellite-D01 LOA.pdf",
            "08/03/2026",
        ),
        (
            "D01-ZDV",
            "865e1fee-21b2-4fc4-855b-455056bcae93_ZDV-D01 LOA (1).pdf",
            "08/09/2026",
        ),
    ];

    const KRCA_DOCUMENTS: [Listed; 2] = [
        (
            "RAP/RCA ATCT/RAPCON",
            "776917ef-4bb6-4086-9256-21812a97db6e_raprca-atctrapcon.pdf",
            "12/26/2023",
        ),
        (
            "RCA-ZDV",
            "74472bf7-3e9e-418c-99dd-59320272b444_rca-zdv.pdf",
            "12/26/2023",
        ),
    ];

    /// ZDV's LOAs with the neighbouring centers.
    const EXTERNAL_DOCUMENTS: [Listed; 5] = [
        (
            "ZAB-ZDV",
            "ef1dbe97-d2f2-4251-ac3d-cc19fdd91da7_zab-zdv.pdf",
            "12/26/2023",
        ),
        (
            "ZKC-ZDV",
            "3f34b9f7-e447-401e-a58a-508778d62017_ZDV_ZKC LOA.pdf",
            "08/20/2025",
        ),
        (
            "ZLA-ZDV",
            "2cd0fba6-770f-4931-aaf2-f1d692062d9a_ZLA-ZDV LOA 1FEB26.pdf",
            "02/03/2026",
        ),
        (
            "ZLC-ZDV",
            "c2658e84-d943-4449-973f-93ea5b74d5cb_ZDV-ZLC LOA.pdf",
            "02/21/2025",
        ),
        (
            "ZMP-ZDV",
            "69cbc9a0-69cd-4caf-8cf3-de1ed99a7a2c_zmp-zdv.pdf",
            "12/26/2023",
        ),
    ];

    /// Assert that this part of a page lists exactly these documents, in this
    /// order, each linked to its file with its date.
    fn assert_lists(html: &str, documents: &[Listed]) {
        let mut from = 0;
        for (name, file_name, date) in documents {
            // the template escapes slashes in text, as on the resources page
            let (name, date) = (name.replace('/', "&#x2f;"), date.replace('/', "&#x2f;"));
            let item = format!(
                "<a href=\"/assets/{file_name}\" target=\"_blank\" rel=\"noopener\">{name}</a> \
                 <span class=\"text-muted small text-nowrap\" title=\"Posted on the resources page\">{date}</span>"
            );
            let at = html[from..]
                .find(&item)
                .unwrap_or_else(|| panic!("{item}\n{html}"));
            from += at + item.len();
        }
        assert_eq!(
            html.matches("target=\"_blank\"").count(),
            documents.len(),
            "{html}"
        );
    }

    /// An airport page's section, split into the airport's own list and the
    /// external LOAs.
    fn own_and_external(section: &str) -> (&str, &str) {
        section.split_at(
            section
                .find("<div id=\"ids-documents-external\"")
                .unwrap_or_else(|| panic!("no external LOAs\n{section}")),
        )
    }

    #[tokio::test]
    async fn kbjc_lists_its_sops_and_loas_then_the_external_loas() {
        let state = state().await;
        insert_facility_documents(&state).await;
        let session = roster_session(&state).await;
        let page = squeezed(&body_text(request(&state, &session, "/ids/KBJC").await).await);
        let section = section_with_id(&page, "ids-documents");
        assert!(section.starts_with(
            "<section id=\"ids-documents\" class=\"ids-tools-side pb-4\"> <h4>SOPs and LOAs</h4>"
        ));
        // at the top of the right-hand column, above the lookups
        assert!(
            page.find("id=\"ids-documents\"").unwrap() < page.find("id=\"ids-tools\"").unwrap()
        );
        let (own, external) = own_and_external(section);
        assert_lists(own, &KBJC_DOCUMENTS);
        assert!(external.contains("<h6 class=\"text-muted mb-2\">External LOAs (ZDV)</h6>"));
        assert_lists(external, &EXTERNAL_DOCUMENTS);
        assert!(!section.contains("No SOPs or LOAs"));

        let overview = squeezed(&body_text(request(&state, &session, "/ids").await).await);
        let at = |needle: &str| overview.find(needle).unwrap_or_else(|| panic!("{needle}"));
        // one button in the filters bar opens one dialog, outside the table
        assert_eq!(
            overview
                .matches("data-bs-target=\"#ids-documents-modal\"")
                .count(),
            1
        );
        assert!(at("id=\"ids-filters\"") < at("id=\"ids-documents-button\""));
        assert!(at("id=\"ids-documents-button\"") < at("id=\"ids-airports-table\""));
        assert!(at("</table>") < at("id=\"ids-documents-modal\""));
        // the external LOAs once, first, then each airport's own
        assert_eq!(overview.matches("id=\"ids-documents-ZDV\"").count(), 1);
        assert!(at("id=\"ids-documents-ZDV\"") < at("id=\"ids-documents-KAPA\""));
        let zdv = section_with_id(&overview, "ids-documents-ZDV");
        assert!(zdv.contains("<h6>ZDV</h6>"));
        assert_lists(zdv, &EXTERNAL_DOCUMENTS);
        let kbjc = section_with_id(&overview, "ids-documents-KBJC");
        assert!(kbjc.contains("<h6><a href=\"/ids/KBJC\">KBJC</a></h6>"));
        assert_lists(kbjc, &KBJC_DOCUMENTS);
        assert_eq!(overview.matches(">ZAB-ZDV</a>").count(), 1);
    }

    #[tokio::test]
    async fn an_estimate_airport_has_the_section_only_with_an_entry() {
        let state = state().await;
        insert_facility_documents(&state).await;
        let session = roster_session(&state).await;
        // KRCA isn't in ids.json, and lists KRAP's documents
        assert!(matches!(
            AirportPage::of(&state, "KRCA"),
            Some(AirportPage::Estimate)
        ));
        let page = squeezed(&body_text(request(&state, &session, "/ids/KRCA").await).await);
        let section = section_with_id(&page, "ids-documents");
        assert!(
            page.find("id=\"ids-documents\"").unwrap() < page.find("id=\"ids-tools\"").unwrap()
        );
        let (own, external) = own_and_external(section);
        assert_lists(own, &KRCA_DOCUMENTS);
        assert_lists(external, &EXTERNAL_DOCUMENTS);
        // and has its block in the overview's dialog
        let overview = squeezed(&body_text(request(&state, &session, "/ids").await).await);
        let krca = section_with_id(&overview, "ids-documents-KRCA");
        assert!(krca.contains("<h6><a href=\"/ids/KRCA\">KRCA</a></h6>"));
        assert_lists(krca, &KRCA_DOCUMENTS);
        // KDRO has no entry: no section
        assert!(matches!(
            AirportPage::of(&state, "KDRO"),
            Some(AirportPage::Estimate)
        ));
        let page = body_text(request(&state, &session, "/ids/KDRO").await).await;
        assert!(page.contains("id=\"ids-tools\""));
        assert!(!page.contains("id=\"ids-documents"));
        assert!(!page.contains("SOPs and LOAs"));
    }

    #[tokio::test]
    async fn an_airport_without_sops_or_loas_says_so() {
        let state = state_where(|state| {
            state.ids_documents.0.remove("KGUR");
        })
        .await;
        insert_facility_documents(&state).await;
        let session = roster_session(&state).await;
        let empty = "<p class=\"text-muted mb-0\">No SOPs or LOAs are listed for KGUR.</p>";
        let page = squeezed(&body_text(request(&state, &session, "/ids/KGUR").await).await);
        let (own, external) = own_and_external(section_with_id(&page, "ids-documents"));
        assert!(own.contains(empty));
        assert_lists(own, &[]);
        assert_lists(external, &EXTERNAL_DOCUMENTS);
        let overview = squeezed(&body_text(request(&state, &session, "/ids").await).await);
        assert!(section_with_id(&overview, "ids-documents-KGUR").contains(empty));
        assert_eq!(overview.matches("No SOPs or LOAs are listed").count(), 1);
        // the external LOAs, then a block for every airport in ids.json, mapped
        // or not, and KRCA, by identifier
        let blocks: Vec<&str> = overview
            .match_indices("<section id=\"ids-documents-")
            .map(|(at, prefix)| {
                let rest = &overview[at + prefix.len()..];
                &rest[..rest.find('"').unwrap()]
            })
            .collect();
        let mut airports: Vec<&str> = state.ids_config.0.keys().map(String::as_str).collect();
        airports.push("KRCA");
        airports.sort_unstable();
        assert_eq!(blocks[0], "ZDV");
        assert_eq!(blocks[1..], airports);
        assert_eq!(blocks.len(), 17);
    }

    #[tokio::test]
    async fn every_airport_of_the_shipped_mapping_has_a_page() {
        let state = state().await;
        let mapping = &state.ids_documents;
        for icao in mapping.0.keys().filter(|key| *key != EXTERNAL_KEY) {
            assert!(AirportPage::of(&state, icao).is_some(), "{icao}");
        }
        // the start-up check agrees
        let gaps = mapping.coverage_gaps(&state.ids_config, |icao| {
            AirportPage::of(&state, icao).is_some()
        });
        assert_eq!(gaps, Default::default());
        assert!(AirportPage::of(&state, EXTERNAL_KEY).is_none());
    }

    #[tokio::test]
    async fn sops_and_loas_are_shown_only_to_roster_members() {
        let state = state().await;
        insert_facility_documents(&state).await;
        for logged_in in [false, true] {
            let session = session();
            if logged_in {
                // not on the roster in the DB
                session
                    .insert(SESSION_USER_INFO_KEY, user(true, true))
                    .await
                    .unwrap();
            }
            for path in ["/ids", "/ids/KBJC"] {
                let response = request(&state, &session, path).await;
                assert_eq!(response.status(), StatusCode::SEE_OTHER, "{path}");
                assert_eq!(response.headers()["location"], "/");
                assert!(
                    !body_text(response).await.contains("SOPs and LOAs"),
                    "{path}"
                );
            }
        }
    }

    #[test]
    fn ids_identifiers_add_k_to_three_letter_codes_only() {
        assert_eq!(ids_ident("GXY"), "KGXY");
        assert_eq!(ids_ident("1V6"), "1V6");
        assert_eq!(ids_ident("C08"), "C08");
        assert_eq!(ids_ident("1"), "1");
        // every airport with a procedure is a config airport under its ids.json key
        let config = example_config();
        let idents: HashSet<String> = config
            .airports
            .all
            .iter()
            .map(|a| ids_ident(&a.code))
            .collect();
        assert_eq!(idents.len(), config.airports.all.len());
        for icao in PROCEDURE_AIRPORTS {
            assert!(idents.contains(icao), "{icao}");
        }
    }

    #[tokio::test]
    async fn without_flight_plans_only_airports_with_a_procedure_are_listed() {
        let state = state().await;
        let snapshot = get_snapshot(&state).await.unwrap();
        assert_eq!(idents(&snapshot), PROCEDURE_AIRPORTS);
        for row in &snapshot.rows {
            assert!(row.towered, "{}", row.icao);
            assert!(!row.has_traffic, "{}", row.icao);
            assert_eq!(row.estimate_note, None, "{}", row.icao);
        }
        // every other config airport still has its page, the four towered
        // ones without a procedure among them
        assert_eq!(
            snapshot.estimates.len(),
            state.config.airports.all.len() - PROCEDURE_AIRPORTS.len()
        );
        let towered: Vec<_> = snapshot
            .estimates
            .values()
            .filter(|estimate| estimate.towered)
            .map(|estimate| estimate.icao.as_str())
            .sorted()
            .collect();
        assert_eq!(towered, ["KAFF", "KBKF", "KFCS", "KRCA"]);
        let html = body_text(request(&state, &roster_session(&state).await, "/ids").await).await;
        assert_eq!(html.matches("<tr data-key=\"K").count(), 15);
        assert!(!html.contains("Estimated from the wind<"));
    }

    #[tokio::test]
    async fn flight_plans_and_prefiles_list_airports_without_a_procedure() {
        let state = state().await;
        set_weather(
            &state,
            &[
                "KGXY 121853Z 28015G22KT 10SM CLR 05/M05 A3001",
                "KLMO 121853Z 00000KT 10SM CLR 05/M05 A3002",
                "KDEN 121853Z 18005KT 10SM CLR 05/M05 A3003",
            ],
        );
        let read = feed_read(
            &state,
            super::super::ids_traffic::tests::sample_feed(),
            Utc::now(),
        );
        set_feed(&state, &read);
        let snapshot = get_snapshot(&state).await.unwrap();
        let idents = idents(&snapshot);
        // the airports with a procedure and the listed ones: those with a
        // flight plan first, then the rest, each by identifier
        assert_eq!(idents[..6], ["1V6", "KCFO", "KCOS", "KFLY", "KGXY", "KLMO"]);
        let others: Vec<&str> = PROCEDURE_AIRPORTS
            .into_iter()
            .filter(|icao| !["KCFO", "KCOS"].contains(icao))
            .collect();
        assert_eq!(idents[6..], others);
        // only ever alternates: not listed
        assert!(!idents.contains(&"KBDU") && !idents.contains(&"KEIK"));
        // airports with a procedure are marked
        assert!(row(&snapshot, "KCOS").has_traffic);
        assert!(row(&snapshot, "KCFO").has_traffic);
        assert!(!row(&snapshot, "KDEN").has_traffic);

        let gxy = row(&snapshot, "KGXY");
        assert!(gxy.has_traffic && !gxy.towered);
        assert_eq!(
            (gxy.flow.dep_rwys.as_str(), gxy.flow.arr_rwys.as_str()),
            ("28", "28")
        );
        assert_eq!(
            gxy.estimate_note.as_deref(),
            Some("Estimated from the wind")
        );
        assert_eq!(gxy.weather.wind.as_deref(), Some("280@15G22"));
        assert_eq!(gxy.atis_info, "—");
        // calm: the longest runway, as a whole
        let lmo = row(&snapshot, "KLMO");
        assert_eq!(lmo.flow.dep_rwys, "11/29");
        // no METAR in the stub
        let fly = row(&snapshot, "KFLY");
        assert_eq!(fly.flow.dep_rwys, "");
        assert_eq!(
            fly.estimate_note.as_deref(),
            Some("No METAR to estimate from")
        );
        assert_eq!(fly.weather.raw_metar, None);

        // each links to its page and looks up its charts by its identifier
        let session = roster_session(&state).await;
        let html = body_text(request(&state, &session, "/ids").await).await;
        for ident in ["KGXY", "1V6", "KFLY", "KLMO"] {
            assert!(
                html.contains(&format!(
                    "<tr data-key=\"{ident}\" data-traffic=\"true\" data-towered=\"false\">"
                )),
                "{ident}"
            );
            assert!(
                html.contains(&format!("href=\"/ids/{ident}\">{ident}</a>")),
                "{ident}"
            );
            assert!(
                html.contains(&format!("aria-label=\"Show {ident} charts\"")),
                "{ident}"
            );
        }
        assert!(
            html.contains("<tr data-key=\"KCOS\" data-traffic=\"true\" data-towered=\"true\">")
        );
        assert!(
            html.contains("<tr data-key=\"KDEN\" data-traffic=\"false\" data-towered=\"true\">")
        );
        assert!(html.contains("<span data-field=\"flow_name\" class=\"text-muted fst-italic\">Estimated from the wind</span>"));
        // and the same in the data the page refreshes from
        let data: serde_json::Value =
            serde_json::from_str(&body_text(request(&state, &session, "/ids/data").await).await)
                .unwrap();
        let rows = data["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 19);
        let gxy = rows.iter().find(|row| row["icao"] == "KGXY").unwrap();
        assert_eq!(gxy["has_traffic"], true);
        assert_eq!(gxy["towered"], false);
        assert_eq!(gxy["dep_rwys"], "28");
    }

    #[tokio::test]
    async fn airports_leave_the_list_after_the_linger() {
        let state = state().await;
        assert_eq!(state.config.ids.traffic_linger_minutes, 30);
        let start = Utc::now() - TimeDelta::hours(2);
        let gxy =
            json!({ "pilots": [{ "flight_plan": { "departure": "KGXY", "arrival": "KDEN" } }] });
        let snapshot_at = async |feed: serde_json::Value, minutes: i64| {
            set_feed(
                &state,
                &feed_read(&state, feed, start + TimeDelta::minutes(minutes)),
            );
            if state.ids_cache.current.read().await.is_some() {
                expire(&state).await;
            }
            get_snapshot(&state).await.unwrap()
        };
        let snapshot = snapshot_at(gxy.clone(), 0).await;
        assert!(idents(&snapshot).contains(&"KGXY"));
        assert!(row(&snapshot, "KGXY").has_traffic);
        assert!(row(&snapshot, "KDEN").has_traffic);
        // the flight has gone: listed for 30 minutes more, without the mark
        let snapshot = snapshot_at(json!({}), 1).await;
        assert!(!row(&snapshot, "KGXY").has_traffic);
        let snapshot = snapshot_at(json!({}), 30).await;
        assert!(idents(&snapshot).contains(&"KGXY"));
        let snapshot = snapshot_at(json!({}), 31).await;
        assert_eq!(idents(&snapshot), PROCEDURE_AIRPORTS);
        // the page is still there
        assert!(snapshot.estimates.contains_key("KGXY"));
    }

    #[tokio::test]
    async fn an_unreadable_feed_keeps_the_list_as_it_is() {
        let state = state().await;
        let read = feed_read(
            &state,
            super::super::ids_traffic::tests::sample_feed(),
            Utc::now() - TimeDelta::hours(3),
        );
        set_feed(&state, &read);
        let first = get_snapshot(&state).await.unwrap();
        assert_eq!(first.rows.len(), 19);
        // the feed can't be read for hours: no update and no expiry
        state.cache.insert(
            FEED_CACHE_KEY.into(),
            CacheEntry::new("invalid JSON".into()),
        );
        insert_atis(&state, "NORTH VMC", Utc::now() - TimeDelta::hours(2)).await;
        expire(&state).await;
        let second = get_snapshot(&state).await.unwrap();
        assert!(!Arc::ptr_eq(&first, &second));
        // the same airports; with their counts unknown, by identifier
        let mut before = idents(&first);
        before.sort_unstable();
        assert_eq!(idents(&second), before);
        assert!(row(&second, "KGXY").has_traffic);
        // without the feed, the stored ATIS is trusted, as before
        assert!(row(&second, "KAPA").atis_info.starts_with("ATIS B "));
        let session = roster_session(&state).await;
        for path in ["/ids", "/ids/data", "/ids/KGXY", "/ids/KGXY/data"] {
            assert_eq!(
                request(&state, &session, path).await.status(),
                StatusCode::OK,
                "{path}"
            );
        }
        // the flight plan counts are unknown, not 0, in the table and on the pages
        let unknown = FlightPlanCounts::UNKNOWN;
        assert_eq!(first.rows[0].flight_plans.total, Some(1));
        for row in &second.rows {
            assert_eq!(row.flight_plans, unknown, "{}", row.icao);
        }
        assert_eq!(second.airports["KDEN"].flight_plans, unknown);
        assert_eq!(second.estimates["KGXY"].flight_plans, unknown);
        let html = body_text(request(&state, &session, "/ids").await).await;
        let unknown_cell = |field: &str| {
            format!(
                "<span data-field=\"{field}\" class=\"text-muted\" title=\"Unknown: the VATSIM data feed can't be read\">?</span>"
            )
        };
        // in the three columns, and in the line beside or under the airport
        for field in [
            "departures",
            "arrivals",
            "total",
            "fp_departures",
            "fp_arrivals",
            "fp_total",
        ] {
            assert_eq!(html.matches(&unknown_cell(field)).count(), 19, "{field}");
        }
        let data: serde_json::Value =
            serde_json::from_str(&body_text(request(&state, &session, "/ids/data").await).await)
                .unwrap();
        for row in data["rows"].as_array().unwrap() {
            for field in ["departures", "arrivals", "total"] {
                assert!(row[field].is_null(), "{} {field}", row["icao"]);
            }
        }
        for (path, data_path, key) in [
            ("/ids/KDEN", "/ids/KDEN/data", "detail"),
            ("/ids/KGXY", "/ids/KGXY/data", "estimate"),
        ] {
            let html = body_text(request(&state, &session, path).await).await;
            assert!(html.contains("<span id=\"ids-fp-total\" class=\"text-muted\" title=\"Unknown: the VATSIM data feed can't be read\">?</span>"), "{path}");
            assert!(
                html.contains("<span id=\"ids-fp-unknown\" class=\"text-muted\">"),
                "{path}"
            );
            let data: serde_json::Value =
                serde_json::from_str(&body_text(request(&state, &session, data_path).await).await)
                    .unwrap();
            assert!(data[key]["total"].is_null(), "{data_path}");
        }
    }

    /// Departures, arrivals and their total for each airport in the table, the
    /// table's default order, and the same counts on the airports' pages.
    #[tokio::test]
    async fn flight_plan_counts_in_the_table_and_on_the_pages() {
        let state = state().await;
        let plan = |departure: &str, arrival: &str, alternate: &str| json!({ "flight_plan": { "departure": departure, "arrival": arrival, "alternate": alternate } });
        let feed = json!({
            "pilots": [
                plan("KDEN", "KCOS", "KPUB"),
                plan("KDEN", "KCOS", ""),
                plan("KAPA", "KDEN", "KCOS"),
                plan("KGXY", "KGXY", ""),
                // only an alternate here: not counted
                plan("KLAX", "KPHX", "KASE"),
            ],
            "prefiles": [plan("KCOS", "KAPA", "KRAP")],
        });
        set_feed(&state, &feed_read(&state, feed, Utc::now()));
        let snapshot = get_snapshot(&state).await.unwrap();
        let counts = |departures, arrivals| FlightPlanCounts {
            departures: Some(departures),
            arrivals: Some(arrivals),
            total: Some(departures + arrivals),
        };
        for (icao, expected) in [
            ("KDEN", counts(2, 1)),
            ("KCOS", counts(1, 2)),
            ("KAPA", counts(1, 1)),
            ("KGXY", counts(1, 1)),
            ("KASE", counts(0, 0)),
            ("KPUB", counts(0, 0)),
            ("KRAP", counts(0, 0)),
        ] {
            assert_eq!(row(&snapshot, icao).flight_plans, expected, "{icao}");
        }
        // total, highest first, ties by identifier
        let idents = idents(&snapshot);
        assert_eq!(idents[..4], ["KCOS", "KDEN", "KAPA", "KGXY"]);
        let others: Vec<&str> = PROCEDURE_AIRPORTS
            .into_iter()
            .filter(|icao| !["KCOS", "KDEN", "KAPA"].contains(icao))
            .collect();
        assert_eq!(idents[4..], others);

        // the page, in that order, with the sort it starts with
        let session = roster_session(&state).await;
        let html = body_text(request(&state, &session, "/ids").await).await;
        let positions: Vec<usize> = idents
            .iter()
            .map(|icao| html.find(&format!("<tr data-key=\"{icao}\"")).unwrap())
            .collect();
        assert!(positions.is_sorted(), "{idents:?}");
        assert!(html.contains("data-sort-key=\"total\" data-sort-dir=\"desc\""));
        assert!(html.contains(
            "<th id=\"ids-sort-total\" class=\"ids-count\" data-column=\"total\" \
             data-column-label=\"Total flight plans\" aria-sort=\"descending\">"
        ));
        assert!(html.contains(
            "<th id=\"ids-sort-icao\" data-column=\"icao\" data-column-label=\"Airport\" \
             data-column-fixed=\"true\" aria-sort=\"none\">"
        ));
        // every column left-aligned, and each airport's name the same width so the charts icons line up
        let start = html.find("<table id=\"ids-airports-table\"").unwrap();
        let table = &html[start..start + html[start..].find("</table>").unwrap()];
        assert!(!table.contains("text-end"));
        let name = "<strong class=\"ids-airport-name\"><a data-field=\"airport-link\"";
        assert_eq!(table.matches(name).count(), idents.len());
        // and in the template the page makes new rows from
        assert_eq!(html.matches(name).count(), idents.len() + 1);
        // departures green and arrivals red, in Bootstrap's dark-mode text tokens
        assert!(html.contains(".ids-fp-dep { color: var(--bs-success-text-emphasis); }"));
        assert!(html.contains(".ids-fp-arr { color: var(--bs-danger-text-emphasis); }"));
        // the counts' buttons under "Airport" on narrower screens
        assert!(html.contains(
            "id=\"ids-sort-total-compact\" class=\"ids-sort\" data-sort=\"total\" \
             title=\"Departures plus arrivals\" data-sorted=\"descending\""
        ));
        assert!(html.contains(
            "id=\"ids-sort-arrivals-compact\" class=\"ids-sort\" data-sort=\"arrivals\" \
             title=\"Arriving flight plans and prefiles\" data-sorted=\"none\""
        ));
        assert!(!html.contains("sorttable"));
        let cos = &html[positions[0]..positions[1]];
        assert!(cos.contains("<span data-field=\"departures\">1</span>"));
        assert!(cos.contains("<span data-field=\"arrivals\">2</span>"));
        assert!(cos.contains("<span data-field=\"total\">3</span>"));
        // the same in the line beside or under the airport
        assert!(cos.contains(
            "<span class=\"ids-fp-part\" data-column=\"departures\">\
             <span data-field=\"fp_departures\">1</span><span class=\"ids-fp-word\"> dep</span></span>\
             <span class=\"ids-fp-part\" data-column=\"arrivals\"><span class=\"ids-fp-sep\"> · </span>\
             <span data-field=\"fp_arrivals\">2</span><span class=\"ids-fp-word\"> arr</span></span>\
             <span class=\"ids-fp-part\" data-column=\"total\"><span class=\"ids-fp-sep\"> · </span>\
             <span data-field=\"fp_total\">3</span><span class=\"ids-fp-word\"> total</span></span>"
        ));
        // no flight plans: 0, not an empty cell
        let ase = &html[positions[4]..positions[5]];
        assert!(ase.contains("<span data-field=\"total\" class=\"text-muted\">0</span>"));
        assert!(ase.contains("<span data-field=\"fp_total\" class=\"text-muted\">0</span>"));
        assert!(!html.contains(">?<"));

        // the same in the data the page refreshes from
        let data: serde_json::Value =
            serde_json::from_str(&body_text(request(&state, &session, "/ids/data").await).await)
                .unwrap();
        let rows = data["rows"].as_array().unwrap();
        assert_eq!(rows[0]["icao"], "KCOS");
        assert_eq!(
            (
                &rows[0]["departures"],
                &rows[0]["arrivals"],
                &rows[0]["total"]
            ),
            (&json!(1), &json!(2), &json!(3))
        );
        assert_eq!(rows[4]["total"], 0);

        // and on the airports' pages: with a procedure, and untowered ones
        // without, listed or not
        for (icao, key, (departures, arrivals, total)) in [
            ("KDEN", "detail", (2, 1, 3)),
            ("KGXY", "estimate", (1, 1, 2)),
            ("KLMO", "estimate", (0, 0, 0)),
        ] {
            let html = body_text(request(&state, &session, &format!("/ids/{icao}")).await).await;
            let count = |id: &str, value: u32| {
                let class = if value == 0 {
                    " class=\"text-muted\""
                } else {
                    ""
                };
                format!("<span id=\"ids-fp-{id}\"{class}>{value}</span>")
            };
            assert!(html.contains(&count("departures", departures)), "{icao}");
            assert!(html.contains(&count("arrivals", arrivals)), "{icao}");
            // departing in green and arriving in red, number and word
            assert!(
                html.contains(&format!(
                    "<span class=\"ids-fp-dep\">{} departing</span>",
                    count("departures", departures)
                )),
                "{icao}"
            );
            assert!(
                html.contains(&format!(
                    "<span class=\"ids-fp-arr\">{} arriving</span>",
                    count("arrivals", arrivals)
                )),
                "{icao}"
            );
            assert!(html.contains(".ids-fp-dep { color: var(--bs-success-text-emphasis); }"));
            assert!(html.contains(&count("total", total)), "{icao}");
            assert!(
                html.contains("<span id=\"ids-fp-unknown\" class=\"text-muted\" hidden>"),
                "{icao}"
            );
            let data: serde_json::Value = serde_json::from_str(
                &body_text(request(&state, &session, &format!("/ids/{icao}/data")).await).await,
            )
            .unwrap();
            assert_eq!(
                (
                    &data[key]["departures"],
                    &data[key]["arrivals"],
                    &data[key]["total"]
                ),
                (&json!(departures), &json!(arrivals), &json!(total)),
                "{icao}"
            );
        }
        assert!(!snapshot.estimates["KGXY"].towered);
        assert!(!snapshot.estimates["KLMO"].towered);
    }

    /// The flight plans behind the counts (vzdv-work#50): a table at the bottom
    /// of each airport's page and a closed list under the overview's table,
    /// from the same feed read as the counts.
    #[tokio::test]
    async fn flight_plan_lists_on_the_pages_and_in_their_data() {
        let state = state().await;
        // each with its EOBT, the planned departure time (vzdv-work#84), as the feed gives it
        let plan = |callsign: &str,
                    departure: &str,
                    arrival: &str,
                    route: &str,
                    altitude: &str,
                    deptime: &str| {
            json!({ "cid": 1, "name": "A PILOT", "callsign": callsign, "flight_plan": {
                "departure": departure, "arrival": arrival, "route": route, "altitude": altitude,
                "aircraft_short": "B738", "deptime": deptime
            } })
        };
        let feed = json!({
            "pilots": [
                plan("UAL2", "KDEN", "KORD", "TOMSN6 TOMSN J10 <b>OBH</b>", "35000", "0100"),
                plan("AAL1", "KDEN", "KCOS", "DCT", "F100", ""),
                plan("SKW3", "KAPA", "KDEN", "", "", "0130"),
            ],
            "prefiles": [plan("N123", "KGXY", "KGXY", "", "", "2350")],
        });
        // read at 0045Z: N123's 2350Z was 55 minutes ago
        let read_at = DateTime::parse_from_rfc3339("2026-12-19T00:45:00Z")
            .unwrap()
            .to_utc();
        set_feed(&state, &feed_read(&state, feed, read_at));
        let snapshot = get_snapshot(&state).await.unwrap();
        let sides = |plans: &Option<Vec<AirportPlan>>| {
            plans
                .as_ref()
                .unwrap()
                .iter()
                .map(|p| (p.key.clone(), p.departs, p.arrives))
                .collect::<Vec<_>>()
        };
        let side = |key: &str, departs, arrives| (key.to_string(), departs, arrives);
        // by EOBT, not by callsign, each with its side; the same flight plans as the counts
        let den = &snapshot.airports["KDEN"];
        assert_eq!(
            sides(&den.plans),
            [
                side("UAL2", true, false),
                side("SKW3", false, true),
                side("AAL1", true, false)
            ]
        );
        assert_eq!(
            (den.flight_plans.departures, den.flight_plans.arrivals),
            (Some(2), Some(1))
        );
        assert_eq!(
            sides(&snapshot.airports["KCOS"].plans),
            [side("AAL1", false, true)]
        );
        assert!(sides(&snapshot.airports["KASE"].plans).is_empty());
        // an airport without a procedure; there and back is both sides
        assert_eq!(
            sides(&snapshot.estimates["KGXY"].plans),
            [side("N123", true, true)]
        );
        for (icao, detail) in &snapshot.airports {
            let plans = detail.plans.as_ref().unwrap();
            let departing = plans.iter().filter(|p| p.departs).count() as u32;
            let arriving = plans.iter().filter(|p| p.arrives).count() as u32;
            assert_eq!(Some(departing), detail.flight_plans.departures, "{icao}");
            assert_eq!(Some(arriving), detail.flight_plans.arrivals, "{icao}");
        }

        // the data the pages refresh from, with the rest of each plan for its card (vzdv-work#71): here its type
        let session = roster_session(&state).await;
        let details = |departure_time: &str| {
            json!({
                "flight_rules": "", "aircraft_type": "B738", "equipment_suffix": "", "equipment_codes": "",
                "alternate": "", "cruise_tas": "", "departure_time": departure_time, "enroute_time": "",
                "fuel_time": "", "remarks": "", "beacon_code": ""
            })
        };
        let data = response_json(request(&state, &session, "/ids/data").await).await;
        // with the EOBT as "HHMMZ", and empty for none
        assert_eq!(
            data["plans"],
            json!([
                { "key": "N123", "callsign": "N123", "departure": "KGXY", "eobt": "2350Z", "route": "", "arrival": "KGXY", "altitude": "", "dep_airport": "KGXY", "arr_airport": "KGXY", "local": true, "prefile": true, "details": details("2350") },
                { "key": "UAL2", "callsign": "UAL2", "departure": "KDEN", "eobt": "0100Z", "route": "TOMSN6 TOMSN J10 <b>OBH</b>", "arrival": "KORD", "altitude": "350", "dep_airport": "KDEN", "arr_airport": null, "local": false, "prefile": false, "details": details("0100") },
                { "key": "SKW3", "callsign": "SKW3", "departure": "KAPA", "eobt": "0130Z", "route": "", "arrival": "KDEN", "altitude": "", "dep_airport": "KAPA", "arr_airport": "KDEN", "local": true, "prefile": false, "details": details("0130") },
                { "key": "AAL1", "callsign": "AAL1", "departure": "KDEN", "eobt": "", "route": "DCT", "arrival": "KCOS", "altitude": "100", "dep_airport": "KDEN", "arr_airport": "KCOS", "local": true, "prefile": false, "details": details("") },
            ])
        );
        // nothing about the pilot beyond the callsign
        assert!(!data.to_string().contains("A PILOT"));
        let overview_plans = data["plans"].clone();
        let data = response_json(request(&state, &session, "/ids/KDEN/data").await).await;
        assert_eq!(
            data["detail"]["plans"][1],
            json!({ "key": "SKW3", "callsign": "SKW3", "departure": "KAPA", "eobt": "0130Z", "route": "", "arrival": "KDEN", "altitude": "", "departs": false, "arrives": true, "local": true, "prefile": false, "details": details("0130") })
        );
        let data = response_json(request(&state, &session, "/ids/KGXY/data").await).await;
        assert_eq!(data["estimate"]["plans"][0]["key"], "N123");

        // the overview: closed, under the table and before the lookups, its text escaped
        let html = body_text(request(&state, &session, "/ids").await).await;
        let at = |html: &str, needle: &str| html.find(needle).unwrap_or_else(|| panic!("{needle}"));
        assert!(html.contains(
            "<details id=\"ids-plans\" class=\"border rounded mb-2\" data-known=\"true\">"
        ));
        assert!(html.contains("Show all flight plans <span id=\"ids-plans-count\""));
        // with whether each is local (vzdv-work#85), for the colour the page's script gives it
        assert!(html.contains(
            "<tr data-key=\"AAL1\" data-dep=\"KDEN\" data-arr=\"KCOS\" data-local=\"true\">"
        ));
        assert!(
            html.contains("<tr data-key=\"UAL2\" data-dep=\"KDEN\" data-arr=\"\" data-local=\"\">")
        );
        // the Departure and Arrival switches, at their defaults: only departures
        let plans = &html[at(&html, "<details id=\"ids-plans\"")..];
        assert!(plans.contains("id=\"ids-plans-dep\" checked>"));
        assert!(plans.contains("id=\"ids-plans-arr\">"));
        assert!(plans.contains("<p id=\"ids-plans-none\" class=\"text-muted small mb-0\" hidden>"));
        // a hide button in each row, and the switch for hidden ones, off and disabled (vzdv-work#56)
        assert!(plans.contains("id=\"ids-plans-hidden\" disabled>"));
        assert!(
            plans.contains(
                "Show hidden flight plans (<span id=\"ids-plans-hidden-count\">0</span>)"
            )
        );
        // a small legend of the callsigns' colours (vzdv-work#85), the same on every page, once: each
        // word the start of the callsigns' titles, in their class; beside the switches, before the
        // list, and outside their group, as it is no control
        let legend = "<div class=\"ids-plans-legend small text-nowrap ms-auto mb-1\"><span class=\"text-body-secondary\">Callsign:</span> <span class=\"ids-fp-dep fw-semibold\">Departing</span> <span class=\"ids-fp-arr fw-semibold\">Arriving</span> <span class=\"ids-fp-local fw-semibold\" title=\"Departs from and lands at ZDV airports\">Local</span></div>";
        let legend_beside_switches = |page: &str| {
            assert_eq!(page.matches("class=\"ids-plans-legend").count(), 1);
            assert_eq!(page.matches(legend).count(), 1);
            let group = at(
                page,
                "<div class=\"d-flex flex-wrap column-gap-3 small mb-1\" role=\"group\" aria-label=\"Flight plans to list\">",
            );
            assert!(
                page[..group].ends_with(
                    "<div class=\"d-flex flex-wrap align-items-baseline column-gap-3\">\n"
                )
            );
            let switches = &page[group..at(page, legend)];
            assert_eq!(
                switches.matches("<div").count(),
                switches.matches("</div>").count()
            );
            assert!(at(page, legend) < at(page, "id=\"ids-plans-scroll\""));
        };
        legend_beside_switches(&html);
        assert!(at(plans, legend) < at(plans, "</details>"));
        let rows = &plans[..at(plans, "</details>")];
        assert_eq!(
            rows.matches("data-field=\"hide\"").count(),
            rows.matches("<tr data-key=").count()
        );
        assert!(rows.matches("data-field=\"hide\"").count() > 1);
        // no drag handle under the list here (vzdv-work#72): the panel's height replaces it (vzdv-work#78)
        assert!(!html.contains("id=\"ids-plans-resize\""));
        assert!(!html.contains("data-plans-box="));
        // the columns, in this order (vzdv-work#70, #122): the headers, each row's cells, and the
        // template the page's script adds rows from
        let headers = |table: &str| -> Vec<String> {
            table[..at(table, "</thead>")]
                .split("<th scope=\"col\"")
                .skip(1)
                .map(|th| {
                    let th = &th[at(th, ">") + 1..at(th, "</th>")];
                    th.replace("<span class=\"visually-hidden\">", "")
                        .replace("</span>", "")
                })
                .collect()
        };
        let cells = |row: &str| -> Vec<String> {
            row[..at(row, "</tr>")]
                .split("<td ")
                .skip(1)
                .map(|td| {
                    let td = &td[at(td, "data-field=\"") + 12..];
                    td[..at(td, "\"")].to_string()
                })
                .collect()
        };
        let columns = [
            "Callsign",
            "Type",
            "Departure",
            "Arrival",
            "Altitude",
            "Route",
            "Hide",
        ];
        let fields = [
            "callsign_cell",
            "aircraft",
            "departure",
            "arrival",
            "altitude",
            "route",
            "hide",
        ];
        assert_eq!(headers(plans), columns);
        assert_eq!(cells(&rows[at(rows, "<tr data-key=\"UAL2\"")..]), fields);
        assert_eq!(
            cells(&plans[at(plans, "<template id=\"ids-plans-template\">")..]),
            fields
        );
        assert!(!rows.contains("Destination"));
        // the side depends on the airports the table shows: each callsign, and the template's, comes uncoloured,
        // with no title and an empty hidden side, for the page's script to fill in (vzdv-work#85)
        let uncoloured = |callsign: &str| {
            format!(
                "<td data-field=\"callsign_cell\" class=\"fw-semibold text-nowrap\"><button type=\"button\" data-field=\"callsign\" class=\"ids-plans-callsign btn btn-link p-0 border-0 fw-semibold text-decoration-none\" title=\"Show flight plan\" aria-haspopup=\"dialog\">{callsign}</button><span data-field=\"side_text\" class=\"visually-hidden\"></span></td>"
            )
        };
        for callsign in ["N123", "UAL2", "SKW3", "AAL1"] {
            assert!(rows.contains(&uncoloured(callsign)), "{callsign}");
        }
        // the rows, not the legend above them
        let tbody = &rows[at(rows, "<tbody id=\"ids-plans-rows\">")..at(rows, "</tbody>")];
        assert!(!tbody.contains("ids-fp-"));
        assert!(
            plans[at(plans, "<template id=\"ids-plans-template\">")..].contains(&uncoloured(""))
        );
        // the filed altitude in hundreds of feet, and a dash for none
        assert!(rows.contains("<td data-field=\"altitude\" class=\"text-nowrap\">350</td>"));
        assert!(rows.contains("<td data-field=\"altitude\" class=\"text-nowrap\">100</td>"));
        assert!(rows.contains("<td data-field=\"altitude\" class=\"text-nowrap\">—</td>"));
        // the EOBT in the Departure cell, small and muted after the airport (vzdv-work#84), and a dash for none
        assert!(rows.contains("<td class=\"text-nowrap\"><span data-field=\"departure\">KDEN</span> <small data-field=\"eobt\" class=\"text-body-secondary\">0100Z</small></td>"));
        assert!(rows.contains("<td class=\"text-nowrap\"><span data-field=\"departure\">KDEN</span> <small data-field=\"eobt\" class=\"text-body-secondary\">—</small></td>"));
        assert!(plans.contains("<td class=\"text-nowrap\"><span data-field=\"departure\"></span> <small data-field=\"eobt\" class=\"text-body-secondary\"></small></td>"));
        assert!(html.contains("TOMSN6 TOMSN J10 &lt;b&gt;OBH&lt;"));
        assert!(!html.contains("<b>OBH"));
        assert!(at(&html, "id=\"ids-airports-table\"") < at(&html, "id=\"ids-plans\""));
        assert!(at(&html, "id=\"ids-plans\"") < at(&html, "id=\"ids-tools\""));
        // each callsign opens the card (vzdv-work#71), which is outside the closed list, with the
        // page's own data for it until the first refresh, escaped and nothing about the pilot
        assert!(rows.contains("<button type=\"button\" data-field=\"callsign\" class=\"ids-plans-callsign btn btn-link p-0 border-0 fw-semibold text-decoration-none\" title=\"Show flight plan\" aria-haspopup=\"dialog\">AAL1</button>"));
        let card = &plans[at(plans, "</details>")..];
        assert!(card.contains(
            "<dialog id=\"ids-plan-card\" class=\"ids-plan-card p-0\" aria-labelledby=\"ids-plan-card-title\">"
        ));
        let script = "<script type=\"application/json\" id=\"ids-plans-data\">";
        let own = &card[at(card, script) + script.len()..];
        let own: serde_json::Value = serde_json::from_str(&own[..at(own, "</script>")]).unwrap();
        assert_eq!(own, overview_plans);
        assert!(card.contains("TOMSN6 TOMSN J10 \\u003cb\\u003eOBH"));
        assert!(!html.contains("A PILOT"));

        // KDEN's page: the table at the bottom of the main column, which side, a dash for no route
        let html = body_text(request(&state, &session, "/ids/KDEN").await).await;
        let section = &html[at(&html, "<section id=\"ids-plans\"")..];
        assert!(at(&html, "id=\"ids-atis-template\"") < at(&html, "<section id=\"ids-plans\""));
        assert!(at(&html, "<section id=\"ids-plans\"") < at(&html, "id=\"ids-tools\""));
        assert!(section.contains(
            "<table id=\"ids-plans-table\" class=\"table table-sm small mb-0 ids-plans-table\">"
        ));
        let positions: Vec<usize> = ["UAL2", "SKW3", "AAL1"]
            .iter()
            .map(|key| at(section, &format!("<tr data-key=\"{key}\" ")))
            .collect();
        assert!(positions.is_sorted());
        let skw = &section[positions[1]..positions[2]];
        assert!(skw.starts_with("<tr data-key=\"SKW3\" data-dep=\"\" data-arr=\"true\">"));
        assert!(section.contains("<tr data-key=\"UAL2\" data-dep=\"true\" data-arr=\"\">"));
        assert!(section.contains("data-known=\"true\""));
        assert!(
            at(section, "id=\"ids-plans-dep\" checked>") < at(section, "id=\"ids-plans-table\"")
        );
        assert!(section.contains("id=\"ids-plans-arr\">"));
        assert!(section.contains("<p id=\"ids-plans-none\" class=\"text-muted mb-0\" hidden>"));
        assert!(section.contains("id=\"ids-plans-hidden\" disabled>"));
        legend_beside_switches(&html);
        assert!(at(section, legend) < at(section, "</section>"));
        assert!(skw.contains(
            "aria-label=\"Hide flight plan\"><i data-field=\"hide_icon\" class=\"bi bi-eye-slash\""
        ));
        // the same columns (vzdv-work#70); which side KDEN is on is no column of its own: the
        // callsign takes the colour of the page's departing or arriving count, and says the side
        // in its title and, hidden, to a screen reader
        assert_eq!(headers(section), columns);
        assert_eq!(cells(skw), fields);
        assert_eq!(
            cells(&section[at(section, "<template id=\"ids-plans-template\">")..]),
            fields
        );
        assert!(!section.contains("Dep / Arr") && !section.contains("side_dep"));
        // a local flight (vzdv-work#85), both ends among the config airports, is purple, and says so
        assert!(skw.contains("<td data-field=\"callsign_cell\" class=\"fw-semibold text-nowrap ids-fp-local\" title=\"Local: arriving\"><button type=\"button\" data-field=\"callsign\" class=\"ids-plans-callsign btn btn-link p-0 border-0 fw-semibold text-decoration-none\" title=\"Show flight plan\" aria-haspopup=\"dialog\">SKW3</button><span data-field=\"side_text\" class=\"visually-hidden\"> local: arriving</span></td>"));
        assert!(section.contains("<td data-field=\"callsign_cell\" class=\"fw-semibold text-nowrap ids-fp-local\" title=\"Local: departing\"><button type=\"button\" data-field=\"callsign\" class=\"ids-plans-callsign btn btn-link p-0 border-0 fw-semibold text-decoration-none\" title=\"Show flight plan\" aria-haspopup=\"dialog\">AAL1</button><span data-field=\"side_text\" class=\"visually-hidden\"> local: departing</span></td>"));
        assert!(section.contains("<td data-field=\"callsign_cell\" class=\"fw-semibold text-nowrap ids-fp-dep\" title=\"Departing\"><button type=\"button\" data-field=\"callsign\" class=\"ids-plans-callsign btn btn-link p-0 border-0 fw-semibold text-decoration-none\" title=\"Show flight plan\" aria-haspopup=\"dialog\">UAL2</button><span data-field=\"side_text\" class=\"visually-hidden\"> departing</span></td>"));
        assert!(skw.contains("<td data-field=\"arrival\" class=\"text-nowrap\">KDEN</td>"));
        assert!(skw.contains("<span data-field=\"departure\">KAPA</span> <small data-field=\"eobt\" class=\"text-body-secondary\">0130Z</small>"));
        assert!(html.contains(".ids-fp-dep { color: var(--bs-success-text-emphasis); }"));
        assert!(html.contains(".ids-fp-arr { color: var(--bs-danger-text-emphasis); }"));
        // the legend's purple is the callsigns' own rule: the value once
        assert!(html.contains(
            ".ids-plans-table td.ids-fp-local, .ids-plans-legend .ids-fp-local { color: #c29ffa; }"
        ));
        assert_eq!(html.matches("#c29ffa").count(), 1);
        assert!(html.contains(
            ".ids-plans-table .ids-fp-dep > *, .ids-plans-table .ids-fp-arr > *, .ids-plans-table .ids-fp-local > * { color: inherit; }"
        ));
        assert!(!html.contains("> [data-field=\"departure\"] {"));
        // a hidden plan listed again: its coloured callsign is dimmed less than the rest, so it stays readable
        assert!(html.contains("> td.ids-fp-arr, .ids-plans-table tr[data-hidden-plan=\"true\"] > td.ids-fp-local { opacity: .75; }"));
        // the row the script adds: no side until it fills one in
        let template = &section[at(section, "<template id=\"ids-plans-template\">")..];
        assert!(template.contains("<td data-field=\"callsign_cell\" class=\"fw-semibold text-nowrap\"><button type=\"button\" data-field=\"callsign\" class=\"ids-plans-callsign btn btn-link p-0 border-0 fw-semibold text-decoration-none\" title=\"Show flight plan\" aria-haspopup=\"dialog\"></button><span data-field=\"side_text\" class=\"visually-hidden\"></span></td>"));
        assert!(skw.contains("<td data-field=\"altitude\" class=\"text-nowrap\">—</td>"));
        assert!(
            skw.contains("<td data-field=\"route\" class=\"font-monospace text-muted\">—</td>")
        );
        assert!(section.contains("<p id=\"ids-plans-empty\" class=\"text-muted mb-0\" hidden>"));
        assert!(section.contains("id=\"ids-plans-template\""));
        // the same card, with the page's own data (vzdv-work#71)
        assert!(section.contains("<dialog id=\"ids-plan-card\""));
        assert!(section.contains("<script type=\"application/json\" id=\"ids-plans-data\">[{"));
        // the box and its drag handle, for this controller (vzdv-work#72)
        assert!(section.contains("<div id=\"ids-plans-scroll\" class=\"ids-plans-scroll\">"));
        assert!(at(section, "id=\"ids-plans-scroll\"") < at(section, "id=\"ids-plans-table\""));
        assert!(at(section, "id=\"ids-plans-table\"") < at(section, "id=\"ids-plans-resize\""));
        assert!(section.contains("data-plans-box=\"airport\" data-user=\"123\""));
        // none at KASE: said plainly, without a table
        let html = body_text(request(&state, &session, "/ids/KASE").await).await;
        assert!(html.contains("class=\"table table-sm small mb-0 ids-plans-table\" hidden>"));
        assert!(html.contains(
            "<p id=\"ids-plans-empty\" class=\"text-muted mb-0\">No flight plans or prefiles to or from KASE.</p>"
        ));
        // KGXY, without a procedure, has the same table
        let html = body_text(request(&state, &session, "/ids/KGXY").await).await;
        // there and back: both sides, and local (vzdv-work#85), so purple, and its title says both
        assert!(html.contains("<tr data-key=\"N123\" data-dep=\"true\" data-arr=\"true\">"));
        assert!(html.contains("<td data-field=\"callsign_cell\" class=\"fw-semibold text-nowrap ids-fp-local\" title=\"Local: departing and arriving (there and back)\"><button type=\"button\" data-field=\"callsign\" class=\"ids-plans-callsign btn btn-link p-0 border-0 fw-semibold text-decoration-none\" title=\"Show flight plan\" aria-haspopup=\"dialog\">N123</button><span data-field=\"side_text\" class=\"visually-hidden\"> local: departing and arriving (there and back)</span></td>"));
        legend_beside_switches(&html);

        // the feed can't be read: the lists are unknown, like the counts
        state.cache.insert(
            FEED_CACHE_KEY.into(),
            CacheEntry::new("invalid JSON".into()),
        );
        expire(&state).await;
        let snapshot = get_snapshot(&state).await.unwrap();
        assert!(snapshot.plans.is_none());
        assert!(snapshot.airports["KDEN"].plans.is_none());
        assert!(snapshot.estimates["KGXY"].plans.is_none());
        let data = response_json(request(&state, &session, "/ids/data").await).await;
        assert!(data["plans"].is_null());
        let html = body_text(request(&state, &session, "/ids").await).await;
        assert!(html.contains("data-known=\"false\""));
        assert!(html.contains(
            "<span id=\"ids-plans-count\" class=\"badge rounded-pill text-bg-secondary\">?</span>"
        ));
        let html = body_text(request(&state, &session, "/ids/KDEN").await).await;
        assert!(
            html.contains("<p id=\"ids-plans-unknown\" class=\"text-muted small mb-0\">Unknown")
        );
    }

    #[tokio::test]
    async fn airport_page_shows_weather_the_estimated_runway_and_a_charts_button() {
        let state = state().await;
        set_weather(
            &state,
            &["KGXY 121853Z 28015G22KT 10SM FEW050 05/M05 A3001"],
        );
        let session = roster_session(&state).await;
        // a page whether or not the airport is listed
        let response = request(&state, &session, "/ids/kgxy").await;
        assert_eq!(response.status(), StatusCode::OK);
        let html = body_text(response).await;
        assert!(html.contains("data-mode=\"estimate\" data-url=\"/ids/KGXY/data\""));
        assert!(html.contains("GREELEY-WELD COUNTY"), "{html}");
        assert!(html.contains("Untowered · No IDS procedure"));
        assert!(html.contains("<span id=\"ids-est-rwy\">28</span>"));
        // the EST badge marks the estimate; the line under it is gone
        assert!(html.contains(
            "<span class=\"badge text-bg-secondary ms-1\" title=\"Estimated from the wind, not an ATC assignment\">EST</span>"
        ));
        assert!(!html.contains("Estimated from the wind, not an ATC assignment."));
        assert!(
            html.contains("<span id=\"ids-est-wind\" class=\"fw-semibold\">280° at 15 kt</span>")
        );
        assert!(html.contains(
            "<span id=\"ids-est-reason\"> · <span id=\"ids-est-basis\">Most headwind</span></span>"
        ));
        assert!(html.contains("<span id=\"ids-est-along\">Headwind 15 kt</span>"));
        assert!(html.contains("<span id=\"ids-est-crosswind\">Crosswind 1 kt</span>"));
        assert!(html.contains("<span id=\"ids-est-heading\">285° true</span>"));
        assert!(html.contains("Runway heading <span id=\"ids-est-heading\">285° true</span>, <span id=\"ids-est-source\">from OurAirports</span>"));
        assert!(html.contains("280@15G22 · 30.01"));
        assert!(html.contains("KGXY 121853Z 28015G22KT"));
        // one "Load Charts" button runs the chart lookup for it, which isn't run on load,
        // without a heading or a description beside it
        assert!(html.contains("<div data-key=\"KGXY\">\n        <button type=\"button\" class=\"btn btn-primary\" data-action=\"charts\"><i class=\"bi bi-file-earmark-text me-1\" aria-hidden=\"true\"></i>Load Charts</button>\n      </div>"));
        assert_eq!(html.matches("data-action=\"charts\"").count(), 1);
        assert!(!html.contains("<h4>Charts</h4>"));
        assert!(!html.contains("in the chart lookup"));
        assert!(html.contains("name=\"icao\" value=\"KGXY\""));
        assert!(!html.contains("hx-trigger=\"submit, load\""));
        // the procedure pages still load their charts, and have no such button
        let html = body_text(request(&state, &session, "/ids/KAPA").await).await;
        assert!(html.contains("hx-trigger=\"submit, load\""));
        assert!(!html.contains("Load Charts"));

        let data: serde_json::Value = serde_json::from_str(
            &body_text(request(&state, &session, "/ids/KGXY/data").await).await,
        )
        .unwrap();
        let estimate = &data["estimate"];
        assert_eq!(estimate["icao"], "KGXY");
        assert_eq!(estimate["runway"]["runway"], "28");
        assert_eq!(estimate["runway"]["heading_source"], "from OurAirports");
        assert_eq!(estimate["estimate_note"], "Estimated from the wind");
        assert!(data.get("detail").is_none());
        // calm: the longest runway as a whole, without wind components
        set_weather(&state, &["KGXY 121953Z 00000KT 10SM CLR 05/M05 A3001"]);
        expire(&state).await;
        let html = body_text(request(&state, &session, "/ids/KGXY").await).await;
        // "/" is escaped in HTML
        assert!(html.contains("<span id=\"ids-est-rwy\">17&#x2f;35</span>"));
        assert!(html.contains("<span id=\"ids-est-reason\"> · <span id=\"ids-est-basis\">Calm wind: the longest runway</span></span>"));
        assert!(html.contains("<div id=\"ids-est-end\" hidden>"));
        assert!(html.contains("<span id=\"ids-est-along\"></span>"));
        assert!(!html.contains(">none<"));
        // a light wind: Durango's 03/21, only the end the wind favors, and the
        // wind alone without a reason
        set_weather(&state, &["KDRO 122153Z 08003KT 10SM CLR 05/M05 A3001"]);
        expire(&state).await;
        let html = body_text(request(&state, &session, "/ids/KDRO").await).await;
        assert!(
            html.contains("<span id=\"ids-est-rwy\">03</span>"),
            "{html}"
        );
        assert!(html.contains("Wind <span id=\"ids-est-wind\" class=\"fw-semibold\">080° at 3 kt</span><span id=\"ids-est-reason\" hidden> · <span id=\"ids-est-basis\"></span></span></p>"));
        assert!(html.contains("<span id=\"ids-est-along\">Headwind 2 kt</span> · <span id=\"ids-est-crosswind\">Crosswind 2 kt</span>"));
        assert!(html.contains("<span id=\"ids-est-heading\">037° true</span>"));
        assert!(!html.contains("Light wind") && !html.contains("03&#x2f;21"));
        let data: serde_json::Value = serde_json::from_str(
            &body_text(request(&state, &session, "/ids/KDRO/data").await).await,
        )
        .unwrap();
        assert_eq!(
            data["estimate"]["runway"],
            serde_json::json!({
                "runway": "03",
                "wind": "080° at 3 kt",
                "basis": null,
                "along": "Headwind 2 kt",
                "crosswind": "Crosswind 2 kt",
                "heading": "037° true",
                "heading_source": "from OurAirports",
            })
        );
        // the overview row takes the same end
        let snapshot = get_snapshot(&state).await.unwrap();
        let row = snapshot.estimates["KDRO"].row();
        assert_eq!(
            (row.flow.dep_rwys.as_str(), row.flow.arr_rwys.as_str()),
            ("03", "03")
        );
        // the opposite wind: the other end
        set_weather(&state, &["KDRO 122253Z 26003KT 10SM CLR 05/M05 A3001"]);
        expire(&state).await;
        let data: serde_json::Value = serde_json::from_str(
            &body_text(request(&state, &session, "/ids/KDRO/data").await).await,
        )
        .unwrap();
        assert_eq!(data["estimate"]["runway"]["runway"], "21");
        assert_eq!(data["estimate"]["runway"]["heading"], "217° true");
        assert!(data["estimate"]["runway"]["basis"].is_null());
        // calm: the pair, with its reason
        set_weather(&state, &["KDRO 122353Z 00000KT 10SM CLR 05/M05 A3001"]);
        expire(&state).await;
        let html = body_text(request(&state, &session, "/ids/KDRO").await).await;
        assert!(html.contains("<span id=\"ids-est-rwy\">03&#x2f;21</span>"));
        assert!(html.contains("<span id=\"ids-est-reason\"> · <span id=\"ids-est-basis\">Calm wind: the longest runway</span></span>"));
        assert!(html.contains("<div id=\"ids-est-end\" hidden>"));
        // variable: the longest runway as a whole, shown as VRB and not as calm
        set_weather(&state, &["KGXY 122053Z VRB05KT 10SM CLR 05/M05 A3001"]);
        expire(&state).await;
        let html = body_text(request(&state, &session, "/ids/KGXY").await).await;
        assert!(html.contains("<span id=\"ids-est-rwy\">17&#x2f;35</span>"));
        assert!(
            html.contains("<span id=\"ids-est-wind\" class=\"fw-semibold\">VRB at 5 kt</span>")
        );
        assert!(
            html.contains("<span id=\"ids-est-basis\">Variable wind: the longest runway</span>")
        );
        assert!(html.contains("<div id=\"ids-est-end\" hidden>"));
        assert!(!html.contains("Calm wind") && !html.contains("Variable at"));
        // the weather line too, never as a direction of 000
        assert!(html.contains("VRB@5 · 30.01"));
        assert!(!html.contains("000@5"));
        let data: serde_json::Value = serde_json::from_str(
            &body_text(request(&state, &session, "/ids/KGXY/data").await).await,
        )
        .unwrap();
        assert_eq!(data["estimate"]["wind"], "VRB@5");
        assert_eq!(data["estimate"]["runway"]["wind"], "VRB at 5 kt");
        assert_eq!(data["estimate"]["runway"]["runway"], "17/35");
        // unknown airports have no page
        for path in ["/ids/KZZZ", "/ids/KZZZ/data"] {
            assert_eq!(
                request(&state, &session, path).await.status(),
                StatusCode::NOT_FOUND
            );
        }
    }

    #[tokio::test]
    async fn airport_without_runway_data_shows_weather_and_charts() {
        // every example airport has runway data; Limon (KLIC) without its row stands in
        let state = state_where(|state| {
            assert!(state.runways.remove("LIC").is_some());
        })
        .await;
        set_weather(&state, &["KLIC 121853Z AUTO 27012KT 10SM CLR 05/M05 A3001"]);
        let read = feed_read(
            &state,
            json!({ "pilots": [{ "flight_plan": { "departure": "KDEN", "arrival": "KLIC" } }] }),
            Utc::now(),
        );
        set_feed(&state, &read);
        let snapshot = get_snapshot(&state).await.unwrap();
        let limon = row(&snapshot, "KLIC");
        assert_eq!(limon.flow.dep_rwys, "");
        assert_eq!(limon.estimate_note.as_deref(), Some("No runway data"));
        let session = roster_session(&state).await;
        let html = body_text(request(&state, &session, "/ids").await).await;
        assert!(
            html.contains("<tr data-key=\"KLIC\" data-traffic=\"true\" data-towered=\"false\">")
        );
        let response = request(&state, &session, "/ids/KLIC").await;
        assert_eq!(response.status(), StatusCode::OK);
        let html = body_text(response).await;
        assert!(html.contains("LIMON MUNI"));
        assert!(html.contains("<p id=\"ids-est-none\" class=\"text-muted\">No runway data</p>"));
        assert!(html.contains("<div id=\"ids-est\" hidden>"));
        // its weather and its charts button
        assert!(html.contains("270@12 · 30.01"));
        assert!(html.contains("KLIC 121853Z AUTO"));
        assert!(!html.contains("No METAR"));
        assert!(html.contains("<div data-key=\"KLIC\">"));
        assert!(html.contains("data-action=\"charts\""));
        // with runways but no METAR, the page says that instead
        set_weather(&state, &["KGXY 121853Z AUTO 10SM CLR 05/M05 A3001"]);
        expire(&state).await;
        let snapshot = get_snapshot(&state).await.unwrap();
        assert_eq!(
            snapshot.estimates["KGXY"].estimate_note,
            "No wind in the METAR"
        );
        assert_eq!(
            snapshot.estimates["KBDU"].estimate_note,
            "No METAR to estimate from"
        );
    }

    #[tokio::test]
    async fn overview_has_the_list_filters() {
        let state = state().await;
        let session = roster_session(&state).await;
        let html = body_text(request(&state, &session, "/ids").await).await;
        assert!(html.contains("id=\"ids-filter-traffic\""));
        assert!(html.contains("Show only airports with flight plans"));
        let mut last = 0;
        for option in [
            "all\">All airports",
            "towered\">Towered only",
            "D01\">D01",
            "D01 Combined\">D01 Combined",
            "COS\">COS",
            "RAP\">RAP",
            "CYS\">CYS",
            "GJT\">GJT",
            "PUB\">PUB",
            "ASE\">ASE",
        ] {
            let at = html
                .find(&format!("<option value=\"{option}</option>"))
                .unwrap_or_else(|| panic!("{option}"));
            // in this order, GJT between CYS and PUB (vzdv-work#89)
            assert!(at > last, "{option} out of order");
            last = at;
        }
        assert!(html.contains(
            "id=\"ids-filter-empty\" class=\"text-muted\" hidden>No airports match this filter"
        ));
        // the legend under the table was removed at the owner's request
        assert!(!html.contains("runways are from an online ATIS"));
        // the presets, by the identifiers the rows have
        let (_, json) = filter_presets();
        let presets: BTreeMap<String, Vec<String>> = serde_json::from_str(&json).unwrap();
        assert_eq!(presets["COS"], ["KCOS", "KAFF", "KFCS", "KFLY"]);
        assert_eq!(presets["PUB"], ["KPUB", "1V6"]);
        assert_eq!(presets["GJT"], ["KGJT"]);
        assert_eq!(presets.len(), 8);
        assert!(html.contains(
            "&quot;COS&quot;:[&quot;KCOS&quot;,&quot;KAFF&quot;,&quot;KFCS&quot;,&quot;KFLY&quot;]"
        ));
    }

    #[tokio::test]
    async fn one_weather_request_has_every_config_airport_and_the_weather_page_is_unchanged() {
        let state = state().await;
        let url = crate::shared::all_weather_url(&state);
        let requested: HashSet<&str> = url
            .strip_prefix("https://metar.vatsim.net/")
            .unwrap()
            .split(',')
            .collect();
        for airport in &state.config.airports.all {
            assert!(
                requested.contains(format!("K{}", airport.code).as_str()),
                "{}",
                airport.code
            );
        }
        for code in &state.config.weather.all {
            assert!(requested.contains(format!("K{code}").as_str()), "{code}");
        }
        // the weather page keeps its list: [weather] all, and GUR from ids.json
        let shown = crate::shared::weather_page_airports(&state);
        assert!(shown.contains("DEN") && shown.contains("GUR") && shown.contains("LIC"));
        assert_eq!(shown.len(), state.config.weather.all.len() + 1);
        let not_shown = state
            .config
            .airports
            .all
            .iter()
            .filter(|airport| !shown.contains(&airport.code))
            .count();
        // 87 config airports aren't in [weather] all; GUR is shown for ids.json
        assert_eq!(not_shown, 86);
    }

    #[test]
    fn runway_estimates_read_naturally() {
        use vzdv::runways::EndWind;
        let end = |headwind_kt: f64, heading_true: f64, heading_source| EndWind {
            heading_true,
            heading_source,
            headwind_kt,
            crosswind_kt: 1.41,
        };
        let choice = |runway: &str, reason, wind, end| {
            RunwayEstimate::new(&RunwayInUse {
                runway: runway.to_string(),
                reason,
                wind,
                end,
            })
        };
        let from = |direction_true, speed_kt| Wind::From {
            direction_true,
            speed_kt,
        };
        let head = choice(
            "28",
            ChoiceReason::Headwind,
            from(280, 15),
            Some(end(14.93, 285.4, HeadingSource::File)),
        );
        assert_eq!(head.wind, "280° at 15 kt");
        assert_eq!(head.basis.as_deref(), Some("Most headwind"));
        assert_eq!(head.along.as_deref(), Some("Headwind 15 kt"));
        assert_eq!(head.crosswind.as_deref(), Some("Crosswind 1 kt"));
        assert_eq!(head.heading.as_deref(), Some("285° true"));
        assert_eq!(head.heading_source.as_deref(), Some("from OurAirports"));
        // every end into a tailwind: the least of it
        let tail = choice(
            "N",
            ChoiceReason::Headwind,
            from(90, 6),
            Some(end(-2.4, 360.0, HeadingSource::RunwayNumber)),
        );
        assert_eq!(tail.along.as_deref(), Some("Tailwind 2 kt"));
        assert_eq!(tail.heading.as_deref(), Some("360° magnetic"));
        assert_eq!(
            tail.heading_source.as_deref(),
            Some("from the runway number; magnetic, not converted to true")
        );
        let slight = choice(
            "09",
            ChoiceReason::Headwind,
            from(5, 6),
            Some(end(-0.3, 5.2, HeadingSource::Thresholds)),
        );
        assert_eq!(slight.along.as_deref(), Some("Headwind 0 kt"));
        assert_eq!(slight.heading.as_deref(), Some("005° true"));
        assert_eq!(
            slight.heading_source.as_deref(),
            Some("from the runway threshold positions")
        );
        // a light wind names its end without a reason
        let light = choice(
            "03",
            ChoiceReason::Light,
            from(80, 3),
            Some(end(2.19, 37.0, HeadingSource::File)),
        );
        assert_eq!(light.runway, "03");
        assert_eq!(light.wind, "080° at 3 kt");
        assert_eq!(light.basis, None);
        assert_eq!(light.along.as_deref(), Some("Headwind 2 kt"));
        assert_eq!(light.heading.as_deref(), Some("037° true"));
        // a whole runway: no end, so no components
        let across = choice("03/21", ChoiceReason::Light, from(127, 3), None);
        assert_eq!(across.basis, None);
        assert_eq!(
            (across.along, across.crosswind, across.heading),
            (None, None, None)
        );
        let crosswind = choice("03/21", ChoiceReason::Crosswind, from(127, 10), None);
        assert_eq!(crosswind.runway, "03/21");
        assert_eq!(crosswind.basis, None);
        assert_eq!(crosswind.along, None);
        let variable = choice(
            "08/26",
            ChoiceReason::Variable,
            Wind::Variable { speed_kt: 5 },
            None,
        );
        assert_eq!(variable.wind, "VRB at 5 kt");
        assert_eq!(
            variable.basis.as_deref(),
            Some("Variable wind: the longest runway")
        );
        let calm = choice("08/26", ChoiceReason::Calm, Wind::Calm, None);
        assert_eq!(
            (calm.wind.as_str(), calm.basis.as_deref()),
            ("Calm", Some("Calm wind: the longest runway"))
        );
    }

    #[test]
    fn ages_read_naturally() {
        let now = Utc::now();
        assert_eq!(age(now, now), "just now");
        assert_eq!(age(now - TimeDelta::minutes(12), now), "12 min ago");
        assert_eq!(age(now - TimeDelta::minutes(65), now), "1h 05m ago");
        // clock skew never shows a negative age
        assert_eq!(age(now + TimeDelta::minutes(2), now), "just now");
    }

    /// The opening tag of the element with this id, from the id on.
    fn tag<'a>(html: &'a str, id: &str) -> &'a str {
        let start = html.find(&format!("id=\"{id}\"")).unwrap();
        &html[start..start + html[start..].find('>').unwrap()]
    }

    /// The text of the first element marked with this `data-field`.
    fn cell<'a>(html: &'a str, field: &str) -> &'a str {
        let start = html.find(&format!("data-field=\"{field}\"")).unwrap();
        let text = &html[start..];
        let text = &text[text.find('>').unwrap() + 1..];
        &text[..text.find('<').unwrap()]
    }

    /// KDEN's detail page lists every corridor of its departure flow; combined airports have no corridor table.
    #[tokio::test]
    async fn kden_detail_page_shows_a_row_for_every_corridor_of_each_departure_flow() {
        /// The corridor table is shown, with exactly these rows.
        fn assert_shows_rows(html: &str, rows: &[DepRow]) {
            assert!(!tag(html, "ids-dep-table").contains("hidden"));
            assert!(tag(html, "ids-dep-empty").contains("hidden"));
            let tbody = &html[html.find("<tbody id=\"ids-dep-rows\">").unwrap()..];
            let tbody = &tbody[..tbody.find("</tbody>").unwrap()];
            assert_eq!(tbody.matches("<tr data-key=").count(), rows.len());
            for row in rows {
                let key = format!("<tr data-key=\"{}\">", row.corridor);
                assert_eq!(html.matches(&key).count(), 1, "{}", row.corridor);
                let tr = &tbody[tbody.find(&key).unwrap()..];
                let tr = &tr[..tr.find("</tr>").unwrap()];
                assert_eq!(cell(tr, "direction"), row.direction, "{}", row.corridor);
                assert_eq!(cell(tr, "rwy"), row.rwy, "{}", row.corridor);
                assert_eq!(cell(tr, "gates"), row.gates.join(" "), "{}", row.corridor);
            }
        }

        let state = state().await;
        let AirportProcedure::Split(kden) = &state.ids_config.0["KDEN"] else {
            panic!("KDEN should have departure corridors");
        };
        let snapshot = get_snapshot(&state).await.unwrap();
        let render = |detail: AirportDetail| {
            state
                .templates
                .get_template("ids/airport.jinja")
                .unwrap()
                .render(context! { detail, updated_at => "" })
                .unwrap()
        };
        let flow_rows = |name: &str| {
            let side = FlowSide {
                name: name.to_string(),
                variant: None,
                rwys: kden.dep_flows[name].rwys.clone(),
                source: FlowSource::Atis,
            };
            build_dep_rows(&side, &kden.dep_corridors)
        };

        // every configured departure flow, as if an ATIS selected it
        for (name, flow) in kden.dep_flows.iter().sorted_by_key(|(name, _)| *name) {
            let rows = flow_rows(name);
            assert_eq!(rows.len(), flow.rwys.values().flatten().count(), "{name}");
            for corridor in flow.rwys.values().flatten() {
                assert!(
                    kden.dep_corridors.contains_key(corridor),
                    "{name}: {corridor}"
                );
            }
            for row in &rows {
                let corridor = &kden.dep_corridors[&row.corridor];
                assert_eq!(
                    row.direction, corridor.direction,
                    "{name}: {}",
                    row.corridor
                );
                assert_eq!(row.gates, corridor.gates, "{name}: {}", row.corridor);
                assert!(
                    flow.rwys[&row.rwy].contains(&row.corridor),
                    "{name}: {}",
                    row.corridor
                );
            }
            let mut detail = snapshot.airports["KDEN"].clone();
            detail.dep_rows = rows.clone();
            assert_shows_rows(&render(detail), &rows);
        }

        // the served page shows the rows of the flow the stubbed 180° wind at 5 kt selects
        register_user(&state, true, "ZDV").await;
        let session = session();
        session
            .insert(SESSION_USER_INFO_KEY, user(true, true))
            .await
            .unwrap();
        let data = response_json(request(&state, &session, "/ids/KDEN/data").await).await;
        let rows = flow_rows(data["detail"]["dep_name"].as_str().unwrap());
        assert!(!rows.is_empty());
        assert_eq!(
            data["detail"]["dep_rows"],
            serde_json::to_value(&rows).unwrap()
        );
        let response = request(&state, &session, "/ids/KDEN").await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_shows_rows(&body_text(response).await, &rows);

        // every other airport's page still has no corridor table
        let others: Vec<_> = state
            .ids_config
            .0
            .keys()
            .filter(|icao| *icao != "KDEN")
            .sorted()
            .collect();
        assert!(!others.is_empty());
        for icao in others {
            let response = request(&state, &session, &format!("/ids/{icao}")).await;
            assert_eq!(response.status(), StatusCode::OK, "{icao}");
            let html = body_text(response).await;
            assert!(!html.contains("ids-dep-table"), "{icao}");
            assert!(!html.contains("ids-dep-template"), "{icao}");
        }
    }

    /// POST a KDEN departure and arrival vATIS update with these presets; an
    /// empty preset disconnects that ATIS.
    async fn post_kden(state: &Arc<AppState>, dep: &str, arr: &str) {
        for (atis_type, preset) in [("departure", dep), ("arrival", arr)] {
            let mut update = json!({"facility": "KDEN", "atisType": atis_type, "preset": preset});
            if preset.is_empty() {
                update["atisLetter"] = json!("");
            }
            let status = post_vatis(state, update, false).await;
            assert_eq!(status, StatusCode::OK, "{atis_type} {preset}");
        }
    }

    /// The markup of the element with this id: from its opening tag to the first `end` after it.
    fn element<'a>(html: &'a str, id: &str, end: &str) -> &'a str {
        let at = html.find(&format!("id=\"{id}\"")).unwrap();
        let start = html[..at].rfind('<').unwrap();
        &html[start..at + html[at..].find(end).unwrap() + end.len()]
    }

    /// The rows in the element with this id.
    fn row_count(html: &str, id: &str, end: &str) -> usize {
        element(html, id, end).matches("<tr data-key=").count()
    }

    /// The overview's KDEN tables are `/ids/KDEN`'s: its rows, in its order, made by the same
    /// macros, whatever selects the flow (vzdv-work#46).
    #[tokio::test]
    async fn overview_shows_the_kden_pages_tables_for_each_flow() {
        let state = state().await;
        register_user(&state, true, "ZDV").await;
        let session = session();
        session
            .insert(SESSION_USER_INFO_KEY, user(true, true))
            .await
            .unwrap();
        // the flow the stubbed 180° wind at 5 kt gives, then flows vATIS selects; SOUTH
        // EAST converges, so its gates are those of a half
        let flows = [
            None,
            Some(("SOUTH CALM", "SOUTH CALM")),
            Some(("NORTH ALL", "NORTH IMC")),
            Some(("HONEY BADGER (DEP)", "SOUTH EAST")),
            Some(("EAST ALL", "EAST ALL")),
        ];
        for flow in flows {
            if let Some((dep, arr)) = flow {
                post_kden(&state, dep, arr).await;
            }
            let overview = response_json(request(&state, &session, "/ids/data").await).await;
            let detail =
                response_json(request(&state, &session, "/ids/KDEN/data").await).await["detail"]
                    .clone();
            let name = format!("{} / {}", detail["dep_name"], detail["arr_name"]);
            if let Some((dep, arr)) = flow {
                assert_eq!(detail["dep_name"], dep);
                assert_eq!(detail["arr_name"], arr);
                assert_eq!(detail["dep_source"], "atis");
                assert_eq!(detail["arr_source"], "atis");
            }
            // the detail's own rows, as they are
            let gates = &overview["kden_gates"];
            for key in [
                "icao",
                "dep_name",
                "arr_name",
                "arr_variant",
                "dep_rows",
                "arr_rows",
            ] {
                assert_eq!(gates[key], detail[key], "{name}: {key}");
            }
            for rows in ["dep_rows", "arr_rows"] {
                assert!(
                    !gates[rows].as_array().unwrap().is_empty(),
                    "{name}: {rows}"
                );
            }
            if flow.is_some_and(|(_, arr)| arr == "SOUTH EAST") {
                assert_eq!(gates["arr_variant"], "SOUTH EAST VISUAL (MORE SOUTH)");
            }

            // and both pages render them alike
            let html = body_text(request(&state, &session, "/ids").await).await;
            let page = body_text(request(&state, &session, "/ids/KDEN").await).await;
            assert!(!tag(&html, "ids-kden-body").contains("hidden"), "{name}");
            assert!(tag(&html, "ids-kden-none").contains("hidden"), "{name}");
            assert!(tag(&html, "ids-arr-empty").contains("hidden"), "{name}");
            assert!(html.contains(&format!(
                "<span id=\"ids-kden-dep-name\">{}</span>",
                gates["dep_name"].as_str().unwrap()
            )));
            assert!(html.contains(&format!(
                "<span id=\"ids-kden-arr-name\">{}</span>",
                gates["arr_name"].as_str().unwrap()
            )));
            for (id, end) in [
                ("ids-dep-table", "</table>"),
                ("ids-dep-empty", "</p>"),
                ("ids-dep-template", "</template>"),
                ("ids-arr-variant", "</p>"),
                ("ids-arr-table", "</table>"),
                ("ids-arr-template", "</template>"),
            ] {
                assert_eq!(
                    element(&html, id, end),
                    element(&page, id, end),
                    "{name}: {id}"
                );
            }
            for (id, rows) in [("ids-dep-table", "dep_rows"), ("ids-arr-table", "arr_rows")] {
                let count = gates[rows].as_array().unwrap().len();
                assert_eq!(row_count(&html, id, "</table>"), count, "{name}: {id}");
            }
            for heading in ["<h4>Departure Corridors</h4>", "<h4>Arrival Gates</h4>"] {
                assert_eq!(html.matches(heading).count(), 1, "{name}: {heading}");
                assert_eq!(page.matches(heading).count(), 1, "{name}: {heading}");
            }
            let variant = tag(&html, "ids-arr-variant");
            match gates["arr_variant"].as_str() {
                Some(half) => {
                    assert!(!variant.contains("hidden"), "{name}");
                    assert!(
                        html.contains(&format!(">Half for this weather: {half}</p>")),
                        "{name}"
                    );
                }
                None => assert!(variant.contains("hidden"), "{name}"),
            }
        }
    }

    /// The tables are KDEN's alone: the list's rows, KDEN's included, are as they were.
    #[tokio::test]
    async fn kden_gates_change_no_row_of_the_list() {
        let state = state().await;
        register_user(&state, true, "ZDV").await;
        let session = session();
        session
            .insert(SESSION_USER_INFO_KEY, user(true, true))
            .await
            .unwrap();
        post_kden(&state, "SOUTH CALM", "SOUTH CALM").await;
        let data = response_json(request(&state, &session, "/ids/data").await).await;
        let keys: Vec<_> = data
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            [
                "checks",
                "kden_gates",
                "ntml",
                "plans",
                "rows",
                "updated_at",
                "warning",
                "weather_warnings"
            ]
        );
        assert_eq!(data["kden_gates"]["icao"], GATE_PANEL_AIRPORT);
        // every row has a row's fields, nothing of the tables'
        let rows = data["rows"].as_array().unwrap();
        let fields = |row: &serde_json::Value| -> Vec<String> {
            row.as_object().unwrap().keys().cloned().collect()
        };
        let kden = rows.iter().find(|row| row["icao"] == "KDEN").unwrap();
        for row in rows {
            assert_eq!(fields(row), fields(kden), "{}", row["icao"]);
        }
        for key in ["dep_rows", "arr_rows", "kden_gates"] {
            assert!(kden.get(key).is_none(), "{key}");
        }
        assert_eq!(
            data["rows"],
            serde_json::to_value(&get_snapshot(&state).await.unwrap().rows).unwrap()
        );
        // nor in the list
        let html = body_text(request(&state, &session, "/ids").await).await;
        let table = element(&html, "ids-airports-table", "</table>");
        for id in ["ids-kden", "ids-dep-", "ids-arr-"] {
            assert!(!table.contains(id), "{id}");
        }
        // in the page's head, above the list (vzdv-work#69)
        let at = |id: &str| html.find(&format!("id=\"{id}\"")).unwrap();
        assert!(at("ids-kden") < at("ids-airports-table"));
    }

    /// Without a flow, or without gates for it, the overview says so in a line.
    #[tokio::test]
    async fn gate_panel_says_when_kden_has_no_flow_or_no_gates() {
        let state = state().await;
        register_user(&state, true, "ZDV").await;
        let session = session();
        session
            .insert(SESSION_USER_INFO_KEY, user(true, true))
            .await
            .unwrap();
        // no METAR and no ATIS: no flow
        set_weather(&state, &["KAPA 030253Z 18005KT 10SM CLR A2992"]);
        let gates =
            response_json(request(&state, &session, "/ids/data").await).await["kden_gates"].clone();
        assert_eq!(
            gates,
            json!({"icao": "KDEN", "dep_name": null, "arr_name": null, "arr_variant": null,
                "dep_rows": [], "arr_rows": []})
        );
        let html = body_text(request(&state, &session, "/ids").await).await;
        assert!(!tag(&html, "ids-kden-none").contains("hidden"));
        assert!(html.contains(">No KDEN flow.</p>"));
        assert!(tag(&html, "ids-kden-body").contains("hidden"));
        assert!(html.contains("<span id=\"ids-kden-dep-name\">—</span>"));
        assert_eq!(row_count(&html, "ids-dep-rows", "</tbody>"), 0);
        assert_eq!(row_count(&html, "ids-arr-rows", "</tbody>"), 0);

        // a departure ATIS only: its corridors, and a line for the arrival gates
        post_kden(&state, "SOUTH CALM", "").await;
        let gates =
            response_json(request(&state, &session, "/ids/data").await).await["kden_gates"].clone();
        assert_eq!(gates["dep_name"], "SOUTH CALM");
        assert!(gates["arr_name"].is_null());
        assert_eq!(gates["dep_rows"].as_array().unwrap().len(), 17);
        assert_eq!(gates["arr_rows"], json!([]));
        let html = body_text(request(&state, &session, "/ids").await).await;
        assert!(tag(&html, "ids-kden-none").contains("hidden"));
        assert!(!tag(&html, "ids-kden-body").contains("hidden"));
        assert!(!tag(&html, "ids-dep-table").contains("hidden"));
        assert!(tag(&html, "ids-dep-empty").contains("hidden"));
        assert!(tag(&html, "ids-arr-table").contains("hidden"));
        assert!(!tag(&html, "ids-arr-empty").contains("hidden"));
        assert!(html.contains(">No arrival gates for this flow.</p>"));
        assert!(html.contains("<h4>Arrival Gates</h4>"));
        assert!(!html.contains("id=\"ids-arr-section\""));
        // where /ids/KDEN still hides the section, heading and all
        let kden = body_text(request(&state, &session, "/ids/KDEN").await).await;
        assert!(tag(&kden, "ids-arr-section").contains("hidden"));
        assert!(!kden.contains("id=\"ids-arr-empty\""));

        // an arrival ATIS only: no departure runway data, as /ids/KDEN says
        post_kden(&state, "", "SOUTH CALM").await;
        let gates =
            response_json(request(&state, &session, "/ids/data").await).await["kden_gates"].clone();
        assert!(gates["dep_name"].is_null());
        assert_eq!(gates["arr_name"], "SOUTH CALM");
        assert_eq!(gates["dep_rows"], json!([]));
        let html = body_text(request(&state, &session, "/ids").await).await;
        assert!(!tag(&html, "ids-kden-body").contains("hidden"));
        assert!(tag(&html, "ids-dep-table").contains("hidden"));
        assert!(!tag(&html, "ids-dep-empty").contains("hidden"));
        assert!(html.contains(">No departure runway data.</p>"));
        assert!(!tag(&html, "ids-arr-table").contains("hidden"));
        assert!(tag(&html, "ids-arr-empty").contains("hidden"));
        let kden = body_text(request(&state, &session, "/ids/KDEN").await).await;
        assert!(!tag(&kden, "ids-dep-empty").contains("hidden"));
        assert!(kden.contains(">No departure runway data.</p>"));
    }

    /// Without a KDEN procedure there are no tables on the overview.
    #[tokio::test]
    async fn no_gate_panel_without_a_kden_procedure() {
        let state = state_where(|state| {
            state.ids_config.0.remove(GATE_PANEL_AIRPORT);
        })
        .await;
        register_user(&state, true, "ZDV").await;
        let session = session();
        session
            .insert(SESSION_USER_INFO_KEY, user(true, true))
            .await
            .unwrap();
        let data = response_json(request(&state, &session, "/ids/data").await).await;
        assert!(data["kden_gates"].is_null());
        assert!(!data["rows"].as_array().unwrap().is_empty());
        let html = body_text(request(&state, &session, "/ids").await).await;
        for id in ["ids-kden", "ids-dep-", "ids-arr-"] {
            assert!(!html.contains(&format!("id=\"{id}")), "{id}");
        }
        assert!(!html.contains("Departure Corridors"));
        assert!(html.contains("id=\"ids-airports-table\""));
    }

    // ---- weather warnings (vzdv-work#107) -------------------------------------------------------

    /// The top-level fields of `/ids/data` before the weather warnings, and the
    /// new one.
    const DATA_FIELDS: [&str; 8] = [
        "checks",
        "kden_gates",
        "ntml",
        "plans",
        "rows",
        "updated_at",
        "warning",
        "weather_warnings",
    ];

    fn fields_of(data: &serde_json::Value) -> Vec<&str> {
        data.as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .sorted()
            .collect()
    }

    /// A state reading its weather warnings from `stub`, with the config's
    /// margin (its default, 20 nm).
    async fn state_reading(stub: &ids_warnings::tests::Stub) -> Arc<AppState> {
        let source = stub.base.clone();
        state_where(move |state| {
            state.weather_warnings = ids_warnings::WeatherWarnings::new(
                source,
                ids_warnings::WarningLimits::default(),
                state.config.ids.weather_warnings_within_nm,
            );
        })
        .await
    }

    /// Start the reader's task, with its default 5-minute interval, and wait
    /// until `stub` has seen `requests` requests to each endpoint and a second
    /// more, then stop it.
    async fn run_reader_until(
        state: &Arc<AppState>,
        stub: &ids_warnings::tests::Stub,
        requests: usize,
    ) {
        let task = tokio::spawn(ids_warnings::refresh_weather_warnings(state.clone()));
        let deadline = Instant::now() + Duration::from_secs(10);
        while stub.count("airsigmet") < requests || stub.count("cwa") < requests {
            assert!(Instant::now() < deadline, "the task did not read");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // time for a retry, if there were one
        tokio::time::sleep(Duration::from_secs(1)).await;
        task.abort();
    }

    /// The warnings logged about the reads of `stub` that name a 429.
    fn warned_429(stub: &ids_warnings::tests::Stub) -> Vec<String> {
        logged(&stub.base)
            .into_iter()
            .filter(|line| line.starts_with("[WARN ") && line.contains("429"))
            .collect()
    }

    #[tokio::test]
    async fn a_429_is_not_retried_before_the_next_read() {
        use ids_warnings::tests::{Reply, Stub};
        capture_logs();
        let stub = Stub::start().await;
        stub.reply("airsigmet", Reply::Status(429));
        stub.reply("cwa", Reply::Status(429));
        let state = state_reading(&stub).await;
        let session = roster_session(&state).await;
        run_reader_until(&state, &stub, 1).await;
        for _ in 0..5 {
            let data = response_json(request(&state, &session, "/ids/data").await).await;
            assert_eq!(
                data["weather_warnings"],
                json!({"state": "unavailable", "read_at": null, "message": "Weather warnings unavailable", "warnings": []})
            );
        }
        // one request per endpoint: no retry, and none from the reads
        assert_eq!((stub.count("airsigmet"), stub.count("cwa")), (1, 1));
        let lines = warned_429(&stub);
        assert_eq!(lines.len(), 2, "{lines:?}");
        for endpoint in ["airsigmet", "cwa"] {
            let about = lines
                .iter()
                .filter(|line| {
                    line.contains(&format!("Could not read the AWC {endpoint} endpoint"))
                })
                .count();
            assert_eq!(about, 1, "{endpoint}: {lines:?}");
        }
        assert!(
            lines
                .iter()
                .all(|line| line.contains("429 Too Many Requests")),
            "{lines:?}"
        );
    }

    #[tokio::test]
    async fn a_429_after_a_good_read_keeps_it_stale() {
        use ids_warnings::tests::{AIRSIGMET_1221, CWA_1220, Reply, Stub, in_effect};
        capture_logs();
        let now = Utc::now();
        let stub = Stub::start().await;
        stub.reply("airsigmet", Reply::Json(in_effect(AIRSIGMET_1221, now)));
        stub.reply("cwa", Reply::Json(in_effect(CWA_1220, now)));
        let state = state_reading(&stub).await;
        let session = roster_session(&state).await;
        state.weather_warnings.refresh().await;
        stub.reply("airsigmet", Reply::Status(429));
        stub.reply("cwa", Reply::Status(429));
        run_reader_until(&state, &stub, 2).await;
        for _ in 0..5 {
            let data = response_json(request(&state, &session, "/ids/data").await).await;
            let field = &data["weather_warnings"];
            assert_eq!(field["state"], "stale");
            let ids: Vec<&str> = field["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .map(|w| w["id"].as_str().unwrap())
                .collect();
            assert_eq!(ids, ["WHISKEY 22", "ZLC CWA 103"]);
        }
        // the good read and one 429 per endpoint: no retry
        assert_eq!((stub.count("airsigmet"), stub.count("cwa")), (2, 2));
        assert_eq!(warned_429(&stub).len(), 2, "{:?}", warned_429(&stub));
    }

    #[tokio::test]
    async fn weather_warnings_are_read_in_the_background_never_by_a_page() {
        use ids_warnings::tests::{AIRSIGMET_1221, CWA_1220, Reply, Stub, in_effect};
        let now = Utc::now();
        let stub = Stub::start().await;
        stub.reply("airsigmet", Reply::Json(in_effect(AIRSIGMET_1221, now)));
        stub.reply("cwa", Reply::Json(in_effect(CWA_1220, now)));
        let state = state_reading(&stub).await;
        let session = roster_session(&state).await;

        // before the task's first read: nothing, and no request
        let before = response_json(request(&state, &session, "/ids/data").await).await;
        assert_eq!(
            before["weather_warnings"],
            json!({"state": "unavailable", "read_at": null, "message": "Weather warnings unavailable", "warnings": []})
        );
        assert!(stub.seen().is_empty());

        let task = tokio::spawn(ids_warnings::refresh_weather_warnings(state.clone()));
        let deadline = Instant::now() + Duration::from_secs(10);
        while stub.count("airsigmet") + stub.count("cwa") < 2
            || state.weather_warnings.list(Utc::now()).state != ids_warnings::ListState::Ok
        {
            assert!(Instant::now() < deadline, "the task did not read");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let mut last = serde_json::Value::Null;
        for _ in 0..20 {
            let response = request(&state, &session, "/ids/data").await;
            assert_eq!(response.status(), StatusCode::OK);
            last = response_json(response).await;
            assert_eq!(last["weather_warnings"]["state"], "ok");
        }
        task.abort();
        // one request per endpoint, the task's first: none from the 20 reads
        let mut seen = stub.seen();
        seen.sort_by(|a, b| a.endpoint.cmp(&b.endpoint));
        assert_eq!(seen.len(), 2, "{seen:?}");
        for (seen, endpoint) in seen.iter().zip(["airsigmet", "cwa"]) {
            assert_eq!(seen.endpoint, endpoint);
            assert_eq!(seen.query.as_deref(), Some("format=json"));
            assert_eq!(
                seen.user_agent.as_deref(),
                Some("github.com/zdv-artcc/vzdv")
            );
        }
        assert_eq!(ids_warnings::READ_INTERVAL, Duration::from_secs(300));
        assert_eq!(ids_warnings::REQUEST_TIMEOUT, Duration::from_secs(10));

        // the one new field: the list, each warning without its area
        assert_eq!(fields_of(&last), DATA_FIELDS);
        let field = &last["weather_warnings"];
        assert_eq!(
            fields_of(field),
            ["message", "read_at", "state", "warnings"]
        );
        let read_at: DateTime<Utc> = serde_json::from_value(field["read_at"].clone()).unwrap();
        assert!(read_at >= now);
        let warnings = field["warnings"].as_array().unwrap();
        let ids: Vec<&str> = warnings.iter().map(|w| w["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["WHISKEY 22", "ZLC CWA 103"]);
        for warning in warnings {
            assert_eq!(
                fields_of(warning),
                [
                    "altitude",
                    "center",
                    "ends",
                    "hazard",
                    "high_ft",
                    "id",
                    "issued",
                    "key",
                    "kind",
                    "low_ft",
                    "qualifier",
                    "raw_text",
                    "starts",
                    "title",
                    "until",
                    "zdv"
                ]
            );
        }
        let whiskey = &warnings[0];
        assert_eq!(whiskey["kind"], "sigmet");
        assert_eq!(whiskey["hazard"], "TURB");
        assert_eq!(whiskey["issued"], "2026-12-21T02:40:00Z");
        assert_eq!(
            (&whiskey["low_ft"], &whiskey["high_ft"]),
            (&json!(null), &json!(14000))
        );
        assert_eq!(
            (&whiskey["center"], &whiskey["qualifier"]),
            (&json!(null), &json!(null))
        );
        assert_eq!(whiskey["zdv"], "touches");
        assert!(
            whiskey["raw_text"]
                .as_str()
                .unwrap()
                .starts_with("WSUS05 KKCI 210240\n")
        );
        let cwa = &warnings[1];
        assert_eq!(cwa["kind"], "cwa");
        assert_eq!(
            (&cwa["center"], &cwa["qualifier"]),
            (&json!("ZLC"), &json!("MOD/SEV MTN WAVE"))
        );
        assert_eq!(
            (&cwa["low_ft"], &cwa["high_ft"]),
            (&json!(35000), &json!(45000))
        );
    }

    #[tokio::test]
    async fn without_an_answer_from_the_source_the_warnings_are_unavailable_and_nothing_else_changes()
     {
        use ids_warnings::tests::{AIRSIGMET_1221, CWA_1220, Reply, Stub, in_effect};
        let stub = Stub::start().await;
        stub.reply("airsigmet", Reply::Status(500));
        stub.reply("cwa", Reply::Status(502));
        let state = state_reading(&stub).await;
        let session = roster_session(&state).await;
        let task = tokio::spawn(ids_warnings::refresh_weather_warnings(state.clone()));
        let deadline = Instant::now() + Duration::from_secs(10);
        while stub.count("airsigmet") + stub.count("cwa") < 2 {
            assert!(Instant::now() < deadline, "the task did not read");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        task.abort();
        let response = request(&state, &session, "/ids/data").await;
        assert_eq!(response.status(), StatusCode::OK);
        let unavailable = response_json(response).await;
        assert_eq!(fields_of(&unavailable), DATA_FIELDS);
        assert_eq!(
            unavailable["weather_warnings"],
            json!({"state": "unavailable", "read_at": null, "message": "Weather warnings unavailable", "warnings": []})
        );
        assert_eq!(unavailable["rows"].as_array().unwrap().len(), 15);

        // with warnings, every other field of the same snapshot is the same
        let now = Utc::now();
        stub.reply("airsigmet", Reply::Json(in_effect(AIRSIGMET_1221, now)));
        stub.reply("cwa", Reply::Json(in_effect(CWA_1220, now)));
        state.weather_warnings.refresh().await;
        let ok = response_json(request(&state, &session, "/ids/data").await).await;
        assert_eq!(ok["weather_warnings"]["state"], "ok");
        assert_eq!(
            ok["weather_warnings"]["warnings"].as_array().unwrap().len(),
            2
        );
        for field in DATA_FIELDS.iter().filter(|f| **f != "weather_warnings") {
            assert_eq!(ok[field], unavailable[field], "{field}");
        }
        // the airport data has no such field
        let airport = response_json(request(&state, &session, "/ids/kden/data").await).await;
        assert!(airport.get("weather_warnings").is_none());
    }

    /// Text as minijinja escapes it in the page.
    fn escaped(text: &str) -> String {
        minijinja::HtmlEscape(text).to_string()
    }

    /// What `html` shows of a panel: the weather warnings' section, from its tag to its end.
    fn warnings_section(html: &str) -> &str {
        let start = html.find("<section id=\"ids-warnings\"").unwrap();
        &html[start..start + html[start..].find("</section>").unwrap()]
    }

    /// The page's panel and the poll have the same words, in the same order (vzdv-work#108).
    #[tokio::test]
    async fn the_page_lists_the_weather_warnings_first_with_the_polls_words() {
        use ids_warnings::tests::{Reply, Stub, four_warnings};
        let (airsigmet, cwa) = four_warnings(Utc::now());
        let stub = Stub::start().await;
        stub.reply("airsigmet", Reply::Json(airsigmet));
        stub.reply("cwa", Reply::Json(cwa));
        let state = state_reading(&stub).await;
        let session = roster_session(&state).await;
        state.weather_warnings.refresh().await;
        let field =
            response_json(request(&state, &session, "/ids/data").await).await["weather_warnings"]
                .clone();
        let html = body_text(request(&state, &session, "/ids").await).await;

        assert_eq!(
            (&field["state"], &field["message"]),
            (&json!("ok"), &json!(null))
        );
        let warnings = field["warnings"].as_array().unwrap();
        let words: Vec<[&str; 3]> = warnings
            .iter()
            .map(|w| ["title", "altitude", "zdv"].map(|key| w[key].as_str().unwrap()))
            .collect();
        assert_eq!(
            words,
            [
                [
                    "Convective SIGMET · thunderstorms",
                    "below FL310",
                    "touches"
                ],
                ["SIGMET · turbulence", "FL280 to FL370", "touches"],
                ["SIGMET · turbulence", "below 14,000 ft", "near"],
                ["CWA ZLC · mountain wave", "FL350 to FL450", "touches"],
            ]
        );

        // the first panel of the page, before KDEN's, for every controller on the roster
        let first = html.find(" data-panel=").unwrap();
        assert!(html[first..].starts_with(" data-panel=\"warnings\""));
        let section = warnings_section(&html);
        assert!(section.contains(
            "aria-labelledby=\"ids-warnings-title\" data-user=\"123\" data-state=\"ok\""
        ));
        assert!(section.contains("<span id=\"ids-warnings-title\">Weather warnings</span>"));
        // the heading's note, once for the pointer and once for a screen reader
        let note = "SIGMETs, convective SIGMETs and center weather advisories in and near ZDV, from the Aviation Weather Center.";
        assert_eq!(section.matches(note).count(), 2);
        assert!(section.contains(&format!("<div title=\"{note}\" role=\"presentation\">")));
        assert!(section.contains(&format!("<span class=\"visually-hidden\">{note}</span>")));
        // the warnings are the sim's own to a controller: nothing sets them apart from it
        let said = section.to_lowercase().replace('-', " ");
        assert!(!said.contains("real world") && !said.contains("vatsim"));
        assert!(
            section.contains("<p id=\"ids-warnings-message\" class=\"text-muted\" hidden></p>")
        );

        let (list, template) = section.split_once("<template").unwrap();
        let rows: Vec<&str> = list.split("<li ").skip(1).collect();
        assert_eq!(rows.len(), warnings.len());
        for (row, warning) in rows.iter().zip(warnings) {
            let text = |key: &str| escaped(warning[key].as_str().unwrap());
            assert!(
                row.starts_with(&format!("data-key=\"{}\">", text("key"))),
                "{row}"
            );
            for key in ["title", "altitude", "until"] {
                let start = row.find(&format!("data-field=\"{key}\"")).unwrap();
                let shown = &row[start..];
                let shown = &shown[shown.find('>').unwrap() + 1..shown.find("</span>").unwrap()];
                assert_eq!(shown, text(key), "{key}");
            }
            assert!(text("until").starts_with("until ") && text("until").ends_with('Z'));
            // the mark for one that is only near ZDV
            let near = &row[row.find("data-field=\"near\"").unwrap()..];
            let near = &near[..near.find("</span>").unwrap()];
            assert!(near.ends_with(">near ZDV"));
            assert_eq!(near.contains(" hidden"), warning["zdv"] != "near", "{near}");
            // its text as issued, escaped, under it: a browser drops the line break after <pre>
            assert!(row.contains(&format!(
                "<pre data-field=\"raw_text\">\n{}</pre>",
                text("raw_text")
            )));
            // the "new" mark is the browser's
            assert!(row.contains(
                "data-field=\"new\" class=\"badge text-info-emphasis bg-info-subtle\" hidden>new<"
            ));
        }
        assert!(rows[1].contains("&lt;b&gt;SEV&lt;&#x2f;b&gt;"));
        assert!(!section.contains("<b>"));
        // the row the script adds from has the same parts, empty
        assert!(template.contains("<li data-key=\"\">"));
        assert!(template.contains("<pre data-field=\"raw_text\">\n</pre>"));

        // not on an airport's page, an estimate's or the NTML log
        for path in ["/ids/KDEN", "/ids/KAPA", "/ids/KGXY", "/ids/ntml"] {
            let html = body_text(request(&state, &session, path).await).await;
            assert!(html.contains("<h2"), "{path}");
            assert!(
                !html.contains("ids-warnings") && !html.contains("ids-head-panels"),
                "{path}"
            );
        }
    }

    /// The panel of a quiet day, of a source that stopped answering and of one that never did
    /// (vzdv-work#108).
    #[tokio::test]
    async fn the_pages_weather_warnings_line_is_the_polls() {
        use ids_warnings::tests::{Reply, Stub, four_warnings};
        let stub = Stub::start().await;
        stub.reply("airsigmet", Reply::Status(500));
        stub.reply("cwa", Reply::Status(500));
        let state = state_reading(&stub).await;
        let session = roster_session(&state).await;
        let shown = async |css: &str| {
            let field = response_json(request(&state, &session, "/ids/data").await).await["weather_warnings"].clone();
            let html = body_text(request(&state, &session, "/ids").await).await;
            let section = warnings_section(&html);
            let message = field["message"].as_str().unwrap().to_string();
            assert!(
                section.contains(&format!(
                    "<p id=\"ids-warnings-message\" class=\"{css}\">{message}</p>"
                )),
                "{section}"
            );
            assert!(section.contains(&format!(
                "data-state=\"{}\"",
                field["state"].as_str().unwrap()
            )));
            let list = section.split_once("<template").unwrap().0;
            assert_eq!(
                list.matches("<li ").count(),
                field["warnings"].as_array().unwrap().len()
            );
            (message, list.matches("<li ").count())
        };
        state.weather_warnings.refresh().await;
        assert_eq!(
            shown("text-warning").await,
            ("Weather warnings unavailable".to_string(), 0)
        );
        // nothing in effect
        stub.reply("airsigmet", Reply::NoContent);
        stub.reply("cwa", Reply::NoContent);
        state.weather_warnings.refresh().await;
        let (message, rows) = shown("text-muted").await;
        assert!(
            message.starts_with("No SIGMETs or CWAs for ZDV · checked ") && message.ends_with('Z')
        );
        assert_eq!(rows, 0);
        // four, then no answer: they stay
        let (airsigmet, cwa) = four_warnings(Utc::now());
        stub.reply("airsigmet", Reply::Json(airsigmet));
        stub.reply("cwa", Reply::Json(cwa));
        state.weather_warnings.refresh().await;
        stub.reply("airsigmet", Reply::Status(500));
        stub.reply("cwa", Reply::Status(500));
        state.weather_warnings.refresh().await;
        let (message, rows) = shown("text-warning").await;
        assert!(
            message.starts_with("Last updated ")
                && message.ends_with("Z · the source is not answering")
        );
        assert_eq!(rows, 4);
    }

    /// The overview poll's fields without `airports`: those before vzdv-work#106, and
    /// `weather_warnings` (vzdv-work#107).
    const POLL_FIELDS: [&str; 8] = [
        "updated_at",
        "warning",
        "rows",
        "plans",
        "checks",
        "ntml",
        "kden_gates",
        "weather_warnings",
    ];

    /// A state with weather, an ATIS at KAPA and the sample feed's flight plans, and a session
    /// on the roster.
    async fn widget_state() -> (Arc<AppState>, Session) {
        let state = state().await;
        set_weather(
            &state,
            &[
                "KDEN 121853Z 18005KT 10SM CLR 05/M05 A3003",
                "KAPA 121853Z 17008KT 10SM CLR 05/M05 A2993",
                "KASE 121853Z 19005KT 10SM CLR 05/M05 A3015",
                "KEGE 121853Z 10008KT 10SM CLR 05/M05 A3015",
                "KCOS 121853Z 14004KT 10SM CLR 05/M05 A2997",
            ],
        );
        insert_atis(&state, "SOUTH VMC", Utc::now()).await;
        let read = feed_read(
            &state,
            super::super::ids_traffic::tests::sample_feed(),
            Utc::now(),
        );
        set_feed(&state, &read);
        let session = roster_session(&state).await;
        (state, session)
    }

    fn keys(data: &serde_json::Value) -> Vec<&str> {
        data.as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .sorted()
            .collect()
    }

    /// vzdv-work#106 AC6 and AC10 (the decision record's Decision 4, option A): without
    /// `airports` the poll answers as before #106, field for field; with one, two or four
    /// airports it adds `airports`, each that airport page's detail without its flight plans,
    /// from the same snapshot, and changes nothing else.
    #[tokio::test]
    async fn the_poll_adds_the_asked_airports_details_and_changes_nothing_else() {
        let (state, session) = widget_state().await;
        let before = response_json(request(&state, &session, "/ids/data").await).await;
        assert_eq!(
            keys(&before),
            POLL_FIELDS.into_iter().sorted().collect_vec()
        );
        // an empty list, or another question, is no list
        for path in ["/ids/data?airports=", "/ids/data?other=KASE"] {
            assert_eq!(
                response_json(request(&state, &session, path).await).await,
                before,
                "{path}"
            );
        }
        for asked in [
            vec!["KASE"],
            vec!["KASE", "KEGE"],
            vec!["KDEN", "KASE", "KEGE", "KAPA"],
        ] {
            let path = format!("/ids/data?airports={}", asked.join(","));
            let data = response_json(request(&state, &session, &path).await).await;
            assert_eq!(
                keys(&data),
                POLL_FIELDS
                    .into_iter()
                    .chain(["airports"])
                    .sorted()
                    .collect_vec(),
                "{path}"
            );
            for field in POLL_FIELDS {
                assert_eq!(data[field], before[field], "{path}: {field}");
            }
            let airports = &data["airports"];
            assert_eq!(keys(airports), asked.iter().copied().sorted().collect_vec());
            for icao in &asked {
                let mut own =
                    response_json(request(&state, &session, &format!("/ids/{icao}/data")).await)
                        .await["detail"]
                        .clone();
                own.as_object_mut().unwrap().remove("plans").unwrap();
                assert_eq!(airports[icao], own, "{path}: {icao}");
            }
        }
        // what a widget shows is there: KAPA's ATIS with its text, KDEN's gate tables
        let data =
            response_json(request(&state, &session, "/ids/data?airports=KAPA,KDEN").await).await;
        assert_eq!(data["airports"]["KAPA"]["atis"][0]["preset"], "SOUTH VMC");
        assert_eq!(data["airports"]["KAPA"]["atis"][0]["letter"], "B");
        assert!(
            !data["airports"]["KDEN"]["dep_rows"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(data["airports"]["KDEN"].get("plans").is_none());
    }

    /// vzdv-work#106 AC5: the poll asks only for airports a widget may show, the 15 with a
    /// procedure, each once, at most four; else 400 and why, as JSON. The roster's check comes
    /// first.
    #[tokio::test]
    async fn the_poll_refuses_an_airport_a_widget_may_not_show() {
        let (state, signed_in) = widget_state().await;
        assert!(state.config.airports.all.iter().any(|a| a.code == "RIL"));
        for (what, list) in [
            ("a fifth", "KDEN,KASE,KEGE,KAPA,KCOS"),
            ("an airport without a procedure", "KRIL"),
            ("an airport not in the IDS", "KXYZ"),
            ("lower case", "kase"),
            ("twice", "KASE,KASE"),
            ("an empty name", "KASE,"),
            ("markup", "%3Cb%3EKASE"),
        ] {
            let path = format!("/ids/data?airports={list}");
            let response = request(&state, &signed_in, &path).await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{what}");
            let data = response_json(response).await;
            let error = data["error"].as_str().unwrap();
            assert!(!error.contains('<'), "{what}: {error}");
            assert_eq!(keys(&data), ["error"], "{what}");
        }
        // two lists: not a question the page asks
        let response = request(&state, &signed_in, "/ids/data?airports=KASE&airports=KEGE").await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        // without a session the answer is the roster's, whatever the list
        let response = request(&state, &session(), "/ids/data?airports=KXYZ").await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    /// The decision record's open point for vzdv-work#106 (Decision 4, "Not verified"): the
    /// overview's `plans` hold every flight plan an airport's own list holds, the same plan on
    /// the same side, so a widget takes an airport's plans from there and option A sends none
    /// of its own.
    #[tokio::test]
    async fn the_overviews_plans_hold_each_airports_own() {
        let (state, _) = widget_state().await;
        let snapshot = get_snapshot(&state).await.unwrap();
        let listed = snapshot.plans.as_ref().unwrap();
        let mut compared = 0;
        assert_eq!(snapshot.airports.len(), PROCEDURE_AIRPORTS.len());
        for (icao, detail) in &snapshot.airports {
            let own: Vec<serde_json::Value> = detail
                .plans
                .as_ref()
                .unwrap()
                .iter()
                .map(|plan| serde_json::to_value(plan).unwrap())
                .collect();
            let from_list: Vec<serde_json::Value> = listed
                .iter()
                .filter_map(|plan| {
                    let departs = plan.dep_airport.as_deref() == Some(icao.as_str());
                    let arrives = plan.arr_airport.as_deref() == Some(icao.as_str());
                    (departs || arrives).then(|| {
                        let mut value = serde_json::to_value(plan).unwrap();
                        let fields = value.as_object_mut().unwrap();
                        fields.remove("dep_airport");
                        fields.remove("arr_airport");
                        fields.insert("departs".into(), json!(departs));
                        fields.insert("arrives".into(), json!(arrives));
                        value
                    })
                })
                .collect();
            assert_eq!(from_list, own, "{icao}");
            compared += own.len();
        }
        assert!(compared >= 2, "the sample feed touches KCOS and KCFO");
    }

    /// vzdv-work#106: the Layout menu offers the 15 airports with a procedure, in order, and says
    /// the limit; the page has the widget's template once, and no widget until the script adds one.
    #[tokio::test]
    async fn the_overview_offers_the_airports_a_widget_may_show() {
        let (state, session) = widget_state().await;
        let html = body_text(request(&state, &session, "/ids").await).await;
        let start = html.find("id=\"ids-layout-widget-select\"").unwrap();
        let end = start + html[start..].find("</select>").unwrap();
        let offered: Vec<&str> = html[start..end]
            .split("<option value=\"")
            .skip(1)
            .map(|option| &option[..option.find('"').unwrap()])
            .collect();
        assert_eq!(offered, PROCEDURE_AIRPORTS);
        assert!(html.contains("0 of 4 airports"));
        assert_eq!(html.matches("id=\"ids-widget-template\"").count(), 1);
        assert!(!html.contains("data-panel=\"airport:"));
        // the template holds no id (two widgets would repeat it: the script gives the heading
        // one that carries the airport) and no panel name; KDEN's tables, since KDEN is listed
        let start = html.find("<template id=\"ids-widget-template\">").unwrap();
        let template = &html[start..];
        let template = &template[..template.find("</section>\n</template>").unwrap()];
        let inner = &template[template.find('>').unwrap()..];
        assert!(!inner.contains(" id="), "{inner}");
        assert!(!inner.contains("data-panel"));
        // every part static/ids_page.js and static/ids_layout.js write (js-tests' WIDGET_FIELDS)
        for name in [
            "link",
            "plain",
            "conditions",
            "wind",
            "altimeter",
            "departures",
            "arrivals",
            "charts",
            "state",
            "body",
            "dep_rwys",
            "dep_source",
            "dep_name",
            "arr_rwys",
            "arr_source",
            "arr_name",
            "issue",
            "suggestion",
            "suggested_flow",
            "metar",
            "gates",
            "dep_table",
            "arr_part",
            "arr_variant",
            "arr_table",
            "atis_empty",
            "plans_empty",
        ] {
            assert!(inner.contains(&format!("data-field=\"{name}\"")), "{name}");
        }
        for rows in ["dep", "arr", "atis", "plans"] {
            assert_eq!(
                inner.matches(&format!("data-rows=\"{rows}\"")).count(),
                1,
                "{rows}"
            );
            assert_eq!(
                inner.matches(&format!("data-row=\"{rows}\"")).count(),
                1,
                "{rows}"
            );
        }
    }
}
