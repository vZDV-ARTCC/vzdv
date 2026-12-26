//! A controller's IDS panel layout, kept in their account so it follows them to any device
//! (vzdv-work#79; the decision record `docs/adr/ids-layout.md`, Decision 2, in vzdv-work).
//!
//! `/ids` reads the layout when the page loads and puts it into the page; `PUT /ids/layout`
//! saves it ("Done"), and with it the controller's own named layouts (vzdv-work#81: the same
//! document, the same row), and `DELETE /ids/layout` removes it ("Reset to default" with no
//! named layout kept; with one, the page saves the default layout and its named ones). The poll
//! (`/ids/data`) never touches it. The controller is the session's, never one named in the
//! request. A write from another site is refused by the site-wide check (`csrf`) before it
//! gets here; these routes also take only a JSON body.
//!
//! Besides the page's seven panels, a layout may hold up to [`MAX_WIDGETS`] airport widgets
//! (vzdv-work#106), each for an airport of `ids.json`; a save with any other is refused (400).
//! Their details come with the poll, which still reads no layout.
//!
//! The table `ids_layout` is created by hand on a database that already exists (the owner's
//! step before deploying). Until then, reading counts as "no layout" and is logged once, and
//! a save or a reset answers 503: the page keeps the layout in the browser and sends it on a
//! later load.

use crate::{
    endpoints::ids::{MAX_WIDGETS, access_denied, roster_access, widget_airport},
    shared::{AppError, AppState, SESSION_USER_INFO_KEY, UserInfo},
};
use axum::{
    Router,
    extract::{DefaultBodyLimit, Json as JsonE, State, rejection::JsonRejection},
    response::{IntoResponse, Json as JsonR, Response},
    routing::put,
};
use chrono::{DateTime, Utc};
use log::{error, warn};
use reqwest::StatusCode;
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, MapAccess, Visitor},
    ser::SerializeMap,
};
use serde_json::json;
use sqlx::{Pool, Sqlite};
use std::{
    fmt,
    ops::RangeInclusive,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tower_sessions::Session;
use vzdv::{config::ConfigIDS, sql};

/// The largest body a save may have (a layout is about 500 bytes; the largest document the
/// check allows, with ten named layouts, every panel pinned and four airport widgets in each,
/// is 11,685 bytes: under two thirds of this).
const MAX_BODY: usize = 18 * 1024;
/// The layout format the page writes (`static/ids_layout.js`), and its limits.
const LAYOUT_VERSION: u32 = 1;
const GRID_COLUMNS: u32 = 24;
const MAX_Y: u32 = 2000;
const MAX_H: u32 = 500;

/// The most named layouts a controller keeps (#81), and the longest name, in characters.
const MAX_NAMED: usize = 10;
const MAX_NAME_CHARS: usize = 40;

/// The docks on the page's four edges (vzdv-work#105; the decision record's Decision 3, the
/// design `docs/design/ids-layout-docks.md`, both in vzdv-work): a panel's place in a dock is
/// 0 to 15, and a dock's size is its width in px at the sides, its height in rows of 16 px at
/// the top and bottom, within the design's limits.
const MAX_DOCK_INDEX: u32 = 15;
const SIDE_DOCK_PX: RangeInclusive<u32> = 280..=640;
const FLAT_DOCK_ROWS: RangeInclusive<u32> = 6..=24;

/// The facility's layouts (vzdv-work#80): "Default", "KDEN focus" and "Center", as the design
/// draws them, listed by name in the Layout menu. Each is a layout in the format above, NTML
/// pinned on the right edge (#105). They change by pull request only; `/ids` puts the file into
/// the page as it is, and the page checks each by the layout module's rules, leaving out or
/// repairing one it cannot use.
pub const PRESETS: &str = include_str!("ids_layout_presets.json");

/// A layout, format version 1, as `static/ids_layout.js` writes it: the panels of `/ids` in
/// the page's order, each placed in whole grid units and maybe pinned to an edge, the docks'
/// sizes, and the controller's own named layouts (#81), in the order they were saved. Anything
/// not in this structure is refused: another field, another panel, a panel twice, a dock that
/// is not one of the four edges.
#[derive(Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    v: u32,
    cols: u32,
    panels: Panels,
    /// Written only when a dock's size is not the one it starts with (#105).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    docks: Option<Docks>,
    /// Written only when there is one, as the page writes it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    layouts: Vec<Named>,
}

/// One of the controller's own layouts: the name they gave it, its panels and its docks. The
/// name is only ever shown as text.
#[derive(Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Named {
    name: String,
    panels: Panels,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    docks: Option<Docks>,
}

/// The panels of a layout: the page's seven by their names, then the controller's airport widgets
/// (vzdv-work#106), each named `airport:` and the airport's identifier, `airport:KASE`, in the
/// order the page wrote them. Written in that order; any other name is refused, and so is a name
/// twice.
#[derive(Debug, PartialEq)]
struct Panels {
    /// The weather warnings, a panel since vzdv-work#108 (`weather` is the weather lookup). A
    /// layout saved before has none, and the page puts them at the top, their default place.
    warnings: Option<Place>,
    kden: Place,
    /// The airport table can never be removed, so its entry has no `removed` mark.
    airports: FixedPlace,
    plans: Place,
    charts: Place,
    weather: Place,
    /// NTML, a panel since #105. A layout saved before has none, and the page pins NTML on
    /// the right edge, its default place.
    ntml: Option<Place>,
    /// The airport widgets (#106), by the airport's identifier. A widget removed leaves the
    /// layout, so its entry has no `removed` mark either.
    widgets: Vec<(String, FixedPlace)>,
}

/// A widget's panel name is this and the airport's identifier.
const WIDGET_PREFIX: &str = "airport:";
/// The page's panels by name, for the message that refuses another.
const PANEL_FIELDS: &[&str] = &[
    "warnings",
    "kden",
    "airports",
    "plans",
    "charts",
    "weather",
    "ntml",
    "airport:<identifier>",
];

impl<'de> Deserialize<'de> for Panels {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct PanelsVisitor;

        impl<'de> Visitor<'de> for PanelsVisitor {
            type Value = Panels;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("the panels of /ids")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Panels, A::Error> {
                fn once<'de, T: Deserialize<'de>, A: MapAccess<'de>>(
                    slot: &mut Option<T>,
                    name: &'static str,
                    map: &mut A,
                ) -> Result<(), A::Error> {
                    if slot.is_some() {
                        return Err(de::Error::duplicate_field(name));
                    }
                    *slot = Some(map.next_value()?);
                    Ok(())
                }
                let (mut warnings, mut kden, mut airports, mut plans) = (None, None, None, None);
                let (mut charts, mut weather, mut ntml) = (None, None, None);
                let mut widgets: Vec<(String, FixedPlace)> = Vec::new();
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "warnings" => once(&mut warnings, "warnings", &mut map)?,
                        "kden" => once(&mut kden, "kden", &mut map)?,
                        "airports" => once(&mut airports, "airports", &mut map)?,
                        "plans" => once(&mut plans, "plans", &mut map)?,
                        "charts" => once(&mut charts, "charts", &mut map)?,
                        "weather" => once(&mut weather, "weather", &mut map)?,
                        "ntml" => once(&mut ntml, "ntml", &mut map)?,
                        other => {
                            let Some(icao) = other.strip_prefix(WIDGET_PREFIX) else {
                                return Err(de::Error::unknown_field(other, PANEL_FIELDS));
                            };
                            if widgets.iter().any(|(known, _)| known == icao) {
                                return Err(de::Error::custom(format_args!(
                                    "duplicate panel `{other}`"
                                )));
                            }
                            widgets.push((icao.to_owned(), map.next_value()?));
                        }
                    }
                }
                Ok(Panels {
                    warnings,
                    kden: kden.ok_or_else(|| de::Error::missing_field("kden"))?,
                    airports: airports.ok_or_else(|| de::Error::missing_field("airports"))?,
                    plans: plans.ok_or_else(|| de::Error::missing_field("plans"))?,
                    charts: charts.ok_or_else(|| de::Error::missing_field("charts"))?,
                    weather: weather.ok_or_else(|| de::Error::missing_field("weather"))?,
                    ntml,
                    widgets,
                })
            }
        }

        deserializer.deserialize_map(PanelsVisitor)
    }
}

impl Serialize for Panels {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        if let Some(warnings) = &self.warnings {
            map.serialize_entry("warnings", warnings)?;
        }
        map.serialize_entry("kden", &self.kden)?;
        map.serialize_entry("airports", &self.airports)?;
        map.serialize_entry("plans", &self.plans)?;
        map.serialize_entry("charts", &self.charts)?;
        map.serialize_entry("weather", &self.weather)?;
        if let Some(ntml) = &self.ntml {
            map.serialize_entry("ntml", ntml)?;
        }
        for (icao, place) in &self.widgets {
            map.serialize_entry(&format!("{WIDGET_PREFIX}{icao}"), place)?;
        }
        map.end()
    }
}

/// One of the four edges a panel may be pinned to.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Dock {
    Left,
    Right,
    Top,
    Bottom,
}

impl Dock {
    fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Top => "top",
            Self::Bottom => "bottom",
        }
    }

    /// The limits of its size: px at the sides, rows at the top and bottom.
    fn sizes(self) -> RangeInclusive<u32> {
        match self {
            Self::Left | Self::Right => SIDE_DOCK_PX,
            Self::Top | Self::Bottom => FLAT_DOCK_ROWS,
        }
    }
}

/// A removable panel's place and size in the grid, whether the controller removed it (#82),
/// and the dock it is pinned to with its position there (#105). A pinned panel keeps its place
/// in the grid, where it goes when it is taken back.
#[derive(Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Place {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    /// Written only when true, as the page writes it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    removed: bool,
    /// Both or neither, written only for a pinned panel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dock: Option<Dock>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    i: Option<u32>,
}

/// The place and size of a panel that is never marked removed, and its dock: the airport table's,
/// which can be pinned like the others, and an airport widget's (#106), which leaves the layout
/// when it is removed.
#[derive(Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct FixedPlace {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dock: Option<Dock>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    i: Option<u32>,
}

/// The docks whose size is named; one not named has the size it starts with.
#[derive(Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Docks {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    left: Option<DockSize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    right: Option<DockSize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    top: Option<DockSize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bottom: Option<DockSize>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct DockSize {
    size: u32,
}

/// What the check reads of a panel's entry, whichever kind it is.
struct Spot {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    dock: Option<Dock>,
    i: Option<u32>,
}

/// Whether a place lies within the grid: at least a column wide, within the 24 columns,
/// at most row 2000, 1 to 500 rows tall.
fn within_grid(spot: &Spot) -> bool {
    spot.w >= 1
        && spot.x.saturating_add(spot.w) <= GRID_COLUMNS
        && spot.y <= MAX_Y
        && (1..=MAX_H).contains(&spot.h)
}

impl Place {
    fn spot(&self) -> Spot {
        Spot {
            x: self.x,
            y: self.y,
            w: self.w,
            h: self.h,
            dock: self.dock,
            i: self.i,
        }
    }
}

impl FixedPlace {
    fn spot(&self) -> Spot {
        Spot {
            x: self.x,
            y: self.y,
            w: self.w,
            h: self.h,
            dock: self.dock,
            i: self.i,
        }
    }
}

impl Layout {
    /// Why this layout cannot be kept, if it cannot. `ids_config`: the airports a widget may show.
    fn problem(&self, ids_config: &ConfigIDS) -> Option<String> {
        if self.v != LAYOUT_VERSION {
            return Some(format!("format version {} is not {LAYOUT_VERSION}", self.v));
        }
        if self.cols != GRID_COLUMNS {
            return Some(format!("{} columns is not {GRID_COLUMNS}", self.cols));
        }
        if let Some(problem) = self.panels.problem(ids_config) {
            return Some(problem);
        }
        if let Some(problem) = self.docks.as_ref().and_then(Docks::problem) {
            return Some(problem);
        }
        if self.layouts.len() > MAX_NAMED {
            return Some(format!(
                "{} named layouts is more than {MAX_NAMED}",
                self.layouts.len()
            ));
        }
        for (i, named) in self.layouts.iter().enumerate() {
            if let Some(problem) = name_problem(&named.name) {
                return Some(format!("named layout {}: {problem}", i + 1));
            }
            if self.layouts[..i]
                .iter()
                .any(|other| other.name == named.name)
            {
                return Some(format!("named layout {}: the name is used twice", i + 1));
            }
            if let Some(problem) = named
                .panels
                .problem(ids_config)
                .or_else(|| named.docks.as_ref().and_then(Docks::problem))
            {
                return Some(format!("named layout {}: {problem}", i + 1));
            }
        }
        None
    }
}

impl Panels {
    /// Each panel's entry, in the page's order, its widgets last.
    fn spots(&self) -> Vec<(String, Spot)> {
        let mut spots = Vec::new();
        if let Some(warnings) = &self.warnings {
            spots.push(("warnings".to_owned(), warnings.spot()));
        }
        spots.extend([
            ("kden".to_owned(), self.kden.spot()),
            ("airports".to_owned(), self.airports.spot()),
            ("plans".to_owned(), self.plans.spot()),
            ("charts".to_owned(), self.charts.spot()),
            ("weather".to_owned(), self.weather.spot()),
        ]);
        if let Some(ntml) = &self.ntml {
            spots.push(("ntml".to_owned(), ntml.spot()));
        }
        for (icao, place) in &self.widgets {
            spots.push((format!("{WIDGET_PREFIX}{icao}"), place.spot()));
        }
        spots
    }

    /// Why these panels cannot be kept, if they cannot: more than four airport widgets, or one
    /// for an airport a widget may not show (not one of `ids_config`'s); a panel not within the
    /// grid, pinned without its position in the dock (or with a position without a dock), past a
    /// dock's sixteenth place, or at a place in a dock another panel has.
    fn problem(&self, ids_config: &ConfigIDS) -> Option<String> {
        if self.widgets.len() > MAX_WIDGETS {
            return Some(format!(
                "{} airport details is more than {MAX_WIDGETS}",
                self.widgets.len()
            ));
        }
        if let Some((icao, _)) = self
            .widgets
            .iter()
            .find(|(icao, _)| !widget_airport(ids_config, icao))
        {
            // only a short plain form of what was sent goes back
            let shown: String = icao
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .take(8)
                .collect();
            return Some(format!(
                "panel {WIDGET_PREFIX}{shown} is not an airport with details in the IDS"
            ));
        }
        let spots = self.spots();
        for (k, (name, spot)) in spots.iter().enumerate() {
            if !within_grid(spot) {
                return Some(format!("panel {name} is not within the grid"));
            }
            match (spot.dock, spot.i) {
                (Some(_), None) | (None, Some(_)) => {
                    return Some(format!(
                        "panel {name} needs both a dock and its place in it, or neither"
                    ));
                }
                (Some(_), Some(i)) if i > MAX_DOCK_INDEX => {
                    return Some(format!(
                        "panel {name} is at place {i} of a dock, past {MAX_DOCK_INDEX}"
                    ));
                }
                (Some(dock), Some(i)) => {
                    if spots[..k]
                        .iter()
                        .any(|(_, other)| other.dock == Some(dock) && other.i == Some(i))
                    {
                        return Some(format!(
                            "panel {name} is at a place of the {} dock another panel has",
                            dock.name()
                        ));
                    }
                }
                (None, None) => {}
            }
        }
        None
    }
}

impl Docks {
    /// Why these sizes cannot be kept, if they cannot: one is outside its dock's limits.
    fn problem(&self) -> Option<String> {
        [
            (Dock::Left, &self.left),
            (Dock::Right, &self.right),
            (Dock::Top, &self.top),
            (Dock::Bottom, &self.bottom),
        ]
        .into_iter()
        .find_map(|(dock, size)| {
            let size = size.as_ref()?.size;
            let limits = dock.sizes();
            (!limits.contains(&size)).then(|| {
                format!(
                    "the {} dock's size {size} is not within {} to {}",
                    dock.name(),
                    limits.start(),
                    limits.end()
                )
            })
        })
    }
}

/// Why a named layout's name cannot be kept, if it cannot: it is blank, longer than 40
/// characters, or holds a control character. (The page also refuses a name already used in
/// another case; the server only refuses the same name twice.)
fn name_problem(name: &str) -> Option<&'static str> {
    if name.trim().is_empty() {
        Some("the name is empty")
    } else if name.chars().count() > MAX_NAME_CHARS {
        Some("the name is longer than 40 characters")
    } else if name.chars().any(char::is_control) {
        Some("the name holds a control character")
    } else {
        None
    }
}

/// What the page gets of the account's layout (attributes of its script tag).
#[derive(Debug, Serialize, PartialEq)]
pub struct AccountLayout {
    /// `ok` when the account was read (it may hold no layout), `off` when it could not be
    /// (the table is not there yet): the page then keeps what the browser has.
    pub state: &'static str,
    /// The stored layout, as the site wrote it, or empty.
    pub layout: String,
    /// When it was saved (RFC 3339), or empty.
    pub updated_at: String,
}

impl AccountLayout {
    fn off() -> Self {
        Self {
            state: "off",
            layout: String::new(),
            updated_at: String::new(),
        }
    }
}

/// Set once the missing table has been logged, so a page load does not log it again.
static MISSING_TABLE_LOGGED: AtomicBool = AtomicBool::new(false);

/// Whether the error is SQLite's for a missing `ids_layout` table.
fn missing_table(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .is_some_and(|e| e.message().contains("no such table: ids_layout"))
}

#[cfg(test)]
thread_local! {
    /// How often this thread read a stored layout (a test's poll must not).
    pub(crate) static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The controller's stored layout, for `/ids`. Never an error: without the table, or when
/// the read fails, the page gets `off` and keeps the browser's copy.
pub async fn account_layout(db: &Pool<Sqlite>, cid: u32) -> AccountLayout {
    #[cfg(test)]
    READS.with(|reads| reads.set(reads.get() + 1));
    let row: Result<Option<(String, DateTime<Utc>)>, sqlx::Error> =
        sqlx::query_as(sql::GET_IDS_LAYOUT)
            .bind(cid)
            .fetch_optional(db)
            .await;
    match row {
        Ok(Some((layout, updated_at))) => AccountLayout {
            state: "ok",
            layout,
            updated_at: updated_at.to_rfc3339(),
        },
        Ok(None) => AccountLayout {
            state: "ok",
            layout: String::new(),
            updated_at: String::new(),
        },
        Err(e) if missing_table(&e) => {
            if !MISSING_TABLE_LOGGED.swap(true, Ordering::Relaxed) {
                warn!(
                    "The table ids_layout is not in the database, so IDS layouts are kept in browsers only: run its SQL (vzdv-work#79)"
                );
            }
            AccountLayout::off()
        }
        Err(e) => {
            error!("Could not read the IDS layout of {cid}: {e}");
            AccountLayout::off()
        }
    }
}

/// A refusal, as JSON.
fn refused(status: StatusCode, message: impl Into<String>) -> Response {
    (status, JsonR(json!({ "error": message.into() }))).into_response()
}

/// The answer when the table is not there yet.
fn table_missing(what: &str, cid: u32) -> Response {
    warn!(
        "Could not {what} the IDS layout of {cid}: the table ids_layout is not in the database (vzdv-work#79)"
    );
    refused(
        StatusCode::SERVICE_UNAVAILABLE,
        "Layouts cannot be kept in accounts yet.",
    )
}

/// The session's controller, if they may use the IDS.
async fn controller(session: &Session) -> Result<Result<u32, Response>, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    Ok(match (roster_access(&user_info), user_info) {
        (Ok(()), Some(user)) => Ok(user.cid),
        (Err(status), _) => Err(access_denied(status)),
        (Ok(()), None) => Err(access_denied(StatusCode::UNAUTHORIZED)),
    })
}

/// Save the session controller's layout ("Done"): replaces the one before.
async fn save_layout(
    State(state): State<Arc<AppState>>,
    session: Session,
    body: Result<JsonE<Layout>, JsonRejection>,
) -> Result<Response, AppError> {
    let cid = match controller(&session).await? {
        Ok(cid) => cid,
        Err(response) => return Ok(response),
    };
    let layout = match body {
        Ok(JsonE(layout)) => layout,
        Err(rejection) => {
            let status = match &rejection {
                // not a layout of this format: the story's 400, not axum's 422
                JsonRejection::JsonDataError(_) | JsonRejection::JsonSyntaxError(_) => {
                    StatusCode::BAD_REQUEST
                }
                // 415 without a JSON content type, 413 over the size limit
                other => other.status(),
            };
            return Ok(refused(status, rejection.body_text()));
        }
    };
    if let Some(problem) = layout.problem(&state.ids_config) {
        return Ok(refused(
            StatusCode::BAD_REQUEST,
            format!("Not a layout this page can keep: {problem}."),
        ));
    }
    // the site's own writing of the layout, never the text it received
    let text = serde_json::to_string(&layout)?;
    let now = Utc::now();
    let saved = sqlx::query(sql::UPSERT_IDS_LAYOUT)
        .bind(cid)
        .bind(&text)
        .bind(now)
        .execute(&state.db)
        .await;
    match saved {
        Ok(_) => Ok(JsonR(json!({ "updated_at": now.to_rfc3339() })).into_response()),
        Err(e) if missing_table(&e) => Ok(table_missing("save", cid)),
        Err(e) => Err(e.into()),
    }
}

/// Remove the session controller's layout ("Reset to default").
async fn delete_layout(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Response, AppError> {
    let cid = match controller(&session).await? {
        Ok(cid) => cid,
        Err(response) => return Ok(response),
    };
    let deleted = sqlx::query(sql::DELETE_IDS_LAYOUT)
        .bind(cid)
        .execute(&state.db)
        .await;
    match deleted {
        Ok(_) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) if missing_table(&e) => Ok(table_missing("remove", cid)),
        Err(e) => Err(e.into()),
    }
}

/// This file's routes, merged into the IDS's (which mark every answer `no-store`).
pub fn router() -> Router<Arc<AppState>> {
    Router::new().route(
        "/ids/layout",
        put(save_layout)
            .delete(delete_layout)
            .layer(DefaultBodyLimit::max(MAX_BODY)),
    )
}

#[cfg(test)]
mod tests {
    //! Through the site's whole router (`load_router`: the cross-site check, the sessions),
    //! as a browser on the site's pages sends them.

    use super::*;
    use crate::endpoints::{
        auth::tests::SITE,
        ids::tests::{body_text, counted_pool, register_user, state_where, statements, user},
    };
    use axum::{
        body::Body,
        http::{HeaderName, Request, header},
    };
    use std::collections::HashMap;
    use time::OffsetDateTime;
    use tower::ServiceExt;
    use tower_sessions::{
        SessionManagerLayer, SessionStore,
        session::{Id, Record},
    };
    use tower_sessions_sqlx_store::SqliteStore;

    /// The table as the owner accepted it (vzdv-work#79), to run by hand on the live database.
    const STORY_SQL: &str = "CREATE TABLE ids_layout (
    id INTEGER PRIMARY KEY NOT NULL,
    cid INTEGER NOT NULL UNIQUE,
    layout TEXT NOT NULL,
    updated_at TEXT NOT NULL,

    FOREIGN KEY (cid) REFERENCES controller(cid)
) STRICT;";

    /// A layout as `static/ids_layout.js` writes it (`layoutText`): the site stores the same text.
    const PAGE_TEXT: &str = r#"{"v":1,"cols":24,"panels":{"kden":{"x":12,"y":0,"w":12,"h":30},"airports":{"x":0,"y":0,"w":12,"h":60},"plans":{"x":10,"y":60,"w":14,"h":30},"charts":{"x":0,"y":60,"w":6,"h":20},"weather":{"x":12,"y":30,"w":6,"h":10}}}"#;

    /// The signed-in controller, and another one with a layout of their own.
    const CID: u32 = 123;
    const OTHER_CID: u32 = 456;
    const OFF_ROSTER_CID: u32 = 789;
    const OTHER_TEXT: &str = r#"{"v":1,"cols":24,"panels":{"kden":{"x":0,"y":0,"w":24,"h":23},"airports":{"x":0,"y":23,"w":24,"h":44},"plans":{"x":0,"y":67,"w":24,"h":24},"charts":{"x":0,"y":91,"w":8,"h":14},"weather":{"x":16,"y":0,"w":8,"h":14}}}"#;

    struct Site {
        state: Arc<AppState>,
        router: Router,
        store: SqliteStore,
    }

    impl Site {
        async fn new() -> Self {
            Self::with(None).await
        }

        /// The site on the database `db` (one whose statements a test counts).
        async fn with_db(db: sqlx::SqlitePool) -> Self {
            Self::with(Some(db)).await
        }

        async fn with(db: Option<sqlx::SqlitePool>) -> Self {
            let state = state_where(move |state| {
                state.config.hosted_domain = SITE.to_owned();
                if let Some(db) = db {
                    state.db = db;
                }
            })
            .await;
            register_user(&state, true, "ZDV").await;
            sqlx::query(sql::INSERT_USER_SIMPLE)
                .bind(OTHER_CID)
                .bind("Other")
                .bind("Controller")
                .bind(1)
                .bind("ZDV")
                .execute(&state.db)
                .await
                .unwrap();
            sqlx::query(sql::UPSERT_IDS_LAYOUT)
                .bind(OTHER_CID)
                .bind(OTHER_TEXT)
                .bind("2026-12-01T00:00:00+00:00")
                .execute(&state.db)
                .await
                .unwrap();
            let store = SqliteStore::new(state.db.clone());
            store.migrate().await.unwrap();
            let router = crate::load_router(SessionManagerLayer::new(store.clone()), &state)
                .with_state(state.clone());
            Self {
                state,
                router,
                store,
            }
        }

        /// The session cookie of a new session signed in as this user.
        async fn cookie(&self, user: UserInfo) -> String {
            let mut record = Record {
                id: Id::default(),
                data: HashMap::from([(
                    SESSION_USER_INFO_KEY.to_owned(),
                    serde_json::to_value(user).unwrap(),
                )]),
                expiry_date: OffsetDateTime::now_utc() + time::Duration::hours(1),
            };
            self.store.create(&mut record).await.unwrap();
            format!("id={}", record.id)
        }

        /// The signed-in controller on the roster.
        async fn controller(&self) -> String {
            self.cookie(user(true, true)).await
        }

        async fn send(
            &self,
            method: &str,
            uri: &str,
            cookie: Option<&str>,
            headers: &[(HeaderName, &str)],
            body: impl Into<Body>,
        ) -> Response {
            let mut request = Request::builder().method(method).uri(uri);
            if let Some(cookie) = cookie {
                request = request.header(header::COOKIE, cookie);
            }
            for (name, value) in headers {
                request = request.header(name, *value);
            }
            self.router
                .clone()
                .oneshot(request.body(body.into()).unwrap())
                .await
                .unwrap()
        }

        /// A save from the site's own page, as `fetch` sends it.
        async fn put(&self, cookie: Option<&str>, body: impl Into<Body>) -> Response {
            self.send(
                "PUT",
                "/ids/layout",
                cookie,
                &[
                    (header::ORIGIN, SITE),
                    (header::CONTENT_TYPE, "application/json"),
                ],
                body,
            )
            .await
        }

        /// "Reset to default" from the site's own page.
        async fn delete(&self, cookie: Option<&str>) -> Response {
            self.send(
                "DELETE",
                "/ids/layout",
                cookie,
                &[(header::ORIGIN, SITE)],
                Body::empty(),
            )
            .await
        }

        /// The stored layout of a controller: its text and time.
        async fn stored(&self, cid: u32) -> Option<(String, String)> {
            sqlx::query_as("SELECT layout, updated_at FROM ids_layout WHERE cid = $1")
                .bind(cid)
                .fetch_optional(&self.state.db)
                .await
                .unwrap()
        }

        async fn rows(&self) -> i64 {
            sqlx::query_scalar("SELECT count(*) FROM ids_layout")
                .fetch_one(&self.state.db)
                .await
                .unwrap()
        }

        /// The other controller's row is as it was.
        async fn assert_other_untouched(&self) {
            assert_eq!(
                self.stored(OTHER_CID).await,
                Some((
                    OTHER_TEXT.to_owned(),
                    "2026-12-01T00:00:00+00:00".to_owned()
                ))
            );
        }
    }

    async fn json_body(response: Response) -> serde_json::Value {
        assert_eq!(response.headers()["content-type"], "application/json");
        assert_eq!(response.headers()["cache-control"], "private, no-store");
        serde_json::from_str(&body_text(response).await).unwrap()
    }

    /// A layout's text with one part replaced.
    fn page_text_with(from: &str, to: &str) -> String {
        assert!(PAGE_TEXT.contains(from), "{from}");
        PAGE_TEXT.replacen(from, to, 1)
    }

    /// The account's copy as `/ids` puts it on its script tag: (state, layout, time).
    fn account_attributes(html: &str) -> (String, String, String) {
        let attribute = |name: &str| {
            let start = html.find(&format!(" {name}=\"")).unwrap() + name.len() + 3;
            let end = start + html[start..].find('"').unwrap();
            html[start..end].replace("&quot;", "\"")
        };
        (
            attribute("data-account"),
            attribute("data-account-layout"),
            attribute("data-account-time"),
        )
    }

    #[test]
    fn the_table_in_create_tables_is_the_one_the_owner_accepted() {
        assert!(sql::CREATE_TABLES.contains(STORY_SQL));
        assert_eq!(sql::CREATE_TABLES.matches("ids_layout").count(), 1);
    }

    /// AC1, AC2: a save is stored as the site's own text, and `/ids` gives it to the page
    /// with its time; a later save replaces it.
    #[tokio::test]
    async fn a_save_is_stored_and_read_back_by_the_page() {
        let site = Site::new().await;
        let cookie = site.controller().await;
        let response = site.put(Some(&cookie), PAGE_TEXT).await;
        assert_eq!(response.status(), StatusCode::OK);
        let answer = json_body(response).await;
        let (text, time) = site.stored(CID).await.unwrap();
        assert_eq!(text, PAGE_TEXT);
        assert_eq!(answer["updated_at"].as_str(), Some(time.as_str()));
        assert!(DateTime::parse_from_rfc3339(&time).is_ok(), "{time}");

        // another browser, signed in as the same controller
        let page = site
            .send(
                "GET",
                "/ids",
                Some(&site.controller().await),
                &[],
                Body::empty(),
            )
            .await;
        assert_eq!(page.status(), StatusCode::OK);
        let (state, layout, at) = account_attributes(&body_text(page).await);
        assert_eq!((state.as_str(), layout.as_str()), ("ok", PAGE_TEXT));
        assert_eq!(
            DateTime::parse_from_rfc3339(&at).unwrap(),
            DateTime::parse_from_rfc3339(&time).unwrap()
        );

        // the last save wins: one row, replaced
        let later = page_text_with(r#""weather":{"x":12"#, r#""weather":{"x":18"#);
        assert_eq!(
            site.put(Some(&cookie), later.clone()).await.status(),
            StatusCode::OK
        );
        assert_eq!(site.stored(CID).await.unwrap().0, later);
        assert_eq!(site.rows().await, 2);
        site.assert_other_untouched().await;
    }

    /// The site stores its own writing of the layout, never the text it received.
    #[tokio::test]
    async fn the_site_stores_its_own_text() {
        let site = Site::new().await;
        let cookie = site.controller().await;
        let received = r#" { "panels": { "weather": {"h":10,"w":6,"y":30,"x":12}, "charts": {"x":0,"y":60,"w":6,"h":20, "removed": false},
            "plans":{"x":10,"y":60,"w":14,"h":30}, "airports":{"x":0,"y":0,"w":12,"h":60}, "kden":{"x":12,"y":0,"w":12,"h":30} },
            "cols": 24, "v": 1 } "#;
        assert_eq!(
            site.put(Some(&cookie), received).await.status(),
            StatusCode::OK
        );
        assert_eq!(site.stored(CID).await.unwrap().0, PAGE_TEXT);
    }

    /// A page with nothing stored gets an empty copy that was read.
    #[tokio::test]
    async fn the_page_says_the_account_holds_no_layout() {
        let site = Site::new().await;
        let page = site
            .send(
                "GET",
                "/ids",
                Some(&site.controller().await),
                &[],
                Body::empty(),
            )
            .await;
        assert_eq!(page.status(), StatusCode::OK);
        assert_eq!(
            account_attributes(&body_text(page).await),
            ("ok".to_owned(), String::new(), String::new())
        );
    }

    /// AC5: without a signed-in session, or off the roster, nothing is stored or removed.
    #[tokio::test]
    async fn a_save_without_a_session_or_off_the_roster_is_refused() {
        let site = Site::new().await;
        let response = site.put(None, PAGE_TEXT).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert!(json_body(response).await["error"].is_string());
        // a controller off the roster (the session's roster status is refreshed from the database)
        sqlx::query(sql::INSERT_USER_SIMPLE)
            .bind(OFF_ROSTER_CID)
            .bind("Former")
            .bind("Controller")
            .bind(1)
            .bind("")
            .execute(&site.state.db)
            .await
            .unwrap();
        let off_roster = site
            .cookie(UserInfo {
                cid: OFF_ROSTER_CID,
                ..user(false, false)
            })
            .await;
        let response = site.put(Some(&off_roster), PAGE_TEXT).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert!(json_body(response).await["error"].is_string());
        assert_eq!(site.stored(CID).await, None);
        assert_eq!(site.stored(OFF_ROSTER_CID).await, None);

        assert_eq!(site.delete(None).await.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            site.delete(Some(&off_roster)).await.status(),
            StatusCode::FORBIDDEN
        );
        // a session that has expired or was forged: no session
        assert_eq!(
            site.put(Some("id=AAAAAAAAAAAAAAAAAAAAAA"), PAGE_TEXT)
                .await
                .status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(site.rows().await, 1);
        site.assert_other_untouched().await;
    }

    /// AC6: the controller is the session's, whatever the request names.
    #[tokio::test]
    async fn another_controllers_cid_in_the_request_changes_nothing_of_theirs() {
        let site = Site::new().await;
        let cookie = site.controller().await;
        // a CID in the body is no field of a layout
        for body in [
            PAGE_TEXT.replacen(r#"{"v":1"#, r#"{"cid":456,"v":1"#, 1),
            page_text_with(r#""kden":{"x":12"#, r#""kden":{"cid":456,"x":12"#),
            page_text_with(r#""panels":{"#, r#""panels":{"cid":456,"#),
        ] {
            let response = site.put(Some(&cookie), body.clone()).await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{body}");
        }
        assert_eq!(site.stored(CID).await, None);
        // in the address or a header: not read
        for uri in ["/ids/layout?cid=456", "/ids/layout?user=456&cid=456"] {
            let response = site
                .send(
                    "PUT",
                    uri,
                    Some(&cookie),
                    &[
                        (header::ORIGIN, SITE),
                        (header::CONTENT_TYPE, "application/json"),
                        (HeaderName::from_static("x-cid"), "456"),
                    ],
                    PAGE_TEXT,
                )
                .await;
            assert_eq!(response.status(), StatusCode::OK, "{uri}");
        }
        assert_eq!(site.stored(CID).await.unwrap().0, PAGE_TEXT);
        site.assert_other_untouched().await;
        let response = site
            .send(
                "DELETE",
                "/ids/layout?cid=456",
                Some(&cookie),
                &[(header::ORIGIN, SITE)],
                Body::empty(),
            )
            .await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert_eq!(site.stored(CID).await, None);
        site.assert_other_untouched().await;
    }

    /// AC7: a save or a reset from another site, with a valid session cookie, is refused
    /// (the site-wide check, `csrf`); the page's own passes.
    #[tokio::test]
    async fn a_save_from_another_site_is_refused() {
        let site = Site::new().await;
        let cookie = site.controller().await;
        let json = (header::CONTENT_TYPE, "application/json");
        let refused: &[&[(HeaderName, &str)]] = &[
            &[(header::ORIGIN, "https://evil.example"), json.clone()],
            // the same site, another origin: what SameSite=Lax lets through
            &[
                (header::ORIGIN, "https://training.zdvartcc.org"),
                (HeaderName::from_static("sec-fetch-site"), "same-site"),
                json.clone(),
            ],
            &[
                (header::ORIGIN, "https://evil.example"),
                (HeaderName::from_static("sec-fetch-site"), "cross-site"),
                json.clone(),
            ],
            &[(header::ORIGIN, "null"), json.clone()],
            &[(header::REFERER, "https://evil.example/page"), json.clone()],
            // neither header, with the session cookie
            std::slice::from_ref(&json),
        ];
        for headers in refused {
            let response = site
                .send("PUT", "/ids/layout", Some(&cookie), headers, PAGE_TEXT)
                .await;
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{headers:?}");
        }
        assert_eq!(site.stored(CID).await, None);

        // the page's own save passes
        assert_eq!(
            site.put(Some(&cookie), PAGE_TEXT).await.status(),
            StatusCode::OK
        );
        // a reset from another site leaves it
        let response = site
            .send(
                "DELETE",
                "/ids/layout",
                Some(&cookie),
                &[(header::ORIGIN, "https://evil.example")],
                Body::empty(),
            )
            .await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(site.stored(CID).await.unwrap().0, PAGE_TEXT);
        site.assert_other_untouched().await;
    }

    /// AC8: a body over 18 KB, one that is not JSON, or not a valid layout, is refused.
    #[tokio::test]
    async fn a_body_over_the_limit_or_not_a_valid_layout_is_refused() {
        let site = Site::new().await;
        let cookie = site.controller().await;

        // 18 KB is accepted (the same layout, padded with spaces); one byte more is not
        let padded = |length: usize| format!("{PAGE_TEXT:<length$}");
        assert_eq!(padded(MAX_BODY).len(), MAX_BODY);
        let response = site.put(Some(&cookie), padded(MAX_BODY + 1)).await;
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(site.stored(CID).await, None);
        assert_eq!(
            site.put(Some(&cookie), padded(MAX_BODY)).await.status(),
            StatusCode::OK
        );
        assert_eq!(
            site.delete(Some(&cookie)).await.status(),
            StatusCode::NO_CONTENT
        );

        // not JSON by its type: a form
        let response = site
            .send(
                "PUT",
                "/ids/layout",
                Some(&cookie),
                &[
                    (header::ORIGIN, SITE),
                    (header::CONTENT_TYPE, "application/x-www-form-urlencoded"),
                ],
                "v=1&cols=24",
            )
            .await;
        assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
        let response = site
            .send(
                "PUT",
                "/ids/layout",
                Some(&cookie),
                &[(header::ORIGIN, SITE)],
                PAGE_TEXT,
            )
            .await;
        assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

        let invalid: Vec<(&str, String)> = vec![
            ("not JSON", "{\"v\":1,".to_owned()),
            ("not an object", "[1,24]".to_owned()),
            ("empty", String::new()),
            (
                "another version",
                PAGE_TEXT.replacen(r#""v":1"#, r#""v":2"#, 1),
            ),
            (
                "other columns",
                PAGE_TEXT.replacen(r#""cols":24"#, r#""cols":12"#, 1),
            ),
            ("no panels", r#"{"v":1,"cols":24}"#.to_owned()),
            (
                "an unknown panel",
                page_text_with(
                    r#""panels":{"#,
                    r#""panels":{"radar":{"x":0,"y":0,"w":6,"h":10},"#,
                ),
            ),
            (
                "a panel twice",
                page_text_with(
                    r#""panels":{"#,
                    r#""panels":{"kden":{"x":0,"y":0,"w":24,"h":23},"#,
                ),
            ),
            (
                "a panel missing",
                page_text_with(r#","weather":{"x":12,"y":30,"w":6,"h":10}"#, ""),
            ),
            ("a place missing", page_text_with(r#""h":10}"#, "}")),
            (
                "an unknown field",
                page_text_with(r#""h":10}"#, r#""h":10,"z":1}"#),
            ),
            (
                "wider than the grid",
                page_text_with(
                    r#""kden":{"x":12,"y":0,"w":12"#,
                    r#""kden":{"x":12,"y":0,"w":13"#,
                ),
            ),
            (
                "past the right edge",
                page_text_with(r#""x":12,"y":30,"w":6"#, r#""x":19,"y":30,"w":6"#),
            ),
            (
                "no width",
                page_text_with(r#""w":6,"h":10"#, r#""w":0,"h":10"#),
            ),
            (
                "no height",
                page_text_with(r#""w":6,"h":10"#, r#""w":6,"h":0"#),
            ),
            (
                "taller than 500 rows",
                page_text_with(r#""w":6,"h":10"#, r#""w":6,"h":501"#),
            ),
            (
                "below row 2000",
                page_text_with(r#""y":30,"w":6"#, r#""y":2001,"w":6"#),
            ),
            (
                "a negative place",
                page_text_with(r#""x":12,"y":30"#, r#""x":-1,"y":30"#),
            ),
            (
                "a fraction",
                page_text_with(r#""x":12,"y":30"#, r#""x":1.5,"y":30"#),
            ),
            (
                "a whole number written as a fraction",
                page_text_with(r#""x":12,"y":30"#, r#""x":12.0,"y":30"#),
            ),
            (
                "a number as text",
                page_text_with(r#""x":12,"y":30"#, r#""x":"12","y":30"#),
            ),
            (
                "a huge number",
                page_text_with(r#""x":12,"y":30"#, r#""x":4294967296,"y":30"#),
            ),
            (
                "removed not a boolean",
                page_text_with(r#""h":10}"#, r#""h":10,"removed":"yes"}"#),
            ),
        ];
        for (what, body) in invalid {
            let response = site.put(Some(&cookie), body).await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{what}");
            assert!(json_body(response).await["error"].is_string(), "{what}");
        }
        // the grid's limits themselves are accepted
        for (what, body) in [
            (
                "row 2000",
                page_text_with(r#""y":30,"w":6"#, r#""y":2000,"w":6"#),
            ),
            (
                "500 rows",
                page_text_with(r#""w":6,"h":10"#, r#""w":6,"h":500"#),
            ),
            (
                "at the right edge",
                page_text_with(r#""x":12,"y":30,"w":6"#, r#""x":18,"y":30,"w":6"#),
            ),
            (
                "NTML, a panel since #105",
                page_text_with(
                    r#""panels":{"#,
                    r#""panels":{"ntml":{"x":0,"y":0,"w":6,"h":10},"#,
                ),
            ),
        ] {
            assert_eq!(
                site.put(Some(&cookie), body).await.status(),
                StatusCode::OK,
                "{what}"
            );
        }
        site.assert_other_untouched().await;
    }

    /// AC9: before the owner runs the SQL, `/ids` answers 200 and tells the page the account
    /// could not be read; a save or a reset answers 503, with no error page; nothing creates
    /// the table.
    #[tokio::test]
    async fn without_the_table_the_page_works_and_a_save_waits() {
        let site = Site::new().await;
        sqlx::query("DROP TABLE ids_layout")
            .execute(&site.state.db)
            .await
            .unwrap();
        let cookie = site.controller().await;
        let page = site
            .send("GET", "/ids", Some(&cookie), &[], Body::empty())
            .await;
        assert_eq!(page.status(), StatusCode::OK);
        let html = body_text(page).await;
        assert_eq!(
            account_attributes(&html),
            ("off".to_owned(), String::new(), String::new())
        );
        assert!(html.contains(r#"id="ids-airports-table""#));

        let response = site.put(Some(&cookie), PAGE_TEXT).await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(json_body(response).await["error"].is_string());
        let response = site.delete(Some(&cookie)).await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(json_body(response).await["error"].is_string());
        // the routes' other checks still come first
        assert_eq!(
            site.put(None, PAGE_TEXT).await.status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            site.put(Some(&cookie), "{}").await.status(),
            StatusCode::BAD_REQUEST
        );
        let tables: i64 =
            sqlx::query_scalar("SELECT count(*) FROM sqlite_master WHERE name = 'ids_layout'")
                .fetch_one(&site.state.db)
                .await
                .unwrap();
        assert_eq!(tables, 0);
    }

    /// AC11: "Reset to default" deletes the controller's row; the table holds the CID, the
    /// layout and a time, nothing more.
    #[tokio::test]
    async fn a_reset_deletes_the_row() {
        let site = Site::new().await;
        let cookie = site.controller().await;
        assert_eq!(
            site.put(Some(&cookie), PAGE_TEXT).await.status(),
            StatusCode::OK
        );
        assert!(site.stored(CID).await.is_some());
        let response = site.delete(Some(&cookie)).await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert_eq!(response.headers()["cache-control"], "private, no-store");
        assert_eq!(site.stored(CID).await, None);
        // again: nothing left to delete
        assert_eq!(
            site.delete(Some(&cookie)).await.status(),
            StatusCode::NO_CONTENT
        );
        site.assert_other_untouched().await;
        let page = site
            .send("GET", "/ids", Some(&cookie), &[], Body::empty())
            .await;
        assert_eq!(
            account_attributes(&body_text(page).await),
            ("ok".to_owned(), String::new(), String::new())
        );

        let columns: Vec<String> =
            sqlx::query_scalar("SELECT name FROM pragma_table_info('ids_layout')")
                .fetch_all(&site.state.db)
                .await
                .unwrap();
        assert_eq!(columns, ["id", "cid", "layout", "updated_at"]);
    }

    /// AC12: the layout is read when `/ids` loads; the poll (`/ids/data`) never reads it.
    #[tokio::test]
    async fn the_poll_reads_no_layout() {
        let site = Site::new().await;
        let cookie = site.controller().await;
        assert_eq!(
            site.put(Some(&cookie), PAGE_TEXT).await.status(),
            StatusCode::OK
        );
        let reads = || READS.with(|reads| reads.get());
        let before = reads();
        for _ in 0..3 {
            let response = site
                .send("GET", "/ids/data", Some(&cookie), &[], Body::empty())
                .await;
            assert_eq!(response.status(), StatusCode::OK);
            let data = body_text(response).await;
            assert!(!data.contains("\"panels\""), "the poll sends a layout");
        }
        assert_eq!(reads(), before);
        let page = site
            .send("GET", "/ids", Some(&cookie), &[], Body::empty())
            .await;
        assert_eq!(page.status(), StatusCode::OK);
        assert_eq!(reads(), before + 1);
    }

    /// AC14: a removed mark is kept with the layout and given to the page; the airport table
    /// cannot be marked.
    #[tokio::test]
    async fn a_removed_mark_follows_the_layout_except_on_the_airport_table() {
        let site = Site::new().await;
        let cookie = site.controller().await;
        let removed = page_text_with(
            r#""charts":{"x":0,"y":60,"w":6,"h":20}"#,
            r#""charts":{"x":0,"y":60,"w":6,"h":20,"removed":true}"#,
        );
        assert_eq!(
            site.put(Some(&cookie), removed.clone()).await.status(),
            StatusCode::OK
        );
        assert_eq!(site.stored(CID).await.unwrap().0, removed);
        let page = site
            .send(
                "GET",
                "/ids",
                Some(&site.controller().await),
                &[],
                Body::empty(),
            )
            .await;
        assert_eq!(account_attributes(&body_text(page).await).1, removed);

        for mark in [r#""removed":true"#, r#""removed":false"#] {
            let body = page_text_with(
                r#""airports":{"x":0,"y":0,"w":12,"h":60}"#,
                &format!(r#""airports":{{"x":0,"y":0,"w":12,"h":60,{mark}}}"#),
            );
            let response = site.put(Some(&cookie), body).await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{mark}");
        }
        assert_eq!(site.stored(CID).await.unwrap().0, removed);
    }

    // ---- vzdv-work#81: the controller's own named layouts, in the same document ----

    /// Five panels as the page wrote them before NTML and the weather warnings were panels,
    /// `removed` marking the panels it names.
    fn panels(removed: &[&str]) -> serde_json::Value {
        let mut panels = json!({
            "kden": {"x": 0, "y": 0, "w": 24, "h": 23},
            "airports": {"x": 0, "y": 23, "w": 24, "h": 44},
            "plans": {"x": 0, "y": 67, "w": 24, "h": 24},
            "charts": {"x": 0, "y": 91, "w": 8, "h": 14},
            "weather": {"x": 8, "y": 91, "w": 8, "h": 14},
        });
        for name in removed {
            panels[*name]["removed"] = json!(true);
        }
        panels
    }

    /// A document: the layout of `PAGE_TEXT` and the named layouts given.
    fn with_named(named: serde_json::Value) -> String {
        let mut document: serde_json::Value = serde_json::from_str(PAGE_TEXT).unwrap();
        document["layouts"] = named;
        document.to_string()
    }

    /// AC1, AC6, AC8: named layouts are kept in the same document, removed marks and all, in
    /// the order they were saved, and given to the page on any device; none, none written.
    #[tokio::test]
    async fn named_layouts_are_kept_in_the_same_document_and_read_back() {
        let site = Site::new().await;
        let cookie = site.controller().await;
        let body = with_named(json!([
            {"name": "Tower, evening", "panels": panels(&["kden", "charts"])},
            {"name": "Center, wide screen", "panels": panels(&[])},
        ]));
        let response = site.put(Some(&cookie), body.clone()).await;
        assert_eq!(response.status(), StatusCode::OK);
        let (text, _) = site.stored(CID).await.unwrap();
        let stored: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            stored,
            serde_json::from_str::<serde_json::Value>(&body).unwrap()
        );
        assert_eq!(
            stored["layouts"][0]["panels"]["kden"]["removed"],
            json!(true)
        );
        assert!(
            stored["layouts"][1]["panels"]["kden"]
                .get("removed")
                .is_none()
        );
        // the panels first, then the named layouts, as the page writes them
        assert!(
            text.starts_with(&PAGE_TEXT[..PAGE_TEXT.len() - 1]),
            "{text}"
        );

        let page = site
            .send(
                "GET",
                "/ids",
                Some(&site.controller().await),
                &[],
                Body::empty(),
            )
            .await;
        assert_eq!(account_attributes(&body_text(page).await).1, text);

        // the last one deleted: the document is the layout alone again
        assert_eq!(
            site.put(Some(&cookie), with_named(json!([])))
                .await
                .status(),
            StatusCode::OK
        );
        assert_eq!(site.stored(CID).await.unwrap().0, PAGE_TEXT);
        site.assert_other_untouched().await;
    }

    /// #108: the weather warnings are a seventh panel, removed, pinned or in the grid, in the
    /// layout and in a named one, and written first; a layout from before, without them, is kept
    /// as it is; a panel of another name is refused as before.
    #[tokio::test]
    async fn the_weather_warnings_are_a_panel_and_a_layout_without_them_is_kept() {
        let site = Site::new().await;
        let cookie = site.controller().await;
        let with = |name: &str, entry: serde_json::Value| {
            let mut document: serde_json::Value = serde_json::from_str(PAGE_TEXT).unwrap();
            document["panels"][name] = entry;
            document
        };
        for entry in [
            json!({"x": 0, "y": 0, "w": 24, "h": 12}),
            json!({"x": 0, "y": 90, "w": 6, "h": 6, "removed": true}),
            json!({"x": 0, "y": 0, "w": 24, "h": 12, "dock": "left", "i": 0}),
        ] {
            let mut document = with("warnings", entry.clone());
            document["layouts"] = json!([{"name": "Mine", "panels": document["panels"].clone()}, {"name": "Before", "panels": panels(&[])}]);
            let response = site.put(Some(&cookie), document.to_string()).await;
            assert_eq!(response.status(), StatusCode::OK, "{entry}");
            let text = site.stored(CID).await.unwrap().0;
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&text).unwrap(),
                document
            );
            assert!(
                text.starts_with(r#"{"v":1,"cols":24,"panels":{"warnings":{"#),
                "{text}"
            );
        }
        // without them, as it came
        assert_eq!(
            site.put(Some(&cookie), PAGE_TEXT).await.status(),
            StatusCode::OK
        );
        assert_eq!(site.stored(CID).await.unwrap().0, PAGE_TEXT);
        // checked like any panel, once, and by this name only
        let place = json!({"x": 0, "y": 0, "w": 24, "h": 12});
        let twice = PAGE_TEXT.replace(
            r#""panels":{"#,
            &format!(r#""panels":{{"warnings":{place},"warnings":{place},"#),
        );
        for (what, body) in [
            (
                "outside the grid",
                with("warnings", json!({"x": 1, "y": 0, "w": 24, "h": 12})).to_string(),
            ),
            (
                "in a dock without a place",
                with(
                    "warnings",
                    json!({"x": 0, "y": 0, "w": 24, "h": 12, "dock": "top"}),
                )
                .to_string(),
            ),
            ("twice", twice),
            ("another name", with("warning", place.clone()).to_string()),
            (
                "another name",
                with("weather_warnings", place.clone()).to_string(),
            ),
        ] {
            let status = site.put(Some(&cookie), body).await.status();
            assert!(status.is_client_error(), "{what}: {status}");
        }
        assert_eq!(site.stored(CID).await.unwrap().0, PAGE_TEXT);
        site.assert_other_untouched().await;
    }

    /// AC4: a name that is blank, longer than 40 characters, holds a control character or is
    /// used twice is refused, and nothing is stored; 40 characters of any kind are fine.
    #[tokio::test]
    async fn a_name_is_refused_when_blank_too_long_used_twice_or_with_a_control_character() {
        let site = Site::new().await;
        let cookie = site.controller().await;
        assert_eq!(
            site.put(Some(&cookie), PAGE_TEXT).await.status(),
            StatusCode::OK
        );
        let one = |name: &str| with_named(json!([{"name": name, "panels": panels(&[])}]));
        for name in [
            "",
            "   ",
            "\u{a0}\t",
            &"a".repeat(41),
            &"\u{1F6EB}".repeat(41),
            "Tower\tnight",
            "Tower\n",
            "\u{7f}",
            "\u{85}x",
        ] {
            let response = site.put(Some(&cookie), one(name)).await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{name:?}");
            assert_eq!(site.stored(CID).await.unwrap().0, PAGE_TEXT, "{name:?}");
        }
        let twice = with_named(json!([
            {"name": "Tower", "panels": panels(&[])},
            {"name": "Tower", "panels": panels(&["plans"])},
        ]));
        assert_eq!(
            site.put(Some(&cookie), twice).await.status(),
            StatusCode::BAD_REQUEST
        );
        // a name that is not a string, a named layout without panels or with a field more
        for named in [
            json!([{"name": 5, "panels": panels(&[])}]),
            json!([{"name": "Tower"}]),
            json!([{"name": "Tower", "panels": panels(&[]), "at": 1}]),
            json!({"Tower": panels(&[])}),
        ] {
            let response = site.put(Some(&cookie), with_named(named.clone())).await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{named}");
        }
        assert_eq!(site.stored(CID).await.unwrap().0, PAGE_TEXT);

        // 40 characters, four bytes each; and names the page tells apart only by case
        for name in [
            "a".repeat(40),
            "\u{1F6EB}".repeat(40),
            "Tower <b>&amp; \"night\" 'é'".to_owned(),
        ] {
            let response = site.put(Some(&cookie), one(&name)).await;
            assert_eq!(response.status(), StatusCode::OK, "{name:?}");
        }
        let cases = with_named(json!([
            {"name": "Tower", "panels": panels(&[])},
            {"name": "tower", "panels": panels(&[])},
        ]));
        assert_eq!(
            site.put(Some(&cookie), cases).await.status(),
            StatusCode::OK
        );
    }

    /// A named layout's panels are checked as the layout's are.
    #[tokio::test]
    async fn a_named_layouts_panels_are_checked_like_the_layouts() {
        let site = Site::new().await;
        let cookie = site.controller().await;
        let mut outside = panels(&[]);
        outside["weather"]["x"] = json!(20);
        let mut airports_removed = panels(&[]);
        airports_removed["airports"]["removed"] = json!(true);
        let mut no_edge = panels(&[]);
        no_edge["ntml"] = json!({"x": 0, "y": 0, "w": 6, "h": 12, "dock": "middle", "i": 0});
        let mut twice = panels(&[]);
        twice["charts"]["dock"] = json!("left");
        twice["charts"]["i"] = json!(0);
        twice["weather"]["dock"] = json!("left");
        twice["weather"]["i"] = json!(0);
        let mut missing = panels(&[]);
        missing.as_object_mut().unwrap().remove("plans");
        for panels in [outside, airports_removed, no_edge, twice, missing] {
            let body = with_named(json!([{"name": "Tower", "panels": panels}]));
            assert_eq!(
                site.put(Some(&cookie), body).await.status(),
                StatusCode::BAD_REQUEST
            );
        }
        assert!(site.stored(CID).await.is_none());
    }

    /// AC5: at most ten named layouts.
    #[tokio::test]
    async fn an_eleventh_named_layout_is_refused() {
        let site = Site::new().await;
        let cookie = site.controller().await;
        let named = |n: usize| {
            with_named(serde_json::Value::Array(
                (1..=n)
                    .map(|i| json!({"name": format!("Layout {i}"), "panels": panels(&[])}))
                    .collect(),
            ))
        };
        assert_eq!(
            site.put(Some(&cookie), named(10)).await.status(),
            StatusCode::OK
        );
        let ten = site.stored(CID).await.unwrap().0;
        let response = site.put(Some(&cookie), named(11)).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(
            json_body(response).await["error"]
                .as_str()
                .unwrap()
                .contains("more than 10")
        );
        assert_eq!(site.stored(CID).await.unwrap().0, ten);
    }

    /// AC6 (#81): the largest document the check allows (ten named layouts with 40 four-byte
    /// characters each, every removable panel removed, the largest numbers) is well within the
    /// 18 KB a save may have; with #105 every panel is also pinned, NTML too, and each layout
    /// sets the four docks' sizes; with #106 each also holds four airport widgets, pinned.
    #[tokio::test]
    async fn the_largest_document_fits_the_limit() {
        let site = Site::new().await;
        let cookie = site.controller().await;
        let largest = || {
            let mut panels = panels(&["kden", "plans", "charts", "weather"]);
            for (i, name) in [
                "warnings", "kden", "airports", "plans", "charts", "weather", "ntml",
            ]
            .into_iter()
            .enumerate()
            {
                panels[name] = json!({"x": 0, "y": MAX_Y, "w": GRID_COLUMNS, "h": MAX_H});
                if name != "airports" {
                    panels[name]["removed"] = json!(true);
                }
                panels[name]["dock"] = json!("bottom");
                panels[name]["i"] = json!(MAX_DOCK_INDEX as usize - i);
            }
            // #106: four airport widgets, pinned too
            for (i, icao) in ["KAPA", "KASE", "KBJC", "KCFO"].into_iter().enumerate() {
                panels[format!("airport:{icao}")] = json!({"x": 0, "y": MAX_Y, "w": GRID_COLUMNS, "h": MAX_H, "dock": "top", "i": MAX_DOCK_INDEX as usize - i});
            }
            panels
        };
        let docks = json!({"left": {"size": 640}, "right": {"size": 640}, "top": {"size": 24}, "bottom": {"size": 24}});
        let mut document = json!({"v": 1, "cols": 24, "panels": largest(), "docks": docks});
        document["layouts"] = serde_json::Value::Array(
            (0..10)
                .map(|i| json!({"name": format!("{}{}", "\u{1F6EB}".repeat(39), char::from(b'0' + i)), "panels": largest(), "docks": docks}))
                .collect(),
        );
        let text = document.to_string();
        assert_eq!(text.len(), 11685);
        assert!(text.len() < MAX_BODY * 2 / 3);
        assert_eq!(
            site.put(Some(&cookie), text.clone()).await.status(),
            StatusCode::OK
        );
        assert_eq!(site.stored(CID).await.unwrap().0.len(), text.len());
    }

    /// AC4: a name is only ever text: the page gets it escaped, inside an attribute.
    #[tokio::test]
    async fn markup_in_a_name_reaches_the_page_as_text() {
        let site = Site::new().await;
        let cookie = site.controller().await;
        let name = r#"<img src=x onerror=alert(1)>&<b>"'</b>"#;
        assert_eq!(name.chars().count(), 38);
        let body = with_named(json!([{"name": name, "panels": panels(&[])}]));
        assert_eq!(site.put(Some(&cookie), body).await.status(), StatusCode::OK);
        let page = site
            .send("GET", "/ids", Some(&cookie), &[], Body::empty())
            .await;
        let html = body_text(page).await;
        assert!(
            !html.contains("<img src=x"),
            "the name's markup is in the page"
        );
        assert!(!html.contains("<b>\"'"), "the name's markup is in the page");
        assert!(
            html.contains("&lt;img src=x onerror="),
            "the name is not in the page"
        );
        let layout = account_attributes(&html).1;
        let unescaped = layout
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&")
            .replace("&#x27;", "'")
            .replace("&#x2f;", "/");
        let document: serde_json::Value = serde_json::from_str(&unescaped).unwrap();
        assert_eq!(document["layouts"][0]["name"], json!(name));
    }

    // ---- vzdv-work#105: docks on the four edges, and NTML a panel ----

    /// A layout with docks as the page writes it (`layoutText`): NTML in the grid, the charts and
    /// weather lookups stacked on the left edge, KDEN's tables on the top edge, the airport table
    /// on the bottom edge, the left dock 540 px wide and the top one 16 rows tall.
    const DOCKED_TEXT: &str = r#"{"v":1,"cols":24,"panels":{"kden":{"x":0,"y":0,"w":24,"h":23,"dock":"top","i":0},"airports":{"x":0,"y":0,"w":16,"h":44,"dock":"bottom","i":0},"plans":{"x":0,"y":44,"w":24,"h":24},"charts":{"x":0,"y":68,"w":8,"h":14,"dock":"left","i":1},"weather":{"x":8,"y":68,"w":8,"h":14,"removed":true,"dock":"left","i":0},"ntml":{"x":16,"y":0,"w":8,"h":30}},"docks":{"left":{"size":540},"top":{"size":16}}}"#;

    /// AC10: a layout with docks is stored in the same document, as the page wrote it, and the
    /// page gets it back on another device; a named layout keeps its docks too.
    #[tokio::test]
    async fn a_layout_with_docks_is_kept_and_read_back() {
        let site = Site::new().await;
        let cookie = site.controller().await;
        assert_eq!(
            site.put(Some(&cookie), DOCKED_TEXT).await.status(),
            StatusCode::OK
        );
        assert_eq!(site.stored(CID).await.unwrap().0, DOCKED_TEXT);
        // another device: another session of the same controller
        let page = site
            .send(
                "GET",
                "/ids",
                Some(&site.controller().await),
                &[],
                Body::empty(),
            )
            .await;
        assert_eq!(account_attributes(&body_text(page).await).1, DOCKED_TEXT);

        let docked: serde_json::Value = serde_json::from_str(DOCKED_TEXT).unwrap();
        let mut document = docked.clone();
        document["layouts"] =
            json!([{"name": "Tower", "panels": docked["panels"], "docks": docked["docks"]}]);
        let text = document.to_string();
        assert_eq!(
            site.put(Some(&cookie), text.clone()).await.status(),
            StatusCode::OK
        );
        let stored: serde_json::Value =
            serde_json::from_str(&site.stored(CID).await.unwrap().0).unwrap();
        assert_eq!(stored, document);
        site.assert_other_untouched().await;
    }

    /// AC10: a dock that is not one of the four edges is refused (400), as is a pinned panel
    /// without its place in the dock, a place twice, and a dock's size outside the design's
    /// limits; the limits themselves are kept.
    #[tokio::test]
    async fn a_dock_that_is_not_an_edge_is_refused() {
        let site = Site::new().await;
        let cookie = site.controller().await;
        let charts = r#""charts":{"x":0,"y":68,"w":8,"h":14,"dock":"left","i":1}"#;
        let with_charts = |to: &str| DOCKED_TEXT.replacen(charts, to, 1);
        let docks = r#""docks":{"left":{"size":540},"top":{"size":16}}"#;
        let with_docks = |to: &str| DOCKED_TEXT.replacen(docks, to, 1);
        let refused: Vec<(&str, String)> = vec![
            (
                "the middle",
                with_charts(r#""charts":{"x":0,"y":68,"w":8,"h":14,"dock":"middle","i":1}"#),
            ),
            (
                "an edge's name in capitals",
                with_charts(r#""charts":{"x":0,"y":68,"w":8,"h":14,"dock":"Left","i":1}"#),
            ),
            (
                "a number for a dock",
                with_charts(r#""charts":{"x":0,"y":68,"w":8,"h":14,"dock":1,"i":1}"#),
            ),
            (
                "a dock without its place",
                with_charts(r#""charts":{"x":0,"y":68,"w":8,"h":14,"dock":"left"}"#),
            ),
            (
                "a place without a dock",
                with_charts(r#""charts":{"x":0,"y":68,"w":8,"h":14,"i":1}"#),
            ),
            (
                "past the sixteenth place",
                with_charts(r#""charts":{"x":0,"y":68,"w":8,"h":14,"dock":"left","i":16}"#),
            ),
            (
                "a place another panel has",
                with_charts(r#""charts":{"x":0,"y":68,"w":8,"h":14,"dock":"left","i":0}"#),
            ),
            (
                "a pinned panel outside the grid",
                with_charts(r#""charts":{"x":20,"y":68,"w":8,"h":14,"dock":"left","i":1}"#),
            ),
            (
                "an unknown dock's size",
                with_docks(r#""docks":{"middle":{"size":540}}"#),
            ),
            (
                "a side dock too narrow",
                with_docks(r#""docks":{"left":{"size":279}}"#),
            ),
            (
                "a side dock too wide",
                with_docks(r#""docks":{"right":{"size":641}}"#),
            ),
            (
                "a top dock too low",
                with_docks(r#""docks":{"top":{"size":5}}"#),
            ),
            (
                "a bottom dock too tall",
                with_docks(r#""docks":{"bottom":{"size":25}}"#),
            ),
            (
                "a size as a fraction",
                with_docks(r#""docks":{"left":{"size":420.5}}"#),
            ),
            (
                "a dock without a size",
                with_docks(r#""docks":{"left":{}}"#),
            ),
            (
                "a dock with another field",
                with_docks(r#""docks":{"left":{"size":420,"folded":true}}"#),
            ),
            ("docks as a list", with_docks(r#""docks":["left"]"#)),
            (
                "the airport table removed in a dock",
                DOCKED_TEXT.replacen(
                    r#""dock":"bottom","i":0}"#,
                    r#""dock":"bottom","i":0,"removed":true}"#,
                    1,
                ),
            ),
        ];
        for (what, body) in refused {
            let response = site.put(Some(&cookie), body).await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{what}");
            assert!(json_body(response).await["error"].is_string(), "{what}");
            assert!(site.stored(CID).await.is_none(), "{what}");
        }
        for (what, body) in [
            (
                "the narrowest side dock",
                with_docks(r#""docks":{"left":{"size":280}}"#),
            ),
            (
                "the widest side dock",
                with_docks(r#""docks":{"right":{"size":640}}"#),
            ),
            (
                "the lowest top dock",
                with_docks(r#""docks":{"top":{"size":6}}"#),
            ),
            (
                "the tallest bottom dock",
                with_docks(r#""docks":{"bottom":{"size":24}}"#),
            ),
            ("no docks named", with_docks(r#""docks":{}"#)),
            (
                "the sixteenth place",
                with_charts(r#""charts":{"x":0,"y":68,"w":8,"h":14,"dock":"left","i":15}"#),
            ),
        ] {
            assert_eq!(
                site.put(Some(&cookie), body).await.status(),
                StatusCode::OK,
                "{what}"
            );
        }
        site.assert_other_untouched().await;
    }

    /// #80: the presets file, as the design draws it (in grid units), in the order the menu lists
    /// it, each a layout the server's own check keeps; #105: NTML pinned right in each; #108: the
    /// weather warnings at the top of each, the design's rows 12 further down.
    #[test]
    fn the_presets_are_the_designs_three_and_each_passes_the_check() {
        let file: serde_json::Value = serde_json::from_str(PRESETS).unwrap();
        let presets = file["layouts"].as_array().unwrap();
        let drawn = [
            (
                "Default",
                [
                    ("warnings", [0, 0, 24, 12]),
                    ("kden", [0, 12, 24, 23]),
                    ("airports", [0, 35, 24, 44]),
                    ("plans", [0, 79, 24, 24]),
                    ("charts", [0, 103, 8, 14]),
                    ("weather", [8, 103, 8, 14]),
                ],
            ),
            (
                "KDEN focus",
                [
                    ("warnings", [0, 0, 24, 12]),
                    ("kden", [0, 12, 12, 23]),
                    ("airports", [0, 35, 12, 20]),
                    ("plans", [12, 12, 12, 55]),
                    ("charts", [0, 55, 6, 12]),
                    ("weather", [6, 55, 6, 12]),
                ],
            ),
            (
                "Center",
                [
                    ("warnings", [0, 0, 24, 12]),
                    ("kden", [0, 64, 24, 23]),
                    ("airports", [0, 12, 24, 26]),
                    ("plans", [0, 38, 15, 26]),
                    ("charts", [15, 47, 9, 17]),
                    ("weather", [15, 38, 9, 9]),
                ],
            ),
        ];
        assert_eq!(presets.len(), drawn.len());
        for (preset, (name, places)) in presets.iter().zip(drawn) {
            assert_eq!(preset["name"], json!(name));
            // the same check as a controller's save: the server would keep it as it is
            let layout: Layout = serde_json::from_value(preset["layout"].clone()).unwrap();
            assert_eq!(layout.problem(&shipped_ids()), None, "{name}");
            let mut expected = serde_json::Map::new();
            for (panel, [x, y, w, h]) in places {
                expected.insert(panel.into(), json!({"x": x, "y": y, "w": w, "h": h}));
            }
            // #105: each pins NTML on the right edge, first, with its place in the grid
            expected.insert(
                "ntml".into(),
                json!({"x": 16, "y": 0, "w": 8, "h": 30, "dock": "right", "i": 0}),
            );
            assert_eq!(
                serde_json::to_value(&layout).unwrap(),
                json!({"v": 1, "cols": 24, "panels": expected}),
                "{name}"
            );
        }
        // the file holds the layouts and a note for whoever changes it, nothing else
        let keys: Vec<&String> = file.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["about", "layouts"]);
    }

    /// #80: the page gets the presets file in its script tag, escaped as an attribute.
    #[tokio::test]
    async fn the_page_carries_the_presets_file() {
        let site = Site::new().await;
        let cookie = site.controller().await;
        let page = site
            .send("GET", "/ids", Some(&cookie), &[], Body::empty())
            .await;
        let html = body_text(page).await;
        let start = html.find(" data-layout-presets=\"").unwrap() + 22;
        let end = start + html[start..].find('"').unwrap();
        let unescaped = html[start..end]
            .replace("&quot;", "\"")
            .replace("&#x27;", "'")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&#x2f;", "/")
            .replace("&amp;", "&");
        assert_eq!(unescaped, PRESETS);
    }

    /// The airports of `ids.json` as the repo ships it.
    fn shipped_ids() -> ConfigIDS {
        serde_json::from_str(include_str!("../../../ids.json")).unwrap()
    }

    /// `PAGE_TEXT` with airport widgets after its panels, each `(identifier, place)`.
    fn with_widgets(widgets: &[(&str, &str)]) -> String {
        let entries: String = widgets
            .iter()
            .map(|(icao, place)| format!(r#","airport:{icao}":{place}"#))
            .collect();
        page_text_with(
            r#""weather":{"x":12,"y":30,"w":6,"h":10}"#,
            &format!(r#""weather":{{"x":12,"y":30,"w":6,"h":10}}{entries}"#),
        )
    }

    /// vzdv-work#106 AC5: airport widgets are panels of the layout, `airport:` and the airport's
    /// identifier, in a grid place or pinned; they are kept as the page wrote them, after the
    /// six panels, and the page gets them back (a reload, another device).
    #[tokio::test]
    async fn airport_widgets_are_kept_and_read_back() {
        let site = Site::new().await;
        let cookie = site.controller().await;
        let text = with_widgets(&[
            ("KASE", r#"{"x":0,"y":91,"w":8,"h":24}"#),
            ("KEGE", r#"{"x":8,"y":91,"w":8,"h":24,"dock":"left","i":0}"#),
            ("KDEN", r#"{"x":16,"y":91,"w":6,"h":8}"#),
            ("KAPA", r#"{"x":0,"y":115,"w":8,"h":24}"#),
        ]);
        assert_eq!(
            site.put(Some(&cookie), text.clone()).await.status(),
            StatusCode::OK
        );
        assert_eq!(site.stored(CID).await.unwrap().0, text);
        let page = site
            .send("GET", "/ids", Some(&cookie), &[], Body::empty())
            .await;
        let (state, layout, _) = account_attributes(&body_text(page).await);
        assert_eq!(state, "ok");
        assert_eq!(layout, text);
        // in a named layout too (#81: the same document)
        let named = with_named(json!([{"name": "Approach", "panels": {
            "kden": {"x": 0, "y": 0, "w": 24, "h": 23},
            "airports": {"x": 0, "y": 23, "w": 24, "h": 44},
            "plans": {"x": 0, "y": 67, "w": 24, "h": 24},
            "charts": {"x": 0, "y": 91, "w": 8, "h": 14},
            "weather": {"x": 8, "y": 91, "w": 8, "h": 14},
            "airport:KASE": {"x": 0, "y": 105, "w": 8, "h": 24, "dock": "left", "i": 0},
        }}]));
        assert_eq!(
            site.put(Some(&cookie), named.clone()).await.status(),
            StatusCode::OK
        );
        let stored: serde_json::Value =
            serde_json::from_str(&site.stored(CID).await.unwrap().0).unwrap();
        assert_eq!(
            stored,
            serde_json::from_str::<serde_json::Value>(&named).unwrap()
        );
        assert!(
            site.stored(CID)
                .await
                .unwrap()
                .0
                .contains(r#""airport:KASE":{"x":0,"y":105"#)
        );
        site.assert_other_untouched().await;
    }

    /// vzdv-work#106 AC4, AC5: a widget is refused (400) for an airport a widget may not show
    /// (one without a procedure, one not in the IDS at all, a wrong case), a fifth, a widget
    /// twice, or a widget marked removed (a removed widget leaves the layout); in a named layout
    /// too. Nothing is stored.
    #[tokio::test]
    async fn a_widget_for_an_airport_not_on_the_list_is_refused() {
        let site = Site::new().await;
        let cookie = site.controller().await;
        let place = r#"{"x":0,"y":91,"w":8,"h":24}"#;
        let five: Vec<(&str, &str)> = ["KAPA", "KASE", "KBJC", "KCFO", "KCOS"]
            .into_iter()
            .map(|icao| (icao, place))
            .collect();
        let invalid: Vec<(&str, String)> = vec![
            (
                "an airport without a procedure",
                with_widgets(&[("KRIL", place)]),
            ),
            (
                "an airport not in the IDS",
                with_widgets(&[("KXYZ", place)]),
            ),
            ("a lower-case identifier", with_widgets(&[("kase", place)])),
            ("no identifier", with_widgets(&[("", place)])),
            ("markup", with_widgets(&[("<b>", place)])),
            ("a fifth", with_widgets(&five)),
            (
                "a widget twice",
                with_widgets(&[("KASE", place), ("KASE", place)]),
            ),
            (
                "a widget marked removed",
                with_widgets(&[("KASE", r#"{"x":0,"y":91,"w":8,"h":24,"removed":true}"#)]),
            ),
            (
                "a widget outside the grid",
                with_widgets(&[("KASE", r#"{"x":20,"y":91,"w":8,"h":24}"#)]),
            ),
            (
                "a widget at another panel's place in a dock",
                with_widgets(&[
                    ("KASE", r#"{"x":0,"y":91,"w":8,"h":24,"dock":"left","i":0}"#),
                    ("KEGE", r#"{"x":0,"y":91,"w":8,"h":24,"dock":"left","i":0}"#),
                ]),
            ),
            (
                "in a named layout",
                with_named(json!([{"name": "Approach", "panels": {
                    "kden": {"x": 0, "y": 0, "w": 24, "h": 23},
                    "airports": {"x": 0, "y": 23, "w": 24, "h": 44},
                    "plans": {"x": 0, "y": 67, "w": 24, "h": 24},
                    "charts": {"x": 0, "y": 91, "w": 8, "h": 14},
                    "weather": {"x": 8, "y": 91, "w": 8, "h": 14},
                    "airport:KRIL": {"x": 0, "y": 105, "w": 8, "h": 24},
                }}])),
            ),
        ];
        for (what, body) in invalid {
            let response = site.put(Some(&cookie), body).await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{what}");
            let error = json_body(response).await["error"]
                .as_str()
                .unwrap()
                .to_owned();
            assert!(!error.contains('<'), "{what}: {error}");
            assert_eq!(site.stored(CID).await, None, "{what}");
        }
        // four, the limit, are kept
        assert_eq!(
            site.put(Some(&cookie), with_widgets(&five[..4]))
                .await
                .status(),
            StatusCode::OK
        );
        site.assert_other_untouched().await;
    }

    /// vzdv-work#106 AC6 (the decision record's Decision 4, option A): a poll runs the same
    /// statements with no widget, one, two or four, through the site's whole router: the
    /// session's and the roster's, and none for the airports' details, which come from the
    /// snapshot in memory; the answers say which airports they carry.
    #[tokio::test]
    async fn a_poll_runs_the_same_statements_with_any_number_of_widgets() {
        let (db, tag) = counted_pool().await;
        let site = Site::with_db(db).await;
        let cookie = site.controller().await;
        // the first poll builds the snapshot; the polls measured find it fresh, as a page's
        // polls do between the rebuilds (once a minute, by the site's own task)
        let warm = site
            .send("GET", "/ids/data", Some(&cookie), &[], Body::empty())
            .await;
        assert_eq!(warm.status(), StatusCode::OK);
        // a statement as sqlx logs it, without its counts and time
        let plain = |statement: &String| {
            statement
                .split(" rows_affected=")
                .next()
                .unwrap()
                .to_owned()
        };
        let mut runs = Vec::new();
        for (path, airports) in [
            ("/ids/data", 0),
            ("/ids/data?airports=KASE", 1),
            ("/ids/data?airports=KASE,KEGE", 2),
            ("/ids/data?airports=KDEN,KASE,KEGE,KAPA", 4),
            ("/ids/data", 0),
        ] {
            let before = statements(&tag).len();
            let response = site
                .send("GET", path, Some(&cookie), &[], Body::empty())
                .await;
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            let data: serde_json::Value = serde_json::from_str(&body_text(response).await).unwrap();
            let carried = data
                .get("airports")
                .map_or(0, |airports| airports.as_object().unwrap().len());
            assert_eq!(carried, airports, "{path}");
            let run: Vec<String> = statements(&tag)[before..].iter().map(plain).collect();
            runs.push((path, run));
        }
        let (_, first) = &runs[0];
        assert_eq!(first.len(), 2, "the session's and the roster's: {first:#?}");
        for (path, run) in &runs {
            assert_eq!(run, first, "{path}");
        }
    }
}
