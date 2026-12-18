//! Which airports the flight plans in the VATSIM data feed touch, so the IDS
//! can list airports without a procedure while there is traffic for them.

use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use std::collections::{BTreeMap, HashMap, HashSet};
use vzdv::{config::Airport, runways::AirportRunways};

/// A value that is `None` when it isn't of the expected type, so one odd
/// entry doesn't make the whole feed unreadable.
#[derive(Debug)]
pub(crate) struct Lenient<T>(pub Option<T>);

impl<T> Default for Lenient<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<'de, T: DeserializeOwned> Deserialize<'de> for Lenient<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        Ok(Self(serde_json::from_value(value).ok()))
    }
}

/// The parts of the VATSIM v3 data feed the IDS reads; the rest is skipped.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct Feed {
    #[serde(default)]
    pub atis: Vec<Lenient<FeedAtis>>,
    #[serde(default)]
    pub pilots: Vec<Lenient<FeedEntry>>,
    #[serde(default)]
    pub prefiles: Vec<Lenient<FeedEntry>>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct FeedAtis {
    pub callsign: String,
}

/// A connected pilot or a prefile.
#[derive(Debug, Deserialize)]
pub(crate) struct FeedEntry {
    #[serde(default)]
    pub flight_plan: Lenient<FeedFlightPlan>,
}

/// Only the departure and arrival: an alternate never lists an airport.
#[derive(Debug, Deserialize)]
pub(crate) struct FeedFlightPlan {
    #[serde(default)]
    pub departure: Lenient<String>,
    #[serde(default)]
    pub arrival: Lenient<String>,
}

/// Flight plans touching one airport in a feed read. A flight plan from an
/// airport back to it counts once each way.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Traffic {
    /// Flight plans and prefiles departing it.
    pub departing: u32,
    /// Flight plans and prefiles arriving at it.
    pub arriving: u32,
    /// How many of the flight plans touching it are prefiles.
    pub prefiles: u32,
}

/// An airport's flight plans and prefiles in the latest feed read, for the
/// IDS table and the airport's page. Each is `None` while the feed can't be
/// read, so an unreadable feed never shows as no traffic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(crate) struct FlightPlanCounts {
    pub departures: Option<u32>,
    pub arrivals: Option<u32>,
    /// Departures plus arrivals.
    pub total: Option<u32>,
}

impl FlightPlanCounts {
    pub const UNKNOWN: Self = Self {
        departures: None,
        arrivals: None,
        total: None,
    };

    fn of(traffic: Traffic) -> Self {
        Self {
            departures: Some(traffic.departing),
            arrivals: Some(traffic.arriving),
            total: Some(traffic.departing + traffic.arriving),
        }
    }
}

/// What one read of the feed gives the IDS.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct FeedRead {
    pub read_at: DateTime<Utc>,
    /// Callsigns of the online ATISes.
    pub online_atis: HashSet<String>,
    /// By config airport code, the airports flight plans touch.
    pub traffic: BTreeMap<String, Traffic>,
    pub pilots: usize,
    pub prefiles: usize,
}

impl FeedRead {
    pub fn new(feed: &Feed, matcher: &AirportMatcher, read_at: DateTime<Utc>) -> Self {
        Self {
            read_at,
            online_atis: feed
                .atis
                .iter()
                .filter_map(|atis| atis.0.as_ref())
                .map(|atis| atis.callsign.clone())
                .collect(),
            traffic: count_traffic(feed, matcher),
            pilots: feed.pilots.len(),
            prefiles: feed.prefiles.len(),
        }
    }

    /// The airports touched, with their counts, for the log, like
    /// "GXY 1 dep 0 arr (1 prefile)".
    pub fn describe_traffic(&self) -> String {
        self.traffic
            .iter()
            .map(|(code, t)| {
                format!(
                    "{code} {} dep {} arr ({} prefile{})",
                    t.departing,
                    t.arriving,
                    t.prefiles,
                    if t.prefiles == 1 { "" } else { "s" }
                )
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Finds the config airport that a flight plan's departure or arrival names.
pub(crate) struct AirportMatcher(HashMap<String, String>);

impl AirportMatcher {
    /// An airport is named by its config code, "K" and the code, or its
    /// identifier in the runway data. Where one name could be two airports,
    /// the airport whose code it is wins, then the one it is "K" and the code of.
    pub fn new<'a>(
        airports: impl IntoIterator<Item = &'a Airport>,
        runways: &BTreeMap<String, AirportRunways>,
    ) -> Self {
        let codes: Vec<&str> = airports.into_iter().map(|a| a.code.as_str()).collect();
        let mut names = HashMap::new();
        let mut add = |name: String, code: &str| {
            names
                .entry(name.to_uppercase())
                .or_insert_with(|| code.to_string());
        };
        for code in &codes {
            add(code.to_string(), code);
        }
        for code in &codes {
            add(format!("K{code}"), code);
        }
        for code in &codes {
            if let Some(airport) = runways.get(*code) {
                add(airport.ident.clone(), code);
            }
        }
        Self(names)
    }

    /// The config code of the airport a flight plan field names, if any.
    /// Surrounding spaces and case don't matter; a blank field names none.
    pub fn find(&self, field: &str) -> Option<&str> {
        let name = field.trim().to_uppercase();
        if name.is_empty() {
            return None;
        }
        self.0.get(&name).map(String::as_str)
    }
}

/// Count the flight plans and prefiles touching each config airport.
pub(crate) fn count_traffic(feed: &Feed, matcher: &AirportMatcher) -> BTreeMap<String, Traffic> {
    let mut traffic: BTreeMap<String, Traffic> = BTreeMap::new();
    let plans = feed
        .pilots
        .iter()
        .map(|entry| (entry, false))
        .chain(feed.prefiles.iter().map(|entry| (entry, true)));
    for (entry, prefile) in plans {
        let Some(plan) = entry.0.as_ref().and_then(|e| e.flight_plan.0.as_ref()) else {
            continue;
        };
        let find = |field: &Lenient<String>| field.0.as_deref().and_then(|f| matcher.find(f));
        let departure = find(&plan.departure);
        let arrival = find(&plan.arrival);
        if let Some(code) = departure {
            traffic.entry(code.to_string()).or_default().departing += 1;
        }
        if let Some(code) = arrival {
            traffic.entry(code.to_string()).or_default().arriving += 1;
        }
        if prefile {
            for code in [departure, arrival]
                .into_iter()
                .flatten()
                .collect::<HashSet<_>>()
            {
                traffic.entry(code.to_string()).or_default().prefiles += 1;
            }
        }
    }
    traffic
}

/// When a flight plan last touched each airport, and so which airports
/// without a procedure the IDS lists.
#[derive(Debug, Clone, Default)]
pub(crate) struct TrafficState {
    last_touched: HashMap<String, DateTime<Utc>>,
    /// From the latest feed read taken.
    current: BTreeMap<String, Traffic>,
    read_at: Option<DateTime<Utc>>,
    /// Whether the latest refresh could read the feed, so the counts are known.
    readable: bool,
}

impl TrafficState {
    /// Take a feed read: airports it touches are listed, and ones no read has
    /// touched for longer than `linger` before it are dropped. A read no newer
    /// than the last one taken changes nothing. Without a new read, nothing
    /// changes, so the list stays as it is while the feed can't be read.
    pub fn update(&mut self, read: &FeedRead, linger: TimeDelta) {
        self.readable = true;
        if self.read_at.is_some_and(|last| read.read_at <= last) {
            return;
        }
        for code in read.traffic.keys() {
            self.last_touched.insert(code.clone(), read.read_at);
        }
        self.last_touched
            .retain(|_, touched| read.read_at - *touched <= linger);
        self.current = read.traffic.clone();
        self.read_at = Some(read.read_at);
    }

    /// Whether an airport without a procedure is on the list.
    pub fn listed(&self, code: &str) -> bool {
        self.last_touched.contains_key(code)
    }

    /// Whether a flight plan touches an airport in the latest feed read taken.
    pub fn has_traffic(&self, code: &str) -> bool {
        self.current.contains_key(code)
    }

    /// The feed couldn't be read: the list stays as it is, but the counts are
    /// unknown until it can be read again.
    pub fn feed_unreadable(&mut self) {
        self.readable = false;
    }

    /// An airport's flight plans and prefiles in the latest feed read, by its
    /// config code (0 for one no flight plan names), or unknown while the feed
    /// can't be read, as before the first read.
    pub fn counts(&self, code: &str) -> FlightPlanCounts {
        if !self.readable {
            return FlightPlanCounts::UNKNOWN;
        }
        FlightPlanCounts::of(self.current.get(code).copied().unwrap_or_default())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;
    use vzdv::runways::RunwayData;

    fn airport(code: &str, towered: bool) -> Airport {
        Airport {
            code: code.to_string(),
            name: format!("{code} AIRPORT"),
            location: "SOMEWHERE, CO".to_string(),
            towered,
            class: String::new(),
        }
    }

    /// Some config airports, among them FLY (Meadow Lake, "K00V" in the
    /// runway data) and CFO ("KFTG" there).
    pub(crate) fn matcher() -> AirportMatcher {
        let runways = RunwayData::load_from_disk(std::path::Path::new("../runways.json")).unwrap();
        let airports: Vec<Airport> = [
            "DEN", "COS", "CFO", "GXY", "1V6", "FLY", "LMO", "BDU", "EIK",
        ]
        .iter()
        .map(|code| airport(code, ["DEN", "COS", "CFO"].contains(code)))
        .collect();
        AirportMatcher::new(&airports, &runways.airports)
    }

    fn plan(departure: &str, arrival: &str, alternate: &str) -> serde_json::Value {
        json!({
            "cid": 1, "callsign": "TEST1",
            "flight_plan": {
                "flight_rules": "I", "aircraft_short": "C172",
                "departure": departure, "arrival": arrival, "alternate": alternate,
                "route": "DCT", "altitude": "9000"
            }
        })
    }

    fn feed(value: serde_json::Value) -> Feed {
        serde_json::from_value(value).unwrap()
    }

    fn read(value: serde_json::Value, read_at: DateTime<Utc>) -> FeedRead {
        FeedRead::new(&feed(value), &matcher(), read_at)
    }

    fn time(minutes: i64) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-12T18:00:00Z")
            .unwrap()
            .to_utc()
            + TimeDelta::minutes(minutes)
    }

    #[test]
    fn airports_are_named_by_code_k_code_or_runway_ident() {
        let matcher = matcher();
        for (field, code) in [
            ("KDEN", Some("DEN")),
            ("DEN", Some("DEN")),
            (" kgxy ", Some("GXY")),
            ("1V6", Some("1V6")),
            ("K1V6", Some("1V6")),
            ("KFLY", Some("FLY")),
            ("K00V", Some("FLY")),
            ("KFTG", Some("CFO")),
            ("KCFO", Some("CFO")),
            ("", None),
            ("   ", None),
            ("KXYZ", None),
            ("K DEN", None),
            ("KDENX", None),
        ] {
            assert_eq!(matcher.find(field), code, "{field:?}");
        }
    }

    #[test]
    fn example_config_names_are_unambiguous() {
        let airports = crate::endpoints::ids::tests::example_config().airports;
        let runways = RunwayData::load_from_disk(std::path::Path::new("../runways.json")).unwrap();
        let mut owners: HashMap<String, HashSet<&str>> = HashMap::new();
        for airport in &airports.all {
            let code = airport.code.as_str();
            let ident = runways.airports.get(code).map(|r| r.ident.clone());
            for name in [Some(code.to_string()), Some(format!("K{code}")), ident]
                .into_iter()
                .flatten()
            {
                owners.entry(name).or_default().insert(code);
            }
        }
        let shared: Vec<_> = owners.iter().filter(|(_, codes)| codes.len() > 1).collect();
        assert!(shared.is_empty(), "{shared:?}");
        let matcher = AirportMatcher::new(&airports.all, &runways.airports);
        for airport in &airports.all {
            assert_eq!(
                matcher.find(&format!("K{}", airport.code)),
                Some(airport.code.as_str())
            );
        }
    }

    /// A hand-made feed: a flight to GXY, one from 1V6, a prefile to FLY
    /// (filed as K00V, its runway data identifier), a prefile from LMO, a
    /// flight to CFO filed as KFTG, and BDU, EIK and DEN only as alternates.
    pub(crate) fn sample_feed() -> serde_json::Value {
        json!({
            "general": { "update_timestamp": "2026-12-12T18:00:00Z" },
            "atis": [{ "callsign": "KDEN_D_ATIS", "frequency": "134.025" }],
            "pilots": [
                plan("KSFO", "KGXY", "KDEN"),
                plan("1v6", "KCOS", "DEN"),
                plan("KLAX", "KPHX", "KBDU"),
                plan("KLAX", "KFTG", "KDEN"),
                { "cid": 2, "callsign": "VFR1", "flight_plan": null },
                { "cid": 3, "callsign": "VFR2" },
            ],
            "prefiles": [
                plan("KABQ", "K00V", "KDEN"),
                plan("KLMO", "", "KEIK"),
            ],
            "controllers": []
        })
    }

    #[test]
    fn flight_plans_and_prefiles_list_their_airports_but_alternates_do_not() {
        let read = read(sample_feed(), time(0));
        let traffic = |departing, arriving, prefiles| Traffic {
            departing,
            arriving,
            prefiles,
        };
        assert_eq!(
            read.traffic,
            BTreeMap::from([
                ("1V6".to_string(), traffic(1, 0, 0)),
                ("CFO".to_string(), traffic(0, 1, 0)),
                ("COS".to_string(), traffic(0, 1, 0)),
                ("FLY".to_string(), traffic(0, 1, 1)),
                ("GXY".to_string(), traffic(0, 1, 0)),
                ("LMO".to_string(), traffic(1, 0, 1)),
            ])
        );
        // only ever alternates
        for code in ["DEN", "BDU", "EIK"] {
            assert!(!read.traffic.contains_key(code), "{code}");
        }
        assert_eq!(read.online_atis, HashSet::from(["KDEN_D_ATIS".to_string()]));
        assert_eq!((read.pilots, read.prefiles), (6, 2));
        assert_eq!(
            read.describe_traffic(),
            "1V6 1 dep 0 arr (0 prefiles), CFO 0 dep 1 arr (0 prefiles), \
             COS 0 dep 1 arr (0 prefiles), FLY 0 dep 1 arr (1 prefile), \
             GXY 0 dep 1 arr (0 prefiles), LMO 1 dep 0 arr (1 prefile)"
        );
    }

    #[test]
    fn counts_are_departures_arrivals_and_their_sum_without_alternates() {
        let mut state = TrafficState::default();
        state.update(&read(sample_feed(), time(0)), TimeDelta::minutes(30));
        let counts = |departures, arrivals| FlightPlanCounts {
            departures: Some(departures),
            arrivals: Some(arrivals),
            total: Some(departures + arrivals),
        };
        for (code, expected) in [
            ("1V6", counts(1, 0)),
            ("CFO", counts(0, 1)),
            ("COS", counts(0, 1)),
            // a prefile counts like a flight plan
            ("FLY", counts(0, 1)),
            ("GXY", counts(0, 1)),
            ("LMO", counts(1, 0)),
            // only ever alternates: 0, not unknown
            ("DEN", counts(0, 0)),
            ("BDU", counts(0, 0)),
            ("EIK", counts(0, 0)),
        ] {
            assert_eq!(state.counts(code), expected, "{code}");
        }
        // there and back: one each way, two in all
        state.update(
            &read(json!({ "prefiles": [plan("KGXY", "KGXY", "")] }), time(1)),
            TimeDelta::minutes(30),
        );
        assert_eq!(state.counts("GXY"), counts(1, 1));
        assert_eq!(state.counts("1V6"), counts(0, 0));
    }

    #[test]
    fn counts_are_unknown_until_the_feed_is_read_and_while_it_cannot_be() {
        let linger = TimeDelta::minutes(30);
        let mut state = TrafficState::default();
        assert_eq!(state.counts("GXY"), FlightPlanCounts::UNKNOWN);
        state.update(&read(sample_feed(), time(0)), linger);
        assert_eq!(state.counts("GXY").total, Some(1));
        // the feed can't be read: unknown, while the list stays as it is
        state.feed_unreadable();
        assert_eq!(state.counts("GXY"), FlightPlanCounts::UNKNOWN);
        assert_eq!(state.counts("DEN"), FlightPlanCounts::UNKNOWN);
        assert!(state.listed("GXY") && state.has_traffic("GXY"));
        // the cached read again, or a new one: known again
        state.update(&read(sample_feed(), time(0)), linger);
        assert_eq!(state.counts("GXY").total, Some(1));
        state.feed_unreadable();
        state.update(&read(json!({}), time(1)), linger);
        assert_eq!(state.counts("GXY").total, Some(0));
    }

    #[test]
    fn same_airport_both_ways_counts_each_way_and_one_prefile() {
        let read = read(json!({ "prefiles": [plan("KGXY", "KGXY", "")] }), time(0));
        assert_eq!(
            read.traffic["GXY"],
            Traffic {
                departing: 1,
                arriving: 1,
                prefiles: 1
            }
        );
    }

    #[test]
    fn missing_or_malformed_airports_are_ignored() {
        let read = read(
            json!({
                "atis": [{ "callsign": 7 }, "KAPA_ATIS", { "callsign": "KCOS_ATIS" }],
                "pilots": [
                    { "flight_plan": { "departure": 1234, "arrival": "KGXY" } },
                    { "flight_plan": { "departure": null, "arrival": ["KDEN"] } },
                    { "flight_plan": { "arrival": "" } },
                    { "flight_plan": "KDEN" },
                    { "flight_plan": { "departure": "K\u{0}DEN", "arrival": "☃" } },
                    "not a pilot",
                    null,
                ],
                "prefiles": [{ "flight_plan": {} }]
            }),
            time(0),
        );
        assert_eq!(read.traffic.keys().collect::<Vec<_>>(), ["GXY"]);
        assert_eq!(read.online_atis, HashSet::from(["KCOS_ATIS".to_string()]));
        // a feed with no lists at all is read as empty
        assert!(self::read(json!({}), time(0)).traffic.is_empty());
        // one that isn't a feed can't be read
        assert!(serde_json::from_str::<Feed>("<html>").is_err());
        assert!(serde_json::from_value::<Feed>(json!({ "pilots": "none" })).is_err());
    }

    fn listed(state: &TrafficState) -> Vec<&str> {
        let mut codes: Vec<_> = state.last_touched.keys().map(String::as_str).collect();
        codes.sort_unstable();
        codes
    }

    #[test]
    fn airports_linger_after_their_last_flight_plan() {
        let linger = TimeDelta::minutes(30);
        let mut state = TrafficState::default();
        state.update(&read(sample_feed(), time(0)), linger);
        assert_eq!(listed(&state), ["1V6", "CFO", "COS", "FLY", "GXY", "LMO"]);
        assert!(state.has_traffic("GXY"));
        assert!(!state.listed("DEN"));

        // GXY's flight is still there; the others have gone
        let gxy_only = json!({ "pilots": [plan("KSFO", "KGXY", "")] });
        state.update(&read(gxy_only.clone(), time(10)), linger);
        assert_eq!(listed(&state), ["1V6", "CFO", "COS", "FLY", "GXY", "LMO"]);
        assert!(!state.has_traffic("1V6"));
        assert_eq!(state.current.get("1V6"), None);
        assert_eq!(state.current.get("GXY").map(|t| t.arriving), Some(1));

        // 30 minutes after their last flight plan they're still listed...
        state.update(&read(json!({ "pilots": [] }), time(30)), linger);
        assert_eq!(listed(&state), ["1V6", "CFO", "COS", "FLY", "GXY", "LMO"]);
        assert!(!state.has_traffic("GXY"));
        // ...and gone after that, while GXY, last touched at 10, stays
        state.update(&read(json!({ "pilots": [] }), time(31)), linger);
        assert_eq!(listed(&state), ["GXY"]);
        state.update(&read(json!({}), time(40)), linger);
        assert_eq!(listed(&state), ["GXY"]);
        state.update(&read(json!({}), time(41)), linger);
        assert!(listed(&state).is_empty());

        // a new flight plan lists an airport again
        state.update(&read(gxy_only, time(42)), linger);
        assert_eq!(listed(&state), ["GXY"]);
    }

    #[test]
    fn linger_follows_the_config() {
        let mut state = TrafficState::default();
        let linger = TimeDelta::minutes(5);
        state.update(&read(sample_feed(), time(0)), linger);
        state.update(&read(json!({}), time(5)), linger);
        assert_eq!(listed(&state).len(), 6);
        state.update(&read(json!({}), time(6)), linger);
        assert!(listed(&state).is_empty());
    }

    #[test]
    fn without_a_new_read_nothing_changes() {
        let linger = TimeDelta::minutes(30);
        let mut state = TrafficState::default();
        let first = read(sample_feed(), time(0));
        state.update(&first, linger);
        // the feed couldn't be read for two hours: no update, nothing expires
        let before = listed(&state).join(" ");
        // the same read again (from the cache), or an older one, is ignored
        state.update(&first, linger);
        state.update(&read(json!({}), time(-5)), linger);
        assert_eq!(listed(&state).join(" "), before);
        assert!(state.has_traffic("GXY"));
        // the next read is judged by its own time
        state.update(&read(json!({}), time(120)), linger);
        assert!(listed(&state).is_empty());
    }
}
