//! Weather warnings for the IDS: the Aviation Weather Center's SIGMETs,
//! convective SIGMETs and center weather advisories (CWAs) whose area lies
//! inside ZDV, touches it, or comes within `[ids] weather_warnings_within_nm`
//! of it (in `vzdv.toml`; 20 nm when left out, [`DEFAULT_WEATHER_WARNINGS_WITHIN_NM`]),
//! at any altitude. The distance is the shortest great-circle distance
//! between the area and ZDV's boundary, counted up to and including the
//! key's value.
//!
//! A background task, [`refresh_weather_warnings`], reads the AWC's
//! `airsigmet` and `cwa` endpoints when the site starts and every
//! [`READ_INTERVAL`] after, through the shared HTTP client. A page request
//! never reads the source: `/ids` and `/ids/data` build their list from what
//! the task stored, with [`WeatherWarnings::list`]. The words the panel shows
//! ([`Words`], [`message`]) are made here, once, for both.
//!
//! Each endpoint is read on its own. While one can't be read, the warnings of
//! its last good read are still handed out, marked stale, for up to
//! [`MAX_STALE`]; after that it has none until it answers again. Each item of
//! an answer is read on its own too: one that is damaged or of an unknown
//! shape is left out with a warning in the log, and the others are kept. An
//! endpoint with nothing in effect answers 204 and no body: a good read with
//! no warnings.
//!
//! The source asks for at most 100 requests a minute and a custom user agent
//! (the shared client has one); see <https://aviationweather.gov/data/api/>.

use crate::{flights::ZDV_POLYGON, shared::AppState};
use chrono::{DateTime, TimeDelta, Utc};
use geo::{
    Closest, Coord, Distance, Haversine, HaversineClosestPoint, Intersects, Line, LineString,
    Point, Polygon,
};
use log::{debug, info, warn};
use reqwest::StatusCode;
use serde::Serialize;
use serde_json::{Map, Value};
use std::{
    collections::HashMap,
    error::Error as _,
    sync::{Arc, PoisonError, RwLock},
    time::Duration,
};
use tokio::time::MissedTickBehavior;
use vzdv::{GENERAL_HTTP_CLIENT, config::DEFAULT_WEATHER_WARNINGS_WITHIN_NM};

/// Meters in a nautical mile.
pub const METERS_PER_NM: f64 = 1852.0;
/// How often each endpoint is read.
pub const READ_INTERVAL: Duration = Duration::from_secs(5 * 60);
/// Longest wait for one endpoint's answer, body included. It replaces the
/// shared client's own limit for these requests.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// How long an endpoint's last good read is still handed out, marked stale,
/// while the endpoint can't be read.
pub const MAX_STALE: Duration = Duration::from_secs(30 * 60);
/// The Aviation Weather Center's data API, which has both endpoints.
pub const DEFAULT_SOURCE: &str = "https://aviationweather.gov/api/data";

/// What a warning is. The list hands them out in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    ConvectiveSigmet,
    Sigmet,
    Cwa,
}

/// Where a warning is, in degrees (x longitude, y latitude). The source gives
/// an area as a ring of points; a convective SIGMET can also be a line or a
/// single cell, which are measured the same way.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Area {
    Point(Point),
    Line(Line),
    Polygon(Polygon),
}

impl Area {
    /// The area these points draw: one point, a line between two, or a
    /// polygon through three or more, closed if the source left it open.
    fn from_coords(mut coords: Vec<Coord>) -> Result<Self, String> {
        coords.dedup();
        if coords.len() > 1 && coords.first() == coords.last() {
            coords.pop();
        }
        match coords[..] {
            [] => Err("it has no coordinates".to_string()),
            [point] => Ok(Self::Point(point.into())),
            [start, end] => Ok(Self::Line(Line::new(start, end))),
            _ => Ok(Self::Polygon(Polygon::new(
                LineString::new(coords),
                Vec::new(),
            ))),
        }
    }

    fn vertices(&self) -> Vec<Point> {
        match self {
            Self::Point(point) => vec![*point],
            Self::Line(line) => vec![line.start_point(), line.end_point()],
            Self::Polygon(polygon) => polygon.exterior().points().collect(),
        }
    }

    /// Whether it overlaps ZDV, touches its boundary or lies inside it, or
    /// holds all of it.
    fn intersects_zdv(&self) -> bool {
        match self {
            Self::Point(point) => ZDV_POLYGON.intersects(point),
            Self::Line(line) => ZDV_POLYGON.intersects(line),
            Self::Polygon(polygon) => ZDV_POLYGON.intersects(polygon),
        }
    }

    /// The great-circle distance, in meters, from `point` to the area's
    /// boundary (to the point itself, for a single cell).
    fn distance_from(&self, point: Point) -> f64 {
        match self {
            Self::Point(cell) => Haversine::distance(point, *cell),
            Self::Line(line) => distance_to_line(point, *line),
            Self::Polygon(polygon) => distance_to_ring(point, polygon.exterior()),
        }
    }
}

/// The great-circle distance, in meters, from `point` to the great-circle arc
/// `line`, ends included.
fn distance_to_line(point: Point, line: Line) -> f64 {
    let ends = Haversine::distance(point, line.start_point())
        .min(Haversine::distance(point, line.end_point()));
    match line.haversine_closest_point(&point) {
        Closest::Intersection(_) => 0.0,
        // `min` keeps the ends if rounding ever makes the projection NaN
        Closest::SinglePoint(closest) => ends.min(Haversine::distance(point, closest)),
        Closest::Indeterminate => ends,
    }
}

/// The great-circle distance, in meters, from `point` to the nearest edge of
/// `ring`.
fn distance_to_ring(point: Point, ring: &LineString) -> f64 {
    ring.lines()
        .map(|line| distance_to_line(point, line))
        .fold(f64::INFINITY, f64::min)
}

/// The shortest great-circle distance, in meters, between `area` and ZDV's
/// boundary: 0 when the area overlaps ZDV, lies inside it or holds it.
///
/// Otherwise the two don't cross, and the shortest distance between them is
/// from a vertex of one to an edge of the other: the least of those, both
/// ways.
pub(crate) fn distance_to_zdv(area: &Area) -> f64 {
    if area.intersects_zdv() {
        return 0.0;
    }
    let zdv = ZDV_POLYGON.exterior();
    let from_area = area
        .vertices()
        .into_iter()
        .map(|vertex| distance_to_ring(vertex, zdv))
        .fold(f64::INFINITY, f64::min);
    let from_zdv = zdv
        .points()
        .map(|vertex| area.distance_from(vertex))
        .fold(f64::INFINITY, f64::min);
    from_area.min(from_zdv)
}

/// How a warning that counts lies to ZDV.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum NearZdv {
    /// Its area overlaps ZDV, lies inside it or holds it.
    Touches,
    /// Its area is outside ZDV, at most `[ids] weather_warnings_within_nm`
    /// from it.
    Near,
}

/// Whether `warning` counts for ZDV, and how: it touches ZDV, or its area is
/// at most `within_nm` nautical miles outside it (`[ids]
/// weather_warnings_within_nm`). Only its area is measured: its altitudes
/// play no part.
pub(crate) fn near_zdv(warning: &Warning, within_nm: u32) -> Option<NearZdv> {
    let meters = distance_to_zdv(&warning.area);
    if meters <= 0.0 {
        Some(NearZdv::Touches)
    } else if meters <= f64::from(within_nm) * METERS_PER_NM {
        Some(NearZdv::Near)
    } else {
        None
    }
}

/// One SIGMET, convective SIGMET or CWA, as `/ids/data` hands it out (without
/// its area's coordinates).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Warning {
    pub kind: Kind,
    /// A SIGMET's series ("WHISKEY 22", "3C"); a CWA's center, "CWA" and its
    /// number ("ZLC CWA 103").
    pub id: String,
    /// The source's hazard code: "CONVECTIVE", "TURB", "ICE", "IFR", ...
    pub hazard: String,
    /// A CWA's words for the hazard ("MOD/SEV MTN WAVE"); none for a SIGMET.
    pub qualifier: Option<String>,
    /// The center weather service unit that issued a CWA ("ZLC"); none for a
    /// SIGMET.
    pub center: Option<String>,
    /// When it was issued: a SIGMET's creation time, a CWA's receipt time.
    pub issued: DateTime<Utc>,
    pub starts: DateTime<Utc>,
    pub ends: DateTime<Utc>,
    /// The bottom of its altitude band, in feet, if it has one.
    pub low_ft: Option<u32>,
    /// The top of its altitude band, in feet, if it has one.
    pub high_ft: Option<u32>,
    /// Its text as issued.
    pub raw_text: String,
    #[serde(skip)]
    pub area: Area,
}

/// The two endpoints of the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Endpoint {
    /// SIGMETs and convective SIGMETs (and, elsewhere, AIRMETs, which are left
    /// out).
    AirSigmet,
    /// Center weather advisories.
    Cwa,
}

impl Endpoint {
    fn path(self) -> &'static str {
        match self {
            Self::AirSigmet => "airsigmet",
            Self::Cwa => "cwa",
        }
    }

    fn index(self) -> usize {
        self as usize
    }

    /// One item of the endpoint's answer: `None` if it is none of the three
    /// kinds, an error if it is damaged or of an unknown shape.
    fn parse_item(self, item: &Value) -> Result<Option<Warning>, String> {
        let Some(item) = item.as_object() else {
            return Err("it is not an object".to_string());
        };
        match self {
            Self::AirSigmet => parse_sigmet(item),
            Self::Cwa => parse_cwa(item).map(Some),
        }
    }
}

fn parse_sigmet(item: &Map<String, Value>) -> Result<Option<Warning>, String> {
    let hazard = label(item, "hazard")?;
    let kind = match text(item, "airSigmetType")? {
        "SIGMET" if hazard == "CONVECTIVE" => Kind::ConvectiveSigmet,
        "SIGMET" => Kind::Sigmet,
        other => {
            debug!("AWC airsigmet: an item of type {other:?} is none of the IDS's kinds");
            return Ok(None);
        }
    };
    Ok(Some(Warning {
        kind,
        id: label(item, "seriesId")?,
        hazard,
        qualifier: None,
        center: None,
        issued: iso_time(item, "creationTime")?,
        starts: epoch_time(item, "validTimeFrom")?,
        ends: epoch_time(item, "validTimeTo")?,
        low_ft: band(item, &["altitudeLow1", "altitudeLow2"], Ord::min)?,
        high_ft: band(item, &["altitudeHi1", "altitudeHi2"], Ord::max)?,
        raw_text: text(item, "rawAirSigmet")?.to_string(),
        area: area(item)?,
    }))
}

fn parse_cwa(item: &Map<String, Value>) -> Result<Warning, String> {
    let center = label(item, "cwsu")?;
    Ok(Warning {
        kind: Kind::Cwa,
        id: format!("{center} CWA {}", label(item, "seriesId")?),
        hazard: label(item, "hazard")?,
        qualifier: optional_label(item, "qualifier")?,
        center: Some(center),
        issued: iso_time(item, "receiptTime")?,
        starts: epoch_time(item, "validTimeFrom")?,
        ends: epoch_time(item, "validTimeTo")?,
        low_ft: band(item, &["base"], Ord::min)?,
        high_ft: band(item, &["top"], Ord::max)?,
        raw_text: text(item, "rawText")?.to_string(),
        area: area(item)?,
    })
}

/// A field that must be text, not blank.
fn text<'a>(item: &'a Map<String, Value>, field: &str) -> Result<&'a str, String> {
    match item.get(field) {
        Some(Value::String(text)) if !text.trim().is_empty() => Ok(text),
        Some(Value::String(_) | Value::Null) | None => Err(format!("it has no {field}")),
        Some(other) => Err(format!("its {field} is not text: {other}")),
    }
}

/// A short field that names something, text or a number, trimmed; `None` if
/// missing, null or blank.
fn optional_label(item: &Map<String, Value>, field: &str) -> Result<Option<String>, String> {
    match item.get(field) {
        Some(Value::String(text)) if !text.trim().is_empty() => Ok(Some(text.trim().to_string())),
        Some(Value::Number(number)) => Ok(Some(number.to_string())),
        Some(Value::String(_) | Value::Null) | None => Ok(None),
        Some(other) => Err(format!("its {field} is not text: {other}")),
    }
}

/// A short field that names something, which must be there.
fn label(item: &Map<String, Value>, field: &str) -> Result<String, String> {
    optional_label(item, field)?.ok_or_else(|| format!("it has no {field}"))
}

/// A number, or a number written as text (the source does both); `None` if
/// missing, null or blank.
fn number(item: &Map<String, Value>, field: &str) -> Result<Option<f64>, String> {
    let value = match item.get(field) {
        Some(Value::Null) | None => return Ok(None),
        Some(Value::String(text)) if text.trim().is_empty() => return Ok(None),
        Some(Value::String(text)) => text.trim().parse::<f64>().ok(),
        Some(Value::Number(number)) => number.as_f64(),
        Some(_) => None,
    };
    match value {
        Some(value) if value.is_finite() => Ok(Some(value)),
        _ => Err(format!("its {field} is not a number: {}", item[field])),
    }
}

/// A time given in seconds since 1970, which must be there.
fn epoch_time(item: &Map<String, Value>, field: &str) -> Result<DateTime<Utc>, String> {
    let seconds = number(item, field)?.ok_or_else(|| format!("it has no {field}"))?;
    DateTime::from_timestamp(seconds.round() as i64, 0)
        .ok_or_else(|| format!("its {field} is not a time: {seconds}"))
}

/// A time given as ISO 8601 text, which must be there.
fn iso_time(item: &Map<String, Value>, field: &str) -> Result<DateTime<Utc>, String> {
    let text = text(item, field)?;
    DateTime::parse_from_rfc3339(text.trim())
        .map(|time| time.with_timezone(&Utc))
        .map_err(|e| format!("its {field} is not a time ({text:?}): {e}"))
}

/// Highest altitude a warning's band is read as, in feet; above it, the
/// value is damaged.
const MAX_ALTITUDE_FT: f64 = 99_999.0;

/// One end of an altitude band, from those of `fields` that are there, picked
/// by `pick` (the lowest of the lows, the highest of the highs).
///
/// The source gives feet, but not always: a value from 1 to 999 is in
/// hundreds of feet (130 for "BLW 130", 13,000 ft). 0 is the surface.
fn band(
    item: &Map<String, Value>,
    fields: &[&str],
    pick: fn(u32, u32) -> u32,
) -> Result<Option<u32>, String> {
    let mut picked = None;
    for field in fields {
        let Some(value) = number(item, field)? else {
            continue;
        };
        if !(0.0..=MAX_ALTITUDE_FT).contains(&value) {
            return Err(format!("its {field} is not an altitude: {value}"));
        }
        let value = value.round() as u32;
        let feet = if (1..=999).contains(&value) {
            value * 100
        } else {
            value
        };
        picked = Some(picked.map_or(feet, |other| pick(other, feet)));
    }
    Ok(picked)
}

/// The item's area, from its `coords`: points of `lat` and `lon`, numbers or
/// numbers as text.
fn area(item: &Map<String, Value>) -> Result<Area, String> {
    let Some(coords) = item.get("coords").and_then(Value::as_array) else {
        return Err("it has no coordinates".to_string());
    };
    let mut points = Vec::with_capacity(coords.len());
    for coord in coords {
        let Some(coord) = coord.as_object() else {
            return Err(format!("a coordinate is not an object: {coord}"));
        };
        let lat = number(coord, "lat")?.ok_or("a coordinate has no lat")?;
        let lon = number(coord, "lon")?.ok_or("a coordinate has no lon")?;
        if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
            return Err(format!(
                "a coordinate is out of range: lat {lat}, lon {lon}"
            ));
        }
        points.push(Coord { x: lon, y: lat });
    }
    Area::from_coords(points)
}

/// What names an item in the log: its series and center, or the item itself,
/// cut short.
fn describe_item(item: &Value) -> String {
    let named: Vec<&str> = ["cwsu", "seriesId"]
        .into_iter()
        .filter_map(|field| item.get(field).and_then(Value::as_str))
        .collect();
    let named = if named.is_empty() {
        item.to_string()
    } else {
        named.join(" ")
    };
    format!("{:?}", named.chars().take(60).collect::<String>())
}

/// One answer of an endpoint, read.
#[derive(Debug, Default)]
struct Answer {
    warnings: Vec<Warning>,
    /// Why each item that was left out was, in the words of the log.
    left_out: Vec<String>,
}

/// Read the body of an endpoint's answer, item by item. A body that isn't a
/// JSON array is a failed read.
fn parse(endpoint: Endpoint, body: &[u8]) -> Result<Answer, String> {
    let items = match serde_json::from_slice(body) {
        Ok(Value::Array(items)) => items,
        Ok(_) => return Err("its answer is not a JSON array".to_string()),
        Err(e) => return Err(format!("its answer is not JSON: {e}")),
    };
    let mut answer = Answer::default();
    for (index, item) in items.iter().enumerate() {
        match endpoint.parse_item(item) {
            Ok(Some(warning)) => answer.warnings.push(warning),
            Ok(None) => {}
            Err(why) => {
                let why = format!("item {index} ({}): {why}", describe_item(item));
                warn!("AWC {}: left out {why}", endpoint.path());
                answer.left_out.push(why);
            }
        }
    }
    Ok(answer)
}

/// What the panel on `/ids` says of a warning (vzdv-work#108).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Words {
    /// Names the warning, once in a list ([`build_list`]): its id and when it
    /// starts, "WHISKEY 22 20261220T2255Z".
    pub key: String,
    /// Its kind and its hazard: "SIGMET · turbulence", "CWA ZLC · icing".
    pub title: String,
    /// Its altitude band: "FL280 to FL370", "below 14,000 ft", or "—".
    pub altitude: String,
    /// When it ends: "until 0248Z".
    pub until: String,
}

impl Words {
    fn of(warning: &Warning) -> Self {
        let kind = match (warning.kind, &warning.center) {
            (Kind::ConvectiveSigmet, _) => "Convective SIGMET".to_string(),
            (Kind::Sigmet, _) => "SIGMET".to_string(),
            (Kind::Cwa, Some(center)) => format!("CWA {center}"),
            (Kind::Cwa, None) => "CWA".to_string(),
        };
        Self {
            key: format!("{} {}", warning.id, warning.starts.format("%Y%m%dT%H%MZ")),
            title: format!(
                "{kind} · {}",
                hazard_words(&warning.hazard, warning.qualifier.as_deref())
            ),
            altitude: altitude_words(warning.low_ft, warning.high_ft),
            until: format!("until {}", zulu(warning.ends)),
        }
    }
}

/// The hazard in words. A CWA's qualifier that names a mountain wave decides,
/// as the source files one under turbulence ("TURB"). A code without a word
/// of its own is given as it came.
fn hazard_words<'a>(hazard: &'a str, qualifier: Option<&str>) -> &'a str {
    let mountain_wave = qualifier.is_some_and(|qualifier| {
        let qualifier = qualifier.to_uppercase();
        ["MTN WAVE", "MTN WV", "MTW"]
            .iter()
            .any(|name| qualifier.contains(name))
    });
    if mountain_wave {
        return "mountain wave";
    }
    match hazard.to_uppercase().as_str() {
        "CONVECTIVE" | "TS" => "thunderstorms",
        "TURB" => "turbulence",
        "ICE" => "icing",
        "DS" => "dust storm",
        "SS" => "sandstorm",
        "VA" | "ASH" => "volcanic ash",
        "TC" => "tropical cyclone",
        "IFR" => "IFR conditions",
        "MTN OBSCN" => "mountain obscuration",
        "LLWS" => "low-level wind shear",
        "PCPN" => "precipitation",
        _ => hazard,
    }
}

/// The transition altitude, in feet: from there up, altitudes are flight
/// levels.
const TRANSITION_FT: u32 = 18_000;

/// "FL280" from 18,000 ft up, "14,000 ft" below.
fn altitude_text(feet: u32) -> String {
    if feet >= TRANSITION_FT {
        format!("FL{}", feet / 100)
    } else if feet >= 1000 {
        format!("{},{:03} ft", feet / 1000, feet % 1000)
    } else {
        format!("{feet} ft")
    }
}

/// The altitude band in words. A bottom of 0 is the surface: the band is then
/// "below" its top.
fn altitude_words(low_ft: Option<u32>, high_ft: Option<u32>) -> String {
    match (low_ft.filter(|low| *low > 0), high_ft) {
        (Some(low), Some(high)) => format!("{} to {}", altitude_text(low), altitude_text(high)),
        (None, Some(high)) => format!("below {}", altitude_text(high)),
        (Some(low), None) => format!("above {}", altitude_text(low)),
        (None, None) => "—".to_string(),
    }
}

/// "0248Z".
fn zulu(time: DateTime<Utc>) -> String {
    time.format("%H%MZ").to_string()
}

/// The panel's line about the list: that there is nothing for ZDV (only when
/// both endpoints say so), or how far the list can be trusted. None for a
/// list that is ok and has warnings.
fn message(state: ListState, read_at: Option<DateTime<Utc>>, empty: bool) -> Option<String> {
    let at = read_at.map_or_else(|| "—".to_string(), zulu);
    match state {
        ListState::Ok if empty => Some(format!("No SIGMETs or CWAs for ZDV · checked {at}")),
        ListState::Ok => None,
        ListState::Stale => Some(format!("Last updated {at} · the source is not answering")),
        ListState::Unavailable => Some("Weather warnings unavailable".to_string()),
    }
}

/// A warning that counts for ZDV, as `/ids` and `/ids/data` hand it out.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Counted {
    #[serde(flatten)]
    pub warning: Warning,
    pub zdv: NearZdv,
    #[serde(flatten)]
    pub words: Words,
}

impl Counted {
    fn new(warning: Warning, zdv: NearZdv) -> Self {
        Self {
            words: Words::of(&warning),
            warning,
            zdv,
        }
    }
}

/// The warnings that count for ZDV, with a margin of `within_nm`.
fn counted(warnings: Vec<Warning>, within_nm: u32) -> Vec<Counted> {
    warnings
        .into_iter()
        .filter_map(|warning| near_zdv(&warning, within_nm).map(|zdv| Counted::new(warning, zdv)))
        .collect()
}

/// The reader's timings; [`Default`] gives the constants above.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WarningLimits {
    pub read_interval: Duration,
    pub request_timeout: Duration,
    pub max_stale: Duration,
}

impl Default for WarningLimits {
    fn default() -> Self {
        Self {
            read_interval: READ_INTERVAL,
            request_timeout: REQUEST_TIMEOUT,
            max_stale: MAX_STALE,
        }
    }
}

/// What the reader knows of one endpoint.
#[derive(Debug, Default, Clone)]
struct EndpointState {
    /// The last good read: when, and its warnings that count for ZDV.
    good: Option<GoodRead>,
    /// Whether the last read failed.
    failed: bool,
}

#[derive(Debug, Clone)]
struct GoodRead {
    at: DateTime<Utc>,
    warnings: Vec<Counted>,
}

/// How far the list can be trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ListState {
    /// Both endpoints' last reads were good, and recent.
    Ok,
    /// One endpoint or both couldn't be read lately, or one has nothing
    /// recent: the list holds what the last good reads had.
    Stale,
    /// Neither endpoint has a good read in [`MAX_STALE`]: the list is empty.
    Unavailable,
}

/// The weather warnings `/ids` and `/ids/data` hand out.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct WarningList {
    pub state: ListState,
    /// The oldest of the good reads the list is built from; none when the
    /// list is unavailable.
    pub read_at: Option<DateTime<Utc>>,
    /// The panel's line about the list ([`message`]), if it has one.
    pub message: Option<String>,
    /// Convective SIGMETs, then SIGMETs, then CWAs; in each, newest issued
    /// first. Those that have ended are left out; those yet to start are in.
    pub warnings: Vec<Counted>,
}

/// The list at `now` from what the reader knows of each endpoint.
///
/// An endpoint is ok when its last read was good and at most `max_stale`
/// old, stale when its last read failed but its last good read is at most
/// `max_stale` old, and unavailable (none of its warnings) otherwise. The
/// list is ok when both are, unavailable when both are, stale otherwise.
fn build_list(endpoints: &[EndpointState], now: DateTime<Utc>, max_stale: Duration) -> WarningList {
    let max_stale = TimeDelta::from_std(max_stale).unwrap_or(TimeDelta::MAX);
    let mut states = Vec::with_capacity(endpoints.len());
    let mut read_at: Option<DateTime<Utc>> = None;
    let mut warnings = Vec::new();
    for endpoint in endpoints {
        let state = match &endpoint.good {
            Some(good) if now - good.at <= max_stale => {
                read_at = Some(read_at.map_or(good.at, |at| at.min(good.at)));
                warnings.extend(
                    good.warnings
                        .iter()
                        .filter(|counted| counted.warning.ends > now)
                        .cloned(),
                );
                if endpoint.failed {
                    ListState::Stale
                } else {
                    ListState::Ok
                }
            }
            _ => ListState::Unavailable,
        };
        states.push(state);
    }
    let state = if states.iter().all(|state| *state == ListState::Ok) {
        ListState::Ok
    } else if states.iter().all(|state| *state == ListState::Unavailable) {
        ListState::Unavailable
    } else {
        ListState::Stale
    };
    warnings.sort_by(|a, b| {
        let (a, b) = (&a.warning, &b.warning);
        a.kind
            .cmp(&b.kind)
            .then_with(|| b.issued.cmp(&a.issued))
            .then_with(|| a.id.cmp(&b.id))
    });
    // the source may give one id and start time twice (an advisory in two
    // areas): the second is numbered, so a key names one row
    let mut keys: HashMap<String, usize> = HashMap::new();
    for counted in &mut warnings {
        let times = keys.entry(counted.words.key.clone()).or_default();
        *times += 1;
        if *times > 1 {
            counted.words.key.push_str(&format!(" ({times})"));
        }
    }
    WarningList {
        state,
        read_at,
        message: message(state, read_at, warnings.is_empty()),
        warnings,
    }
}

/// Reads the source in the background and keeps what it read; see the
/// module docs.
#[derive(Debug)]
pub struct WeatherWarnings {
    /// The base URL the endpoints are under.
    source: String,
    limits: WarningLimits,
    /// How far outside ZDV a warning may lie and still count, in nautical
    /// miles: `[ids] weather_warnings_within_nm`.
    within_nm: u32,
    /// By [`Endpoint::index`].
    endpoints: RwLock<[EndpointState; 2]>,
}

impl Default for WeatherWarnings {
    /// The AWC, with the default limits and margin.
    fn default() -> Self {
        Self::new(
            DEFAULT_SOURCE,
            WarningLimits::default(),
            DEFAULT_WEATHER_WARNINGS_WITHIN_NM,
        )
    }
}

impl WeatherWarnings {
    /// A reader of the endpoints under `source` (for tests and demos, a stub
    /// in place of [`DEFAULT_SOURCE`]), which has read nothing yet and keeps
    /// the warnings within `within_nm` nautical miles of ZDV (`[ids]
    /// weather_warnings_within_nm`).
    pub fn new(source: impl Into<String>, limits: WarningLimits, within_nm: u32) -> Self {
        Self {
            source: source.into().trim_end_matches('/').to_string(),
            limits,
            within_nm,
            endpoints: RwLock::new(Default::default()),
        }
    }

    /// The endpoint's URL: nothing but the endpoint and `format=json`.
    fn url(&self, endpoint: Endpoint) -> String {
        format!("{}/{}?format=json", self.source, endpoint.path())
    }

    /// Read one endpoint once, through the shared client. A failed read (an
    /// error status, no answer in time, a body that isn't a JSON array) is
    /// one warning in the log.
    async fn read(&self, endpoint: Endpoint) -> Result<Answer, String> {
        let url = self.url(endpoint);
        let answer = self.fetch(endpoint, &url).await;
        match &answer {
            Ok(answer) => debug!(
                "AWC {}: {} warnings, {} left out",
                endpoint.path(),
                answer.warnings.len(),
                answer.left_out.len()
            ),
            Err(e) => warn!(
                "Could not read the AWC {} endpoint at {url}: {e}",
                endpoint.path()
            ),
        }
        answer
    }

    async fn fetch(&self, endpoint: Endpoint, url: &str) -> Result<Answer, String> {
        let timeout = self.limits.request_timeout;
        let describe = |e: reqwest::Error| {
            if e.is_timeout() {
                format!("no answer within {timeout:?}")
            } else {
                let mut text = e.to_string();
                let mut source = e.source();
                while let Some(cause) = source {
                    text.push_str(&format!(": {cause}"));
                    source = cause.source();
                }
                text
            }
        };
        let response = GENERAL_HTTP_CLIENT
            .get(url)
            .timeout(timeout)
            .send()
            .await
            .map_err(describe)?;
        let status = response.status();
        if status == StatusCode::NO_CONTENT {
            // nothing in effect
            return Ok(Answer::default());
        }
        if !status.is_success() {
            return Err(format!("it answered {status}"));
        }
        let body = response.bytes().await.map_err(describe)?;
        parse(endpoint, &body)
    }

    /// Keep `answer` as the endpoint's read at `at`: if good, its warnings
    /// that count for ZDV.
    fn store(&self, endpoint: Endpoint, answer: Result<Answer, String>, at: DateTime<Utc>) {
        let mut endpoints = self
            .endpoints
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let state = &mut endpoints[endpoint.index()];
        match answer {
            Ok(answer) => {
                state.good = Some(GoodRead {
                    at,
                    warnings: counted(answer.warnings, self.within_nm),
                });
                state.failed = false;
            }
            Err(_) => state.failed = true,
        }
    }

    /// Read both endpoints, at the same time, and keep their answers.
    pub async fn refresh(&self) {
        let (airsigmet, cwa) =
            tokio::join!(self.read(Endpoint::AirSigmet), self.read(Endpoint::Cwa));
        let at = Utc::now();
        self.store(Endpoint::AirSigmet, airsigmet, at);
        self.store(Endpoint::Cwa, cwa, at);
    }

    /// Read both endpoints now and every read interval after, for good. After
    /// a failed read (a 429 too) it tries again only at the next interval.
    pub async fn run(&self) {
        info!(
            "Reading weather warnings from {} every {:?}; listing those within {} nm of ZDV",
            self.source, self.limits.read_interval, self.within_nm
        );
        let mut interval = tokio::time::interval(self.limits.read_interval);
        interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            self.refresh().await;
        }
    }

    /// The list at `now`, from what was read; no request is made.
    pub(crate) fn list(&self, now: DateTime<Utc>) -> WarningList {
        let endpoints = self
            .endpoints
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        build_list(&endpoints[..], now, self.limits.max_stale)
    }
}

/// The background task, spawned beside the IDS snapshot's: read the source at
/// start and every [`READ_INTERVAL`].
pub async fn refresh_weather_warnings(state: Arc<AppState>) {
    state.weather_warnings.run().await;
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::endpoints::ids::tests::{capture_logs, logged};
    use axum::{
        Router,
        extract::State,
        http::{HeaderMap, Uri, header::CONTENT_TYPE},
        response::{IntoResponse, Response},
    };
    use geo::{Bearing, Contains, Destination, InterpolatePoint, Winding};
    use serde_json::json;
    use std::{
        sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        time::Instant,
    };

    /// The margin when `[ids] weather_warnings_within_nm` is left out: 20 nm.
    const DEFAULT_NM: u32 = DEFAULT_WEATHER_WARNINGS_WITHIN_NM;

    /// The AWC's `airsigmet?format=json`, 2026-12-20 22:55Z: convective SIGMET
    /// 6W and three SIGMETs.
    pub(crate) const AIRSIGMET_1220: &str =
        include_str!("../../testdata/awc-airsigmet-20261220T2255Z.json");
    /// The AWC's `airsigmet?format=json`, 2026-12-21 04:01Z: convective
    /// SIGMETs 3C and 1W and three SIGMETs, among them WHISKEY 22.
    pub(crate) const AIRSIGMET_1221: &str =
        include_str!("../../testdata/awc-airsigmet-20261221T0401Z.json");
    /// The AWC's `cwa?format=json`, 2026-12-20 22:55Z: three CWAs, of ZHU and
    /// ZLC, their numbers as text.
    pub(crate) const CWA_1220: &str = include_str!("../../testdata/awc-cwa-20261220T2255Z.json");

    fn at(seconds: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(seconds, 0).unwrap()
    }

    fn time(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
    }

    fn minutes(minutes: i64) -> TimeDelta {
        TimeDelta::minutes(minutes)
    }

    fn parsed(endpoint: Endpoint, body: &str) -> Vec<Warning> {
        let answer = parse(endpoint, body.as_bytes()).unwrap();
        assert!(answer.left_out.is_empty(), "{:?}", answer.left_out);
        answer.warnings
    }

    fn ids(warnings: &[Warning]) -> Vec<&str> {
        warnings.iter().map(|w| w.id.as_str()).collect()
    }

    fn listed(list: &WarningList) -> Vec<&str> {
        list.warnings
            .iter()
            .map(|c| c.warning.id.as_str())
            .collect()
    }

    fn find<'a>(warnings: &'a [Warning], id: &str) -> &'a Warning {
        warnings.iter().find(|w| w.id == id).unwrap()
    }

    fn polygon_of(warning: &Warning) -> &Polygon {
        match &warning.area {
            Area::Polygon(polygon) => polygon,
            other => panic!("{}: not a polygon: {other:?}", warning.id),
        }
    }

    // ---- reading the answers (AC1) ----------------------------------------------------------

    #[test]
    fn sigmets_and_convective_sigmets_have_every_field() {
        let warnings = parsed(Endpoint::AirSigmet, AIRSIGMET_1220);
        assert_eq!(
            ids(&warnings),
            ["NOVEMBER 1", "QUEBEC 5", "WHISKEY 21", "6W"]
        );
        let convective = find(&warnings, "6W");
        assert_eq!(convective.kind, Kind::ConvectiveSigmet);
        assert_eq!(convective.hazard, "CONVECTIVE");
        assert_eq!(convective.qualifier, None);
        assert_eq!(convective.center, None);
        assert_eq!(convective.issued, time("2026-12-20T22:55:00Z"));
        assert_eq!(convective.starts, at(1_797_807_300));
        assert_eq!(convective.starts, time("2026-12-20T22:55:00Z"));
        assert_eq!(convective.ends, time("2026-12-20T23:55:00Z"));
        // a convective SIGMET has its top only
        assert_eq!(
            (convective.low_ft, convective.high_ft),
            (None, Some(30_000))
        );
        assert!(convective.raw_text.starts_with(
            "WSUS33 KKCI 202255\nMKCW WST 202255\nCONVECTIVE SIGMET 6W\nVALID UNTIL 2355Z\n"
        ));
        assert!(convective.raw_text.ends_with("TOPS TO FL300."));
        // its ring of five points, the last closing it
        let ring = polygon_of(convective).exterior();
        assert_eq!(ring.0.len(), 5);
        assert_eq!(
            ring.0[0],
            Coord {
                x: -124.711,
                y: 45.65
            }
        );
        assert_eq!(
            ring.0[2],
            Coord {
                x: -124.809,
                y: 43.025
            }
        );

        let turbulence = find(&warnings, "QUEBEC 5");
        assert_eq!(turbulence.kind, Kind::Sigmet);
        assert_eq!(turbulence.hazard, "TURB");
        assert_eq!(turbulence.issued, time("2026-12-20T22:47:00Z"));
        assert_eq!(turbulence.starts, at(1_797_806_820));
        assert_eq!(turbulence.ends, at(1_797_821_160));
        assert_eq!(
            (turbulence.low_ft, turbulence.high_ft),
            (Some(28_000), Some(37_000))
        );
        assert_eq!(polygon_of(turbulence).exterior().0.len(), 6);

        // "BLW 130" comes as 130: hundreds of feet
        let dust = find(&warnings, "NOVEMBER 1");
        assert_eq!((dust.kind, dust.hazard.as_str()), (Kind::Sigmet, "DS"));
        assert_eq!((dust.low_ft, dust.high_ft), (None, Some(13_000)));
        let whiskey = find(&warnings, "WHISKEY 21");
        assert_eq!((whiskey.low_ft, whiskey.high_ft), (None, Some(14_000)));

        let warnings = parsed(Endpoint::AirSigmet, AIRSIGMET_1221);
        assert_eq!(
            ids(&warnings),
            ["QUEBEC 6", "WHISKEY 22", "OSCAR 1", "3C", "1W"]
        );
        let kinds: Vec<Kind> = warnings.iter().map(|w| w.kind).collect();
        assert_eq!(
            kinds,
            [
                Kind::Sigmet,
                Kind::Sigmet,
                Kind::Sigmet,
                Kind::ConvectiveSigmet,
                Kind::ConvectiveSigmet
            ]
        );
        let whiskey = find(&warnings, "WHISKEY 22");
        assert_eq!(whiskey.hazard, "TURB");
        assert_eq!(whiskey.issued, time("2026-12-21T02:40:00Z"));
        assert_eq!(
            (whiskey.starts, whiskey.ends),
            (at(1_797_820_800), at(1_797_835_140))
        );
        assert_eq!((whiskey.low_ft, whiskey.high_ft), (None, Some(14_000)));
        assert!(
            whiskey
                .raw_text
                .contains("SIGMET WHISKEY 22 VALID UNTIL 210639\nID MT WY UT CO\n")
        );
        assert_eq!(find(&warnings, "3C").high_ft, Some(31_000));
        assert_eq!(find(&warnings, "1W").high_ft, Some(25_000));
    }

    #[test]
    fn cwas_have_every_field_and_their_center() {
        let warnings = parsed(Endpoint::Cwa, CWA_1220);
        assert_eq!(
            ids(&warnings),
            ["ZHU CWA 106", "ZLC CWA 201", "ZLC CWA 103"]
        );
        let wave = find(&warnings, "ZLC CWA 103");
        assert_eq!(wave.kind, Kind::Cwa);
        assert_eq!(wave.hazard, "TURB");
        assert_eq!(wave.qualifier.as_deref(), Some("MOD/SEV MTN WAVE"));
        assert_eq!(wave.center.as_deref(), Some("ZLC"));
        assert_eq!(wave.issued, time("2026-12-20T22:25:58.723Z"));
        assert_eq!(
            (wave.starts, wave.ends),
            (at(1_797_805_500), at(1_797_813_600))
        );
        assert_eq!((wave.low_ft, wave.high_ft), (Some(35_000), Some(45_000)));
        assert!(
            wave.raw_text
                .starts_with("FAUS21 KZLC 202225\nZLC1 CWA 202225 \nZLC CWA 103")
        );
        // its coordinates come as text
        let ring = polygon_of(wave).exterior();
        assert_eq!(ring.0.len(), 5);
        assert_eq!(
            ring.0[0],
            Coord {
                x: -106.519,
                y: 45.001
            }
        );

        let ifr = find(&warnings, "ZHU CWA 106");
        assert_eq!(
            (ifr.hazard.as_str(), ifr.qualifier.as_deref()),
            ("IFR", Some("IFR LIFR"))
        );
        assert_eq!(ifr.center.as_deref(), Some("ZHU"));
        assert_eq!((ifr.low_ft, ifr.high_ft), (None, None));
        let ice = find(&warnings, "ZLC CWA 201");
        assert_eq!(
            (ice.hazard.as_str(), ice.qualifier.as_deref()),
            ("ICE", Some("OCNL MOD"))
        );
        assert_eq!((ice.low_ft, ice.high_ft), (Some(12_000), Some(24_000)));
    }

    /// A SIGMET item like the source's, with `changes` made to it.
    fn sigmet_item(series: &str, changes: serde_json::Value) -> serde_json::Value {
        let mut item = json!({
            "icaoId": "KKCI", "seriesId": series, "receiptTime": "2026-12-20T22:49:30.665Z",
            "creationTime": "2026-12-20T22:49:00.000Z", "validTimeFrom": 1_797_806_940,
            "validTimeTo": 1_797_821_280, "airSigmetType": "SIGMET", "hazard": "TURB",
            "altitudeHi1": null, "altitudeHi2": 14000, "altitudeLow1": null, "altitudeLow2": null,
            "rawAirSigmet": format!("SIGMET {series}"),
            "coords": [{"lon": -105.0, "lat": 40.0}, {"lon": -104.0, "lat": 40.0}, {"lon": -104.5, "lat": 41.0}, {"lon": -105.0, "lat": 40.0}],
        });
        for (field, value) in changes.as_object().unwrap() {
            if value == "REMOVE" {
                item.as_object_mut().unwrap().remove(field);
            } else {
                item[field] = value.clone();
            }
        }
        item
    }

    fn band_of(changes: serde_json::Value) -> Result<(Option<u32>, Option<u32>), String> {
        let item = sigmet_item("TEST", changes);
        let warning = Endpoint::AirSigmet.parse_item(&item)?.unwrap();
        Ok((warning.low_ft, warning.high_ft))
    }

    #[test]
    fn altitudes_from_1_to_999_are_hundreds_of_feet() {
        let none = json!({"altitudeHi2": null});
        assert_eq!(band_of(none), Ok((None, None)));
        assert_eq!(
            band_of(json!({"altitudeHi2": 130})),
            Ok((None, Some(13_000)))
        );
        assert_eq!(
            band_of(json!({"altitudeHi2": "250"})),
            Ok((None, Some(25_000)))
        );
        assert_eq!(
            band_of(json!({"altitudeHi2": 999})),
            Ok((None, Some(99_900)))
        );
        assert_eq!(
            band_of(json!({"altitudeHi2": 1000})),
            Ok((None, Some(1_000)))
        );
        assert_eq!(
            band_of(json!({"altitudeHi2": 45000})),
            Ok((None, Some(45_000)))
        );
        // 0 is the surface
        assert_eq!(
            band_of(json!({"altitudeLow1": 0, "altitudeHi2": 12000})),
            Ok((Some(0), Some(12_000)))
        );
        // the lowest of the lows, the highest of the highs
        assert_eq!(
            band_of(
                json!({"altitudeLow1": 8000, "altitudeLow2": 120, "altitudeHi1": 180, "altitudeHi2": 24000})
            ),
            Ok((Some(8_000), Some(24_000)))
        );
        for damaged in [json!(-5), json!(150_000), json!("abc"), json!(true)] {
            let changes = json!({ "altitudeHi2": damaged });
            assert!(band_of(changes).is_err(), "{damaged}");
        }
    }

    #[test]
    fn areas_are_cells_lines_or_closed_polygons() {
        let area_of = |coords: serde_json::Value| {
            let item = sigmet_item("TEST", json!({ "coords": coords }));
            Endpoint::AirSigmet
                .parse_item(&item)
                .map(|w| w.unwrap().area)
        };
        let cell = area_of(json!([{"lat": "40.5", "lon": "-104.5"}]));
        assert_eq!(cell, Ok(Area::Point(Point::new(-104.5, 40.5))));
        let line = area_of(json!([{"lat": 40.0, "lon": -105.0}, {"lat": 41.0, "lon": -104.0}]));
        assert_eq!(
            line,
            Ok(Area::Line(Line::new(
                Coord { x: -105.0, y: 40.0 },
                Coord { x: -104.0, y: 41.0 }
            )))
        );
        // a line given as a closed "ring" of two points is still a line
        let closed_line = area_of(
            json!([{"lat": 40.0, "lon": -105.0}, {"lat": 41.0, "lon": -104.0}, {"lat": 40.0, "lon": -105.0}]),
        );
        assert_eq!(closed_line, line);
        // an open ring is closed
        let open = area_of(
            json!([{"lat": 40.0, "lon": -105.0}, {"lat": 40.0, "lon": -104.0}, {"lat": 41.0, "lon": -104.5}]),
        );
        let Ok(Area::Polygon(open)) = open else {
            panic!("{open:?}");
        };
        assert_eq!(open.exterior().0.len(), 4);
        assert_eq!(open.exterior().0.first(), open.exterior().0.last());
    }

    #[test]
    fn damaged_or_unknown_items_are_left_out_with_one_warning_each() {
        capture_logs();
        let mut not_an_object = json!("TEST-NOT-AN-OBJECT");
        let items = json!([
            sigmet_item("TEST-GOOD-SIGMET", json!({})),
            sigmet_item("TEST-NO-COORDS", json!({"coords": "REMOVE"})),
            sigmet_item("TEST-EMPTY-COORDS", json!({"coords": []})),
            sigmet_item(
                "TEST-TEXT-LAT",
                json!({"coords": [{"lat": "abc", "lon": "-105"}]})
            ),
            sigmet_item("TEST-LAT-95", json!({"coords": [{"lat": 95, "lon": -105}]})),
            sigmet_item("TEST-NO-END", json!({"validTimeTo": "REMOVE"})),
            sigmet_item("TEST-BAD-ISSUED", json!({"creationTime": "yesterday"})),
            sigmet_item("TEST-NO-TYPE", json!({"airSigmetType": "REMOVE"})),
            sigmet_item("TEST-NO-HAZARD", json!({"hazard": null})),
            sigmet_item("TEST-NO-TEXT", json!({"rawAirSigmet": ""})),
            not_an_object.take(),
            // none of the three kinds: left out quietly
            sigmet_item("TEST-AIRMET", json!({"airSigmetType": "AIRMET"})),
            sigmet_item("TEST-GOOD-CONVECTIVE", json!({"hazard": "CONVECTIVE"})),
        ]);
        let answer = parse(Endpoint::AirSigmet, items.to_string().as_bytes()).unwrap();
        assert_eq!(
            ids(&answer.warnings),
            ["TEST-GOOD-SIGMET", "TEST-GOOD-CONVECTIVE"]
        );
        assert_eq!(answer.warnings[1].kind, Kind::ConvectiveSigmet);
        let damaged = [
            ("TEST-NO-COORDS", "it has no coordinates"),
            ("TEST-EMPTY-COORDS", "it has no coordinates"),
            ("TEST-TEXT-LAT", "its lat is not a number: \"abc\""),
            (
                "TEST-LAT-95",
                "a coordinate is out of range: lat 95, lon -105",
            ),
            ("TEST-NO-END", "it has no validTimeTo"),
            ("TEST-BAD-ISSUED", "its creationTime is not a time"),
            ("TEST-NO-TYPE", "it has no airSigmetType"),
            ("TEST-NO-HAZARD", "it has no hazard"),
            ("TEST-NO-TEXT", "it has no rawAirSigmet"),
            ("TEST-NOT-AN-OBJECT", "it is not an object"),
        ];
        assert_eq!(
            answer.left_out.len(),
            damaged.len(),
            "{:?}",
            answer.left_out
        );
        for (series, why) in damaged {
            let lines = logged(series);
            assert_eq!(lines.len(), 1, "{series}: {lines:?}");
            assert!(lines[0].starts_with("[WARN "), "{}", lines[0]);
            assert!(
                lines[0].contains("AWC airsigmet: left out item "),
                "{}",
                lines[0]
            );
            assert!(lines[0].contains(why), "{series}: {}", lines[0]);
            assert_eq!(
                answer
                    .left_out
                    .iter()
                    .filter(|line| line.contains(series))
                    .count(),
                1
            );
        }
        assert!(logged("TEST-AIRMET").is_empty());

        // a CWA without its center
        let mut cwa: Vec<serde_json::Value> = serde_json::from_str(CWA_1220).unwrap();
        cwa[1]["cwsu"] = json!(null);
        cwa[1]["seriesId"] = json!("TEST-CWA-NO-CENTER");
        let answer = parse(Endpoint::Cwa, json!(cwa).to_string().as_bytes()).unwrap();
        assert_eq!(ids(&answer.warnings), ["ZHU CWA 106", "ZLC CWA 103"]);
        let lines = logged("TEST-CWA-NO-CENTER");
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].contains("AWC cwa: left out item 1"),
            "{}",
            lines[0]
        );
        assert!(lines[0].contains("it has no cwsu"), "{}", lines[0]);
    }

    #[test]
    fn an_answer_that_is_not_a_json_array_is_a_failed_read() {
        for body in ["<html>maintenance</html>", "{\"error\": 1}", "", "[1, 2"] {
            assert!(
                parse(Endpoint::AirSigmet, body.as_bytes()).is_err(),
                "{body}"
            );
        }
        let empty = parse(Endpoint::Cwa, b"[]").unwrap();
        assert!(empty.warnings.is_empty() && empty.left_out.is_empty());
    }

    // ---- which warnings count (AC2, AC3) ----------------------------------------------------

    /// A SIGMET over `area`, with no altitude band.
    fn warning_over(area: Area) -> Warning {
        Warning {
            kind: Kind::Sigmet,
            id: "TEST".to_string(),
            hazard: "TURB".to_string(),
            qualifier: None,
            center: None,
            issued: at(0),
            starts: at(0),
            ends: at(3600),
            low_ft: None,
            high_ft: None,
            raw_text: String::new(),
            area,
        }
    }

    /// A square of `half` degrees each way around (lon, lat).
    fn square(lon: f64, lat: f64, half: f64) -> Area {
        Area::Polygon(Polygon::new(
            LineString::from(vec![
                (lon - half, lat - half),
                (lon + half, lat - half),
                (lon + half, lat + half),
                (lon - half, lat + half),
            ]),
            Vec::new(),
        ))
    }

    /// A side of ZDV, and an edge of its boundary there: from one of its
    /// points (lon, lat) to the next.
    type Side = (&'static str, (f64, f64), (f64, f64));

    /// An edge of ZDV's boundary on each side, in the boundary's order; each
    /// is long, and far from the others.
    const SIDES: [Side; 4] = [
        ("north", (-106.0, 45.2375), (-104.25, 45.116667)),
        ("east", (-99.016667, 42.0), (-99.058333, 39.983333)),
        ("south", (-108.216667, 36.033333), (-110.233333, 35.7)),
        ("west", (-109.983333, 38.2), (-109.983333, 38.933333)),
    ];

    /// The middle of the edge between these points of ZDV's boundary, and
    /// the bearing straight out of ZDV there. The boundary runs clockwise,
    /// so outside is on its left.
    fn edge_middle(from: (f64, f64), to: (f64, f64)) -> (Point, f64) {
        let (from, to) = (Point::from(from), Point::from(to));
        let middle = Haversine::point_at_ratio_between(from, to, 0.5);
        (middle, Haversine::bearing(middle, to) - 90.0)
    }

    /// A small triangle outside ZDV whose nearest point is `nm` straight out
    /// from the middle of the edge, and which reaches away from ZDV.
    fn outside(from: (f64, f64), to: (f64, f64), nm: f64) -> Area {
        let (middle, out) = edge_middle(from, to);
        let nearest = Haversine::destination(middle, out, nm * METERS_PER_NM);
        assert!(!ZDV_POLYGON.contains(&nearest));
        let far = |turn: f64| Haversine::destination(nearest, out + turn, 5.0 * METERS_PER_NM);
        Area::Polygon(Polygon::new(
            LineString::from(vec![nearest, far(-40.0), far(40.0)]),
            Vec::new(),
        ))
    }

    fn nm_to_zdv(area: &Area) -> f64 {
        distance_to_zdv(area) / METERS_PER_NM
    }

    #[test]
    fn zdv_boundary_runs_clockwise() {
        assert!(ZDV_POLYGON.exterior().is_cw());
    }

    #[test]
    fn the_margin_is_20_nm_unless_set() {
        assert_eq!(DEFAULT_NM, 20);
        assert_eq!(WeatherWarnings::default().within_nm, 20);
        assert_eq!(METERS_PER_NM, 1852.0);
        let source = "http://127.0.0.1:9";
        let reader = WeatherWarnings::new(source, WarningLimits::default(), 35);
        assert_eq!(reader.within_nm, 35);
    }

    #[test]
    fn the_configured_margin_decides_which_areas_count() {
        for (side, from, to) in SIDES {
            let at_19 = warning_over(outside(from, to, 19.0));
            let at_21 = warning_over(outside(from, to, 21.0));
            // the default: 19 nm counts, 21 nm doesn't
            assert_eq!(near_zdv(&at_19, 20), Some(NearZdv::Near), "{side}");
            assert_eq!(near_zdv(&at_21, 20), None, "{side}");
            // 22 nm: the 21 nm areas count too
            assert_eq!(near_zdv(&at_19, 22), Some(NearZdv::Near), "{side}");
            assert_eq!(
                near_zdv(&at_21, 22),
                Some(NearZdv::Near),
                "{side} 21 nm at 22"
            );
            // 18 nm: neither does
            assert_eq!(near_zdv(&at_19, 18), None, "{side} 19 nm at 18");
            assert_eq!(near_zdv(&at_21, 18), None, "{side}");
        }
        // touching counts whatever the margin
        let overlapping = warning_over(square(-105.0, 36.716667, 0.25));
        assert_eq!(near_zdv(&overlapping, 0), Some(NearZdv::Touches));
    }

    #[test]
    fn warnings_count_within_20_nm_of_zdv_on_the_great_circle() {
        // across the boundary, at its point near Raton
        let overlapping = square(-105.0, 36.716667, 0.25);
        assert!(ZDV_POLYGON.contains(&Point::new(-105.0, 36.9)));
        assert!(!ZDV_POLYGON.contains(&Point::new(-105.0, 36.5)));
        assert_eq!(nm_to_zdv(&overlapping), 0.0);
        assert_eq!(
            near_zdv(&warning_over(overlapping), DEFAULT_NM),
            Some(NearZdv::Touches)
        );
        // wholly inside, around KDEN
        let inside = square(-104.67, 39.86, 0.2);
        let Area::Polygon(polygon) = &inside else {
            unreachable!()
        };
        assert!(ZDV_POLYGON.contains(polygon));
        assert_eq!(
            near_zdv(&warning_over(inside), DEFAULT_NM),
            Some(NearZdv::Touches)
        );
        // all of ZDV inside it
        let around = square(-105.0, 40.5, 10.0);
        assert_eq!(
            near_zdv(&warning_over(around), DEFAULT_NM),
            Some(NearZdv::Touches)
        );

        for (side, from, to) in SIDES {
            for (nm, counts) in [(19.0, Some(NearZdv::Near)), (21.0, None)] {
                let area = outside(from, to, nm);
                let measured = nm_to_zdv(&area);
                assert!(
                    (measured - nm).abs() < 0.1,
                    "{side} {nm} nm: measured {measured}"
                );
                assert_eq!(
                    near_zdv(&warning_over(area), DEFAULT_NM),
                    counts,
                    "{side} {nm} nm"
                );
            }
        }
    }

    #[test]
    fn a_line_or_a_cell_is_measured_the_same_way() {
        let (_, from, to) = SIDES[1];
        let (middle, out) = edge_middle(from, to);
        let point = |nm: f64| Haversine::destination(middle, out, nm * METERS_PER_NM);
        let cases = [
            (Area::Point(point(19.0)), Some(NearZdv::Near)),
            (Area::Point(point(21.0)), None),
            (Area::Point(point(-5.0)), Some(NearZdv::Touches)),
            (
                Area::Line(Line::new(point(19.0), point(40.0))),
                Some(NearZdv::Near),
            ),
            (Area::Line(Line::new(point(21.0), point(40.0))), None),
            (
                Area::Line(Line::new(point(-5.0), point(5.0))),
                Some(NearZdv::Touches),
            ),
        ];
        for (area, counts) in cases {
            if let Area::Point(cell) = area
                && counts != Some(NearZdv::Touches)
            {
                let nm = nm_to_zdv(&area);
                let expected = Haversine::distance(middle, cell) / METERS_PER_NM;
                assert!((nm - expected).abs() < 0.1, "{nm} {expected}");
            }
            assert_eq!(
                near_zdv(&warning_over(area.clone()), DEFAULT_NM),
                counts,
                "{area:?}"
            );
        }
    }

    #[test]
    fn the_altitude_plays_no_part() {
        let (_, from, to) = SIDES[0];
        for area in [
            square(-105.0, 36.716667, 0.25),
            outside(from, to, 19.0),
            outside(from, to, 21.0),
        ] {
            let without = warning_over(area);
            let expected = near_zdv(&without, DEFAULT_NM);
            for (low_ft, high_ft) in [
                (Some(0), Some(45_000)),
                (None, Some(14_000)),
                (Some(35_000), None),
            ] {
                let with = Warning {
                    low_ft,
                    high_ft,
                    ..without.clone()
                };
                assert_eq!(
                    near_zdv(&with, DEFAULT_NM),
                    expected,
                    "{low_ft:?}-{high_ft:?}"
                );
            }
        }
    }

    #[test]
    fn which_fixture_warnings_count_for_zdv() {
        let mut found = Vec::new();
        for (endpoint, body) in [
            (Endpoint::AirSigmet, AIRSIGMET_1220),
            (Endpoint::AirSigmet, AIRSIGMET_1221),
            (Endpoint::Cwa, CWA_1220),
        ] {
            for warning in parsed(endpoint, body) {
                found.push((
                    warning.id.clone(),
                    near_zdv(&warning, DEFAULT_NM),
                    format!("{:.1}", nm_to_zdv(&warning.area)),
                ));
            }
        }
        let counted: Vec<(&str, NearZdv)> = found
            .iter()
            .filter_map(|(id, near, _)| near.map(|near| (id.as_str(), near)))
            .collect();
        assert_eq!(
            counted,
            [
                ("WHISKEY 21", NearZdv::Touches),
                ("WHISKEY 22", NearZdv::Touches),
                ("ZLC CWA 103", NearZdv::Touches),
            ],
            "{found:?}"
        );
    }

    // ---- the list (AC4) ---------------------------------------------------------------------

    fn counted_warning(
        kind: Kind,
        id: &str,
        issued: DateTime<Utc>,
        starts: DateTime<Utc>,
        ends: DateTime<Utc>,
    ) -> Counted {
        Counted::new(
            Warning {
                kind,
                id: id.to_string(),
                issued,
                starts,
                ends,
                ..warning_over(square(-104.67, 39.86, 0.2))
            },
            NearZdv::Touches,
        )
    }

    fn read_at(at: DateTime<Utc>, warnings: Vec<Counted>, failed: bool) -> EndpointState {
        EndpointState {
            good: Some(GoodRead { at, warnings }),
            failed,
        }
    }

    #[test]
    fn the_list_is_by_kind_then_newest_issued_without_those_that_ended() {
        let now = at(1_797_810_000);
        let w = |kind, id, issued: i64, starts: i64, ends: i64| {
            counted_warning(
                kind,
                id,
                now + minutes(issued),
                now + minutes(starts),
                now + minutes(ends),
            )
        };
        let airsigmet = read_at(
            now - minutes(3),
            vec![
                w(Kind::Sigmet, "S-OLD", -50, -50, 60),
                w(Kind::ConvectiveSigmet, "C-OLD", -40, -40, 20),
                w(Kind::Sigmet, "S-ENDS-NOW", -30, -30, 0),
                w(Kind::ConvectiveSigmet, "C-NEW", -10, -10, 50),
                w(Kind::Sigmet, "S-LATER", -5, 30, 120),
                w(Kind::Sigmet, "S-ENDED", -90, -90, -1),
                w(Kind::Sigmet, "S-SAME-B", -20, -20, 60),
                w(Kind::Sigmet, "S-SAME-A", -20, -20, 60),
            ],
            false,
        );
        let cwa = read_at(
            now - minutes(2),
            vec![
                w(Kind::Cwa, "CWA-OLD", -60, -60, 10),
                w(Kind::Cwa, "CWA-NEW", -2, -2, 100),
            ],
            false,
        );
        let list = build_list(&[airsigmet, cwa], now, MAX_STALE);
        assert_eq!(
            listed(&list),
            [
                "C-NEW", "C-OLD", "S-LATER", "S-SAME-A", "S-SAME-B", "S-OLD", "CWA-NEW", "CWA-OLD"
            ]
        );
        assert_eq!(list.state, ListState::Ok);
        // the older of the two reads
        assert_eq!(list.read_at, Some(now - minutes(3)));
    }

    // ---- the words of the panel (vzdv-work#108) ---------------------------------------------

    #[test]
    fn a_hazard_is_in_words_and_a_code_without_one_is_the_code() {
        for (hazard, words) in [
            ("CONVECTIVE", "thunderstorms"),
            ("TS", "thunderstorms"),
            ("TURB", "turbulence"),
            ("ICE", "icing"),
            ("DS", "dust storm"),
            ("SS", "sandstorm"),
            ("VA", "volcanic ash"),
            ("ASH", "volcanic ash"),
            ("TC", "tropical cyclone"),
            ("IFR", "IFR conditions"),
            ("MTN OBSCN", "mountain obscuration"),
            ("LLWS", "low-level wind shear"),
            ("PCPN", "precipitation"),
            ("RDOACT CLD", "RDOACT CLD"),
        ] {
            assert_eq!(hazard_words(hazard, None), words);
        }
        // the source files a mountain wave under turbulence: the qualifier names it
        for qualifier in ["MOD/SEV MTN WAVE", "SEV MTN WV", "MTW", "mod mtn wave"] {
            assert_eq!(hazard_words("TURB", Some(qualifier)), "mountain wave");
        }
        assert_eq!(hazard_words("ICE", Some("OCNL MOD")), "icing");
        assert_eq!(hazard_words("XX", Some("SEV")), "XX");
    }

    #[test]
    fn an_altitude_band_is_in_words() {
        for (low, high, words) in [
            (Some(28_000), Some(37_000), "FL280 to FL370"),
            (Some(12_000), Some(24_000), "12,000 ft to FL240"),
            (Some(17_999), Some(18_000), "17,999 ft to FL180"),
            (Some(800), Some(1_050), "800 ft to 1,050 ft"),
            (None, Some(14_000), "below 14,000 ft"),
            (Some(0), Some(14_000), "below 14,000 ft"),
            (None, Some(31_000), "below FL310"),
            (Some(24_000), None, "above FL240"),
            (None, None, "—"),
            (Some(0), None, "—"),
        ] {
            assert_eq!(altitude_words(low, high), words, "{low:?} {high:?}");
        }
    }

    #[test]
    fn a_warnings_words_name_its_kind_its_hazard_and_its_end() {
        let words = |warnings: &[Warning], id: &str| Words::of(find(warnings, id));
        let sigmets = parsed(Endpoint::AirSigmet, AIRSIGMET_1221);
        assert_eq!(
            words(&sigmets, "QUEBEC 6"),
            Words {
                key: "QUEBEC 6 20261221T0146Z".into(),
                title: "SIGMET · turbulence".into(),
                altitude: "FL280 to FL370".into(),
                until: "until 0545Z".into(),
            }
        );
        let convective = words(&sigmets, "3C");
        assert_eq!(convective.title, "Convective SIGMET · thunderstorms");
        assert_eq!(convective.altitude, "below FL310");
        let cwas = parsed(Endpoint::Cwa, CWA_1220);
        let wave = words(&cwas, "ZLC CWA 103");
        assert_eq!(wave.title, "CWA ZLC · mountain wave");
        assert_eq!(wave.altitude, "FL350 to FL450");
        assert_eq!(words(&cwas, "ZLC CWA 201").title, "CWA ZLC · icing");
        assert_eq!(
            words(&cwas, "ZHU CWA 106").title,
            "CWA ZHU · IFR conditions"
        );
        assert_eq!(words(&cwas, "ZHU CWA 106").altitude, "—");
    }

    #[test]
    fn a_key_names_one_warning_of_the_list() {
        let now = at(1_797_810_000);
        let w = |id, starts| {
            counted_warning(
                Kind::Sigmet,
                id,
                now,
                now + minutes(starts),
                now + minutes(60),
            )
        };
        // one id and start twice, and the same id later: an advisory given in two areas
        let read = read_at(now, vec![w("S 1", 0), w("S 1", 0), w("S 1", 10)], false);
        let list = build_list(&[read, read_at(now, Vec::new(), false)], now, MAX_STALE);
        let keys: Vec<&str> = list.warnings.iter().map(|c| c.words.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "S 1 20261220T2340Z",
                "S 1 20261220T2340Z (2)",
                "S 1 20261220T2350Z"
            ]
        );
    }

    #[test]
    fn the_message_says_how_far_the_list_can_be_trusted() {
        let now = time("2026-12-20T22:55:00Z");
        let good =
            |minutes_ago, warnings, failed| read_at(now - minutes(minutes_ago), warnings, failed);
        let one = || {
            vec![counted_warning(
                Kind::Sigmet,
                "S",
                now,
                now,
                now + minutes(60),
            )]
        };
        let message = |endpoints: [EndpointState; 2]| {
            let list = build_list(&endpoints, now, MAX_STALE);
            (list.state, list.message)
        };
        // ok: the time of the last good read, or nothing to say
        assert_eq!(
            message([good(4, vec![], false), good(4, vec![], false)]),
            (
                ListState::Ok,
                Some("No SIGMETs or CWAs for ZDV · checked 2251Z".into())
            )
        );
        assert_eq!(
            message([good(4, one(), false), good(4, vec![], false)]),
            (ListState::Ok, None)
        );
        // stale, with a warning or without: never that there is none
        let stale = Some("Last updated 2241Z · the source is not answering".to_string());
        for warnings in [one(), vec![]] {
            assert_eq!(
                message([good(14, warnings, true), good(4, vec![], false)]),
                (ListState::Stale, stale.clone())
            );
        }
        // only one of the two could ever be read
        assert_eq!(
            message([good(14, vec![], false), EndpointState::default()]),
            (ListState::Stale, stale)
        );
        assert_eq!(
            message([good(31, one(), true), EndpointState::default()]),
            (
                ListState::Unavailable,
                Some("Weather warnings unavailable".into())
            )
        );
    }

    #[test]
    fn the_lists_state_is_ok_stale_or_unavailable() {
        let now = at(1_797_810_000);
        let w = vec![counted_warning(
            Kind::Sigmet,
            "S",
            now,
            now,
            now + minutes(60),
        )];
        let c = vec![counted_warning(Kind::Cwa, "C", now, now, now + minutes(60))];
        let never = EndpointState::default;
        let cases = [
            // both read lately
            (
                [
                    read_at(now - minutes(5), w.clone(), false),
                    read_at(now - minutes(4), c.clone(), false),
                ],
                ListState::Ok,
                Some(now - minutes(5)),
                vec!["S", "C"],
            ),
            // one failed lately
            (
                [
                    read_at(now - minutes(5), w.clone(), false),
                    read_at(now - minutes(29), c.clone(), true),
                ],
                ListState::Stale,
                Some(now - minutes(29)),
                vec!["S", "C"],
            ),
            // exactly 30 minutes is still stale; 31 is too old
            (
                [
                    read_at(now - minutes(30), w.clone(), true),
                    read_at(now - minutes(31), c.clone(), true),
                ],
                ListState::Stale,
                Some(now - minutes(30)),
                vec!["S"],
            ),
            // one never answered
            (
                [read_at(now - minutes(5), w.clone(), false), never()],
                ListState::Stale,
                Some(now - minutes(5)),
                vec!["S"],
            ),
            // a good read more than 30 minutes old (the task stopped) is too old
            (
                [
                    read_at(now - minutes(31), w.clone(), false),
                    read_at(now - minutes(31), c.clone(), false),
                ],
                ListState::Unavailable,
                None,
                vec![],
            ),
            ([never(), never()], ListState::Unavailable, None, vec![]),
        ];
        for (index, (endpoints, state, read_at, ids)) in cases.into_iter().enumerate() {
            let list = build_list(&endpoints, now, MAX_STALE);
            assert_eq!((list.state, list.read_at), (state, read_at), "case {index}");
            assert_eq!(listed(&list), ids, "case {index}");
        }
    }

    // ---- the reader (AC5 to AC9) ------------------------------------------------------------

    /// What the stub answers on an endpoint.
    #[derive(Debug, Clone)]
    pub(crate) enum Reply {
        Json(String),
        /// 204 and no body, as the source does with nothing in effect.
        NoContent,
        Status(u16),
        /// 200 with a body that isn't JSON.
        NotJson,
        /// Answers `[]` after this long.
        Stall(Duration),
    }

    /// One request the stub saw.
    #[derive(Debug, Clone, PartialEq)]
    pub(crate) struct Seen {
        /// The endpoint asked for: its path under the stub's base.
        pub endpoint: String,
        pub query: Option<String>,
        pub user_agent: Option<String>,
    }

    struct StubState {
        prefix: String,
        replies: Mutex<HashMap<String, Reply>>,
        seen: Mutex<Vec<Seen>>,
    }

    /// A local stand-in for the source: answers each endpoint as told and
    /// keeps every request. Its base has a path of its own, so the log lines
    /// of one stub's reads name it alone.
    pub(crate) struct Stub {
        pub base: String,
        state: Arc<StubState>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Stub {
        pub(crate) async fn start() -> Self {
            static STUBS: AtomicUsize = AtomicUsize::new(0);
            let prefix = format!("/stub{}", STUBS.fetch_add(1, Ordering::Relaxed));
            let state = Arc::new(StubState {
                prefix: prefix.clone(),
                replies: Mutex::new(HashMap::new()),
                seen: Mutex::new(Vec::new()),
            });
            let app = Router::new()
                .fallback(stub_answer)
                .with_state(state.clone());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}{prefix}", listener.local_addr().unwrap());
            let task = tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            });
            Self { base, state, task }
        }

        /// Answer `endpoint` ("airsigmet" or "cwa") with `reply` from now on.
        pub(crate) fn reply(&self, endpoint: &str, reply: Reply) {
            self.state
                .replies
                .lock()
                .unwrap()
                .insert(endpoint.to_string(), reply);
        }

        pub(crate) fn seen(&self) -> Vec<Seen> {
            self.state.seen.lock().unwrap().clone()
        }

        /// How many times `endpoint` was asked for.
        pub(crate) fn count(&self, endpoint: &str) -> usize {
            self.seen()
                .iter()
                .filter(|seen| seen.endpoint == endpoint)
                .count()
        }
    }

    impl Drop for Stub {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    async fn stub_answer(
        State(state): State<Arc<StubState>>,
        uri: Uri,
        headers: HeaderMap,
    ) -> Response {
        let endpoint = uri
            .path()
            .strip_prefix(&format!("{}/", state.prefix))
            .unwrap_or(uri.path())
            .to_string();
        state.seen.lock().unwrap().push(Seen {
            endpoint: endpoint.clone(),
            query: uri.query().map(str::to_string),
            user_agent: headers
                .get("user-agent")
                .and_then(|agent| agent.to_str().ok())
                .map(str::to_string),
        });
        let reply = state.replies.lock().unwrap().get(&endpoint).cloned();
        match reply.unwrap_or(Reply::Status(404)) {
            Reply::Json(body) => ([(CONTENT_TYPE, "application/json")], body).into_response(),
            Reply::NoContent => StatusCode::NO_CONTENT.into_response(),
            Reply::Status(code) => StatusCode::from_u16(code).unwrap().into_response(),
            Reply::NotJson => {
                ([(CONTENT_TYPE, "text/html")], "<html>maintenance</html>").into_response()
            }
            Reply::Stall(wait) => {
                tokio::time::sleep(wait).await;
                ([(CONTENT_TYPE, "application/json")], "[]").into_response()
            }
        }
    }

    /// `fixture` with every warning in effect at `now`: from half an hour
    /// before it to two hours after.
    pub(crate) fn in_effect(fixture: &str, now: DateTime<Utc>) -> String {
        let mut items: Vec<serde_json::Value> = serde_json::from_str(fixture).unwrap();
        for item in &mut items {
            item["validTimeFrom"] = json!((now - minutes(30)).timestamp());
            item["validTimeTo"] = json!((now + minutes(120)).timestamp());
        }
        serde_json::to_string(&items).unwrap()
    }

    /// Four warnings in effect at `now` (vzdv-work#108), as the two endpoints
    /// answer them, in the order the list has: the convective SIGMET 3C, the
    /// SIGMET QUEBEC 6 (FL280 to FL370), the SIGMET WHISKEY 22 (below 14,000
    /// ft), whose area is 5 to 15 nm outside ZDV, and ZLC's CWA 103, a
    /// mountain wave. The fixtures' items, with other areas and times;
    /// QUEBEC 6's text has markup in it.
    pub(crate) fn four_warnings(now: DateTime<Utc>) -> (String, String) {
        let ring = |points: [(f64, f64); 4]| -> Value {
            points
                .iter()
                .chain(&points[..1])
                .map(|(lon, lat)| json!({"lon": lon, "lat": lat}))
                .collect()
        };
        let denver = ring([
            (-105.5, 39.0),
            (-104.0, 39.0),
            (-104.0, 40.5),
            (-105.5, 40.5),
        ]);
        let outside = ring([(-98.92, 40.6), (-98.7, 40.6), (-98.7, 41.4), (-98.92, 41.4)]);
        let items: Vec<Value> = serde_json::from_str(&in_effect(AIRSIGMET_1221, now)).unwrap();
        let item = |series: &str, issued: i64, area: &Value| {
            let mut item = items
                .iter()
                .find(|item| item["seriesId"] == series)
                .unwrap()
                .clone();
            item["creationTime"] = json!((now + minutes(issued)).to_rfc3339());
            item["coords"] = area.clone();
            item
        };
        let mut quebec = item("QUEBEC 6", -20, &denver);
        let text = quebec["rawAirSigmet"].as_str().unwrap();
        quebec["rawAirSigmet"] = json!(text.replace("OCNL SEV", "OCNL <b>SEV</b>"));
        let airsigmet = json!([
            item("WHISKEY 22", -25, &outside),
            quebec,
            item("3C", -30, &denver)
        ]);
        let cwas: Vec<Value> = serde_json::from_str(&in_effect(CWA_1220, now)).unwrap();
        let cwa: Vec<&Value> = cwas.iter().filter(|cwa| cwa["seriesId"] == "103").collect();
        (airsigmet.to_string(), json!(cwa).to_string())
    }

    async fn stub_with(airsigmet: Reply, cwa: Reply) -> Stub {
        let stub = Stub::start().await;
        stub.reply("airsigmet", airsigmet);
        stub.reply("cwa", cwa);
        stub
    }

    /// Read both endpoints, as [`WeatherWarnings::refresh`] does, and keep
    /// their answers as read at `at`.
    async fn refresh_at(reader: &WeatherWarnings, at: DateTime<Utc>) {
        let (airsigmet, cwa) =
            tokio::join!(reader.read(Endpoint::AirSigmet), reader.read(Endpoint::Cwa));
        reader.store(Endpoint::AirSigmet, airsigmet, at);
        reader.store(Endpoint::Cwa, cwa, at);
    }

    /// The limits, with a request timeout short enough for a test.
    fn short_limits() -> WarningLimits {
        WarningLimits {
            request_timeout: Duration::from_millis(300),
            ..WarningLimits::default()
        }
    }

    /// The warnings logged about the reads of `stub`.
    fn warned(stub: &Stub) -> Vec<String> {
        logged(&stub.base)
            .into_iter()
            .filter(|line| line.starts_with("[WARN "))
            .collect()
    }

    #[test]
    fn the_reader_reads_every_5_minutes_and_waits_10_seconds() {
        assert_eq!(READ_INTERVAL, Duration::from_secs(5 * 60));
        assert_eq!(REQUEST_TIMEOUT, Duration::from_secs(10));
        assert_eq!(MAX_STALE, Duration::from_secs(30 * 60));
        assert_eq!(
            WarningLimits::default(),
            WarningLimits {
                read_interval: Duration::from_secs(300),
                request_timeout: Duration::from_secs(10),
                max_stale: Duration::from_secs(1800),
            }
        );
        // nothing in the URL but the endpoint and the format
        let reader = WeatherWarnings::default();
        assert_eq!(
            reader.url(Endpoint::AirSigmet),
            "https://aviationweather.gov/api/data/airsigmet?format=json"
        );
        assert_eq!(
            reader.url(Endpoint::Cwa),
            "https://aviationweather.gov/api/data/cwa?format=json"
        );
        assert_eq!(reader.limits, WarningLimits::default());
        // never read: nothing to hand out
        let list = reader.list(Utc::now());
        assert_eq!((list.state, list.read_at), (ListState::Unavailable, None));
        assert!(list.warnings.is_empty());
    }

    #[tokio::test]
    async fn a_read_asks_each_endpoint_once_with_the_shared_client() {
        let stub = stub_with(
            Reply::Json(AIRSIGMET_1220.to_string()),
            Reply::Json(CWA_1220.to_string()),
        )
        .await;
        let reader = WeatherWarnings::new(&stub.base, short_limits(), DEFAULT_NM);
        let t0 = at(1_797_810_000);
        refresh_at(&reader, t0).await;
        let mut seen = stub.seen();
        seen.sort_by(|a, b| a.endpoint.cmp(&b.endpoint));
        let expected = |endpoint: &str| Seen {
            endpoint: endpoint.to_string(),
            query: Some("format=json".to_string()),
            user_agent: Some("github.com/zdv-artcc/vzdv".to_string()),
        };
        assert_eq!(seen, [expected("airsigmet"), expected("cwa")]);
        let list = reader.list(t0);
        assert_eq!((list.state, list.read_at), (ListState::Ok, Some(t0)));
        assert_eq!(listed(&list), ["WHISKEY 21", "ZLC CWA 103"]);
        assert!(warned(&stub).is_empty());
    }

    #[tokio::test]
    async fn a_204_is_a_good_read_with_no_warnings() {
        capture_logs();
        let stub = stub_with(
            Reply::Json(AIRSIGMET_1220.to_string()),
            Reply::Json(CWA_1220.to_string()),
        )
        .await;
        let reader = WeatherWarnings::new(&stub.base, short_limits(), DEFAULT_NM);
        let t0 = at(1_797_810_000);
        refresh_at(&reader, t0).await;
        assert_eq!(listed(&reader.list(t0)), ["WHISKEY 21", "ZLC CWA 103"]);
        // then nothing is in effect
        stub.reply("airsigmet", Reply::NoContent);
        stub.reply("cwa", Reply::NoContent);
        let t1 = t0 + minutes(5);
        refresh_at(&reader, t1).await;
        let list = reader.list(t1);
        assert_eq!((list.state, list.read_at), (ListState::Ok, Some(t1)));
        assert!(list.warnings.is_empty());
        assert!(warned(&stub).is_empty(), "{:?}", warned(&stub));
    }

    #[tokio::test]
    async fn a_failed_read_keeps_the_last_good_one_stale_then_unavailable() {
        capture_logs();
        for (failure, reply) in [
            ("an error status", Reply::Status(500)),
            ("no answer in time", Reply::Stall(Duration::from_secs(5))),
            ("a body that isn't JSON", Reply::NotJson),
        ] {
            let stub = stub_with(
                Reply::Json(AIRSIGMET_1220.to_string()),
                Reply::Json(CWA_1220.to_string()),
            )
            .await;
            let reader = WeatherWarnings::new(&stub.base, short_limits(), DEFAULT_NM);
            // 5 minutes before ZLC CWA 103 ends
            let t0 = at(1_797_813_300);
            refresh_at(&reader, t0).await;
            let good = reader.list(t0);
            assert_eq!(good.state, ListState::Ok, "{failure}");
            assert_eq!(listed(&good), ["WHISKEY 21", "ZLC CWA 103"], "{failure}");

            stub.reply("airsigmet", reply.clone());
            stub.reply("cwa", reply);
            let started = Instant::now();
            refresh_at(&reader, t0 + minutes(5)).await;
            let took = started.elapsed();
            if failure == "no answer in time" {
                // the read gives up at the (shortened) request timeout
                assert!(took >= Duration::from_millis(300), "{took:?}");
                assert!(took < Duration::from_secs(3), "{took:?}");
            }
            // each failed read: one warning in the log
            let lines = warned(&stub);
            assert_eq!(lines.len(), 2, "{failure}: {lines:?}");
            for endpoint in ["airsigmet", "cwa"] {
                let url = format!("{}/{endpoint}?format=json", stub.base);
                let about: Vec<&String> = lines.iter().filter(|l| l.contains(&url)).collect();
                assert_eq!(about.len(), 1, "{failure}: {lines:?}");
                assert!(about[0].contains(&format!("Could not read the AWC {endpoint} endpoint")));
            }
            assert_eq!(stub.count("airsigmet"), 2);
            assert_eq!(stub.count("cwa"), 2);

            // 10 minutes after the good read: its warnings, without the one that ended
            let stale = reader.list(t0 + minutes(10));
            assert_eq!(stale.state, ListState::Stale, "{failure}");
            assert_eq!(stale.read_at, Some(t0), "{failure}");
            assert_eq!(listed(&stale), ["WHISKEY 21"], "{failure}");
            assert_eq!(stale.warnings[0], good.warnings[0]);
            // 31 minutes after it: nothing
            let gone = reader.list(t0 + minutes(31));
            assert_eq!(
                (gone.state, gone.read_at),
                (ListState::Unavailable, None),
                "{failure}"
            );
            assert!(gone.warnings.is_empty(), "{failure}");
        }
    }

    #[tokio::test]
    async fn zlc_cwa_201_at_30_nm_is_listed_only_with_a_wider_margin() {
        let stub = stub_with(Reply::NoContent, Reply::Json(CWA_1220.to_string())).await;
        let t0 = at(1_797_810_000);
        let mut lists = Vec::new();
        for within_nm in [20, 35] {
            let reader = WeatherWarnings::new(&stub.base, short_limits(), within_nm);
            refresh_at(&reader, t0).await;
            let list = reader.list(t0);
            assert_eq!(list.state, ListState::Ok);
            let marks: Vec<(String, NearZdv)> = list
                .warnings
                .iter()
                .map(|c| (c.warning.id.clone(), c.zdv))
                .collect();
            lists.push(marks);
        }
        let mark = |id: &str, zdv| (id.to_string(), zdv);
        assert_eq!(lists[0], [mark("ZLC CWA 103", NearZdv::Touches)]);
        assert_eq!(
            lists[1],
            [
                mark("ZLC CWA 201", NearZdv::Near),
                mark("ZLC CWA 103", NearZdv::Touches)
            ]
        );
    }

    #[tokio::test]
    async fn when_only_cwa_fails_the_sigmets_are_new_and_the_cwas_last_good() {
        let stub = stub_with(
            Reply::Json(AIRSIGMET_1220.to_string()),
            Reply::Json(CWA_1220.to_string()),
        )
        .await;
        let reader = WeatherWarnings::new(&stub.base, short_limits(), DEFAULT_NM);
        let t0 = at(1_797_812_400);
        refresh_at(&reader, t0).await;
        assert_eq!(listed(&reader.list(t0)), ["WHISKEY 21", "ZLC CWA 103"]);

        stub.reply("airsigmet", Reply::Json(AIRSIGMET_1221.to_string()));
        stub.reply("cwa", Reply::Status(503));
        let t1 = t0 + minutes(5);
        refresh_at(&reader, t1).await;
        let list = reader.list(t1 + minutes(1));
        assert_eq!(list.state, ListState::Stale);
        assert_eq!(list.read_at, Some(t0));
        // WHISKEY 22 of the new read (yet to start, so kept), not WHISKEY 21;
        // ZLC CWA 103 of the first
        assert_eq!(listed(&list), ["WHISKEY 22", "ZLC CWA 103"]);
        assert!(list.warnings[0].warning.starts > t1 + minutes(1));
    }

    #[tokio::test]
    async fn the_task_reads_both_endpoints_at_start() {
        let now = Utc::now();
        let stub = stub_with(
            Reply::Json(in_effect(AIRSIGMET_1221, now)),
            Reply::NoContent,
        )
        .await;
        let reader = Arc::new(WeatherWarnings::new(&stub.base, short_limits(), DEFAULT_NM));
        let task = tokio::spawn({
            let reader = reader.clone();
            async move { reader.run().await }
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while reader.list(Utc::now()).state != ListState::Ok {
            assert!(Instant::now() < deadline, "no read");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        task.abort();
        assert_eq!((stub.count("airsigmet"), stub.count("cwa")), (1, 1));
        assert_eq!(listed(&reader.list(Utc::now())), ["WHISKEY 22"]);
    }
}
