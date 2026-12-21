//! Which airports the flight plans in the VATSIM data feed touch, so the IDS
//! can list airports without a procedure while there is traffic for them.

use super::ids::ids_ident;
use chrono::{DateTime, TimeDelta, Timelike, Utc};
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

/// A feed field's text, trimmed; empty when it is missing or not text.
fn text(field: &Lenient<String>) -> String {
    field.0.as_deref().unwrap_or_default().trim().to_string()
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
    pub callsign: Lenient<String>,
    #[serde(default)]
    pub flight_plan: Lenient<FeedFlightPlan>,
    /// A pilot's: when it connected.
    #[serde(default)]
    pub logon_time: Lenient<String>,
    /// A prefile's: when it was filed or last changed. (A pilot's is when its
    /// position was last updated, which the IDS doesn't read.)
    #[serde(default)]
    pub last_updated: Lenient<String>,
}

/// The departure and arrival, which list airports (an alternate never does),
/// the route and filed cruise altitude the IDS shows, and the rest of the plan for its card.
#[derive(Debug, Deserialize)]
pub(crate) struct FeedFlightPlan {
    #[serde(default)]
    pub departure: Lenient<String>,
    #[serde(default)]
    pub arrival: Lenient<String>,
    #[serde(default)]
    pub route: Lenient<String>,
    #[serde(default)]
    pub altitude: Lenient<String>,
    /// "I" or "V".
    #[serde(default)]
    pub flight_rules: Lenient<String>,
    /// The ICAO form: "B738/M-SDE2E3FGHIRWXY/LB1".
    #[serde(default)]
    pub aircraft: Lenient<String>,
    /// The FAA form: "B738/L", "H/B744/L".
    #[serde(default)]
    pub aircraft_faa: Lenient<String>,
    /// The ICAO type: "B738".
    #[serde(default)]
    pub aircraft_short: Lenient<String>,
    #[serde(default)]
    pub alternate: Lenient<String>,
    #[serde(default)]
    pub cruise_tas: Lenient<String>,
    #[serde(default)]
    pub deptime: Lenient<String>,
    #[serde(default)]
    pub enroute_time: Lenient<String>,
    #[serde(default)]
    pub fuel_time: Lenient<String>,
    #[serde(default)]
    pub remarks: Lenient<String>,
    /// The beacon code assigned to the plan: "4521", "0000" for none.
    #[serde(default)]
    pub assigned_transponder: Lenient<String>,
}

/// A flight plan or prefile departing or arriving at a config airport: what
/// the IDS counts and lists. Public VATSIM flight-plan data only: the
/// callsign and the plan, never the pilot's name or CID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FlightPlan {
    /// Unique in a feed read: the callsign, and "UAL1 (2)" for a second
    /// flight plan under the same one.
    pub key: String,
    pub callsign: String,
    /// As filed, in capitals.
    pub departure: String,
    /// As filed, on one line; empty when there is none.
    pub route: String,
    /// As filed, in capitals.
    pub arrival: String,
    /// The filed cruise altitude, written one way ([`cruise_altitude`]);
    /// empty when there is none.
    #[serde(default)]
    pub altitude: String,
    pub prefile: bool,
    /// When it was filed, as near as the feed tells. The feed has no filing
    /// time for a flight plan, so a prefile's `last_updated` (when it was
    /// filed or last changed) and a connected pilot's `logon_time`. `None`
    /// when that is missing or unreadable. Kept, not used for the lists'
    /// order, which is by EOBT (vzdv-work#84).
    #[serde(default)]
    pub filed: Option<DateTime<Utc>>,
    /// The config airport it departs, by code.
    pub departs: Option<String>,
    /// The config airport it arrives at, by code.
    pub arrives: Option<String>,
    #[serde(default)]
    pub details: PlanDetails,
}

impl FlightPlan {
    /// A local flight (vzdv-work#85): both ends are config airports, the
    /// ZDV airports in `[airports] all`, as one from an airport back to it
    /// is. Its callsign is purple on both lists, whatever their filters.
    pub fn local(&self) -> bool {
        self.departs.is_some() && self.arrives.is_some()
    }
}

/// The rest of a flight plan, for the card a click on its callsign opens
/// (vzdv-work#71), as filed; empty where the plan has no value.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PlanDetails {
    /// "IFR" or "VFR", else as filed.
    pub flight_rules: String,
    /// The ICAO type: "B738".
    pub aircraft_type: String,
    /// The FAA equipment suffix: "L".
    pub equipment_suffix: String,
    /// The ICAO form's wake category, equipment and transponder codes:
    /// "M-SDE2E3FGHIRWXY/LB1".
    pub equipment_codes: String,
    pub alternate: String,
    /// The filed true airspeed.
    pub cruise_tas: String,
    /// The planned departure time.
    pub departure_time: String,
    pub enroute_time: String,
    /// The fuel endurance.
    pub fuel_time: String,
    pub remarks: String,
    /// The assigned beacon code, CRC's BCN; empty for none ("0000").
    #[serde(default)]
    pub beacon_code: String,
}

impl PlanDetails {
    fn of(plan: &FeedFlightPlan) -> Self {
        let aircraft = text(&plan.aircraft);
        let (icao_type, codes) = aircraft.split_once('/').unwrap_or((&aircraft, ""));
        let (faa_type, equipment_suffix) = faa_type(&text(&plan.aircraft_faa));
        let short = text(&plan.aircraft_short);
        let aircraft_type = [short.as_str(), icao_type.trim(), &faa_type]
            .into_iter()
            .find(|t| !t.is_empty())
            .unwrap_or_default()
            .to_string();
        Self {
            flight_rules: match text(&plan.flight_rules).to_uppercase().as_str() {
                "I" => "IFR".to_string(),
                "V" => "VFR".to_string(),
                other => other.to_string(),
            },
            aircraft_type,
            equipment_suffix,
            equipment_codes: codes.trim().to_string(),
            alternate: text(&plan.alternate).to_uppercase(),
            cruise_tas: text(&plan.cruise_tas),
            departure_time: text(&plan.deptime),
            enroute_time: text(&plan.enroute_time),
            fuel_time: text(&plan.fuel_time),
            remarks: text(&plan.remarks),
            beacon_code: Some(text(&plan.assigned_transponder))
                .filter(|code| code != "0000")
                .unwrap_or_default(),
        }
    }
}

/// An FAA aircraft type's type and equipment suffix, the code after the type:
/// ("B738", "L") for "B738/L", and ("B744", "L") for "H/B744/L", whose
/// one-letter prefix is its weight class. Empty where it has none.
fn faa_type(faa: &str) -> (String, String) {
    let parts: Vec<&str> = faa.split('/').map(str::trim).collect();
    let parts = match parts.as_slice() {
        [prefix, rest @ ..] if prefix.len() == 1 && !rest.is_empty() => rest,
        all => all,
    };
    let part = |i: usize| parts.get(i).copied().unwrap_or_default().to_string();
    (part(0), part(1))
}

/// A flight plan on an airport's page, and which side of it the airport is:
/// both for one from the airport back to it, which counts once each way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct AirportPlan {
    pub key: String,
    pub callsign: String,
    pub departure: String,
    /// The EOBT, "1530Z" ([`eobt_text`]); empty for none.
    pub eobt: String,
    pub route: String,
    pub arrival: String,
    pub altitude: String,
    pub departs: bool,
    pub arrives: bool,
    /// Both ends are config airports, in `[airports] all`: a local flight
    /// ([`FlightPlan::local`]).
    pub local: bool,
    pub prefile: bool,
    pub details: PlanDetails,
}

/// A flight plan in the overview's list, with the IDS identifiers of the
/// airports it departs and arrives at (`None` where that isn't an IDS
/// airport): the page lists it while the table lists one of them on a side
/// the Departure and Arrival switches choose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ListedPlan {
    pub key: String,
    pub callsign: String,
    pub departure: String,
    /// The EOBT, "1530Z" ([`eobt_text`]); empty for none.
    pub eobt: String,
    pub route: String,
    pub arrival: String,
    pub altitude: String,
    pub dep_airport: Option<String>,
    pub arr_airport: Option<String>,
    /// Both ends are config airports, in `[airports] all`: a local flight
    /// ([`FlightPlan::local`]), whatever the table's filters.
    pub local: bool,
    pub prefile: bool,
    pub details: PlanDetails,
}

impl ListedPlan {
    pub fn of(plan: &FlightPlan) -> Self {
        Self {
            key: plan.key.clone(),
            callsign: plan.callsign.clone(),
            departure: plan.departure.clone(),
            eobt: eobt_text(&plan.details.departure_time),
            route: plan.route.clone(),
            arrival: plan.arrival.clone(),
            altitude: plan.altitude.clone(),
            dep_airport: plan.departs.as_deref().map(ids_ident),
            arr_airport: plan.arrives.as_deref().map(ids_ident),
            local: plan.local(),
            prefile: plan.prefile,
            details: plan.details.clone(),
        }
    }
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
    /// The flight plans `traffic` counts, by EOBT.
    #[serde(default)]
    pub flight_plans: Vec<FlightPlan>,
    pub pilots: usize,
    pub prefiles: usize,
}

impl FeedRead {
    pub fn new(feed: &Feed, matcher: &AirportMatcher, read_at: DateTime<Utc>) -> Self {
        let plans = flight_plans(feed, matcher, read_at);
        Self {
            read_at,
            online_atis: feed
                .atis
                .iter()
                .filter_map(|atis| atis.0.as_ref())
                .map(|atis| atis.callsign.clone())
                .collect(),
            traffic: count_traffic(&plans),
            flight_plans: plans,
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

/// A filed cruise altitude in hundreds of feet, three digits, however it was
/// filed (vzdv-work#70, the owner's rule): "350" for "35000", "FL350", "F350"
/// or "350", "095" for "9500" or "A095". It reads only the clear forms, in any
/// case and with spaces ignored: feet as four or five digits in whole hundreds,
/// and hundreds of feet as three digits, alone or after "FL", "F" or "A".
/// Anything else is shown as filed, in capitals, as it isn't one clear value:
/// "VFR/085", the block "350B370", "320000", "35050", "95", a metric level.
/// Empty for none or zero.
pub(crate) fn cruise_altitude(filed: &str) -> String {
    let filed = filed.split_whitespace().collect::<String>().to_uppercase();
    let number = |digits: &str| -> Option<u32> {
        digits
            .bytes()
            .all(|b| b.is_ascii_digit())
            .then_some(digits)
            .and_then(|digits| digits.parse().ok())
    };
    let hundreds = match filed
        .strip_prefix("FL")
        .or_else(|| filed.strip_prefix(['F', 'A']))
    {
        // a flight level, or an altitude in hundreds of feet
        Some(level) if level.len() == 3 => number(level),
        Some(_) => None,
        // hundreds of feet
        None if filed.len() == 3 => number(&filed),
        // feet, in whole hundreds
        None if (4..=5).contains(&filed.len()) => number(&filed)
            .filter(|feet| feet % 100 == 0)
            .map(|feet| feet / 100),
        None => None,
    };
    match hundreds {
        Some(0) => String::new(),
        Some(hundreds) => format!("{hundreds:03}"),
        // none, or a zero of any length
        None if filed.bytes().all(|b| b == b'0') => String::new(),
        None => filed,
    }
}

/// A flight plan's EOBT, its planned departure time (the feed's `deptime`,
/// HHMM in UTC), in minutes after midnight: exactly four ASCII digits once
/// trimmed, hours 00 to 23 and minutes 00 to 59 ("0000" is midnight). `None`
/// for anything else, as "2400", "1563", "930", "" or "abcd".
pub(crate) fn eobt_minutes(deptime: &str) -> Option<u32> {
    let deptime = deptime.trim();
    if deptime.len() != 4 || !deptime.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (hours, minutes): (u32, u32) = (deptime[..2].parse().ok()?, deptime[2..].parse().ok()?);
    (hours < 24 && minutes < 60).then_some(hours * 60 + minutes)
}

/// A flight plan's EOBT as the lists show it, "1530Z"; empty when it has no
/// valid one ([`eobt_minutes`]).
pub(crate) fn eobt_text(deptime: &str) -> String {
    eobt_minutes(deptime)
        .map(|eobt| format!("{:02}{:02}Z", eobt / 60, eobt % 60))
        .unwrap_or_default()
}

/// When an EOBT is, in minutes from a feed read (vzdv-work#84). The feed gives
/// it without a date, so it is read as its one time in the 24 h from 6 h
/// before the read to 18 h after: one up to 6 h earlier than the read is past,
/// also across midnight (read at 0100Z, 2330Z is 90 minutes ago), and one more
/// than 6 h earlier is tomorrow's.
pub(crate) fn eobt_offset(eobt: u32, read_at: DateTime<Utc>) -> i32 {
    let now = (read_at.hour() * 60 + read_at.minute()) as i32;
    let offset = (eobt as i32 - now).rem_euclid(1440);
    if offset >= 1080 {
        offset - 1440
    } else {
        offset
    }
}

/// The flight plans and prefiles departing or arriving at a config airport,
/// by EOBT. The one rule for the IDS's flight plans: the counts are counted
/// from this list, and the lists show it.
pub(crate) fn flight_plans(
    feed: &Feed,
    matcher: &AirportMatcher,
    read_at: DateTime<Utc>,
) -> Vec<FlightPlan> {
    let entries = feed
        .pilots
        .iter()
        .map(|entry| (entry, false))
        .chain(feed.prefiles.iter().map(|entry| (entry, true)));
    let mut plans: Vec<FlightPlan> = entries
        .filter_map(|(entry, prefile)| {
            let entry = entry.0.as_ref()?;
            let plan = entry.flight_plan.0.as_ref()?;
            let departure = text(&plan.departure).to_uppercase();
            let arrival = text(&plan.arrival).to_uppercase();
            let departs = matcher.find(&departure).map(str::to_string);
            let arrives = matcher.find(&arrival).map(str::to_string);
            if departs.is_none() && arrives.is_none() {
                return None;
            }
            let filed = if prefile {
                &entry.last_updated
            } else {
                &entry.logon_time
            };
            let filed = filed
                .0
                .as_deref()
                .and_then(|time| DateTime::parse_from_rfc3339(time.trim()).ok())
                .map(|time| time.to_utc());
            Some(FlightPlan {
                key: String::new(),
                callsign: text(&entry.callsign),
                departure,
                route: text(&plan.route)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
                arrival,
                altitude: cruise_altitude(&text(&plan.altitude)),
                prefile,
                filed,
                departs,
                arrives,
                details: PlanDetails::of(plan),
            })
        })
        .collect();
    // by EOBT, earliest first, each read in the 24 h around the read
    // ([`eobt_offset`]), until the lists can use a real filing time
    // (vzdv-work#84); ties by callsign, and those without a valid EOBT last, by
    // callsign; under the same callsign and EOBT, a pilot's before a prefile
    // (the sort is stable)
    let eobt = |plan: &FlightPlan| {
        eobt_minutes(&plan.details.departure_time).map(|eobt| eobt_offset(eobt, read_at))
    };
    plans.sort_by(|a, b| {
        let (a_eobt, b_eobt) = (eobt(a), eobt(b));
        (a_eobt.is_none(), a_eobt, a.callsign.as_str()).cmp(&(
            b_eobt.is_none(),
            b_eobt,
            b.callsign.as_str(),
        ))
    });
    let mut keys = HashSet::new();
    for plan in &mut plans {
        let callsign = if plan.callsign.is_empty() {
            "?"
        } else {
            plan.callsign.as_str()
        };
        let mut key = callsign.to_string();
        let mut n = 1;
        while !keys.insert(key.clone()) {
            n += 1;
            key = format!("{callsign} ({n})");
        }
        plan.key = key;
    }
    plans
}

/// Count the flight plans and prefiles touching each config airport.
pub(crate) fn count_traffic(plans: &[FlightPlan]) -> BTreeMap<String, Traffic> {
    let mut traffic: BTreeMap<String, Traffic> = BTreeMap::new();
    for plan in plans {
        if let Some(code) = &plan.departs {
            traffic.entry(code.clone()).or_default().departing += 1;
        }
        if let Some(code) = &plan.arrives {
            traffic.entry(code.clone()).or_default().arriving += 1;
        }
        if plan.prefile {
            for code in [&plan.departs, &plan.arrives]
                .into_iter()
                .flatten()
                .collect::<HashSet<_>>()
            {
                traffic.entry(code.clone()).or_default().prefiles += 1;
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
    /// The flight plans `current` counts.
    plans: Vec<FlightPlan>,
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
        self.plans = read.flight_plans.clone();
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

    /// The flight plans the counts count, by EOBT, or `None` while the
    /// feed can't be read, as the counts are unknown then.
    pub fn flight_plans(&self) -> Option<&[FlightPlan]> {
        self.readable.then_some(self.plans.as_slice())
    }

    /// The flight plans departing or arriving at an airport, by its config
    /// code, by EOBT: those its counts count, each once. `None` while the
    /// feed can't be read.
    pub fn plans_at(&self, code: &str) -> Option<Vec<AirportPlan>> {
        let plans = self.flight_plans()?;
        Some(
            plans
                .iter()
                .filter_map(|plan| {
                    let departs = plan.departs.as_deref() == Some(code);
                    let arrives = plan.arrives.as_deref() == Some(code);
                    (departs || arrives).then(|| AirportPlan {
                        key: plan.key.clone(),
                        callsign: plan.callsign.clone(),
                        departure: plan.departure.clone(),
                        eobt: eobt_text(&plan.details.departure_time),
                        route: plan.route.clone(),
                        arrival: plan.arrival.clone(),
                        altitude: plan.altitude.clone(),
                        departs,
                        arrives,
                        local: plan.local(),
                        prefile: plan.prefile,
                        details: plan.details.clone(),
                    })
                })
                .collect(),
        )
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use itertools::Itertools;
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

    /// Pilots and prefiles with their callsigns, routes and altitudes: UAL123
    /// twice (a pilot and a prefile), a prefile there and back without a route
    /// or an altitude, and a flight touching no config airport.
    fn named_feed() -> serde_json::Value {
        json!({
            "pilots": [
                {
                    "cid": 1, "name": "A PILOT", "callsign": "UAL123",
                    "flight_plan": {
                        "departure": "kden", "arrival": "KORD", "alternate": "KMDW",
                        "route": "  TOMSN6 TOMSN\n  J10   OBH ", "aircraft_short": "B738", "remarks": "/v/",
                        "altitude": "35000"
                    }
                },
                { "cid": 2, "callsign": "AAL1", "flight_plan": { "departure": "KCOS", "arrival": "K1V6", "route": null, "altitude": "a090" } },
                { "cid": 3, "callsign": "SWA9", "flight_plan": { "departure": "KLAX", "arrival": "KPHX", "route": "DCT" } },
            ],
            "prefiles": [
                { "cid": 4, "callsign": "N123", "flight_plan": { "departure": "KGXY", "arrival": "KGXY" } },
                { "cid": 5, "callsign": "UAL123", "flight_plan": { "departure": "KDEN", "arrival": "KLAX", "route": "DCT", "altitude": "FL370" } },
            ]
        })
    }

    /// Flight plans to KDEN with EOBTs (`deptime`) and filing times out of
    /// callsign order and out of each other's order: when the feed says each
    /// was filed, and some without one or the other.
    fn filed_feed() -> serde_json::Value {
        let entry = |callsign: &str, deptime: Option<&str>, times: serde_json::Value| {
            let mut entry = json!({
                "cid": 1, "callsign": callsign,
                "flight_plan": { "departure": "KORD", "arrival": "KDEN", "route": "DCT" }
            });
            if let Some(deptime) = deptime {
                entry["flight_plan"]["deptime"] = json!(deptime);
            }
            for (field, time) in times.as_object().unwrap() {
                entry[field] = time.clone();
            }
            entry
        };
        json!({
            "pilots": [
                // a pilot's last_updated is its last position, not when it filed
                entry("AAL1", Some("1830"), json!({ "logon_time": "2026-12-19T03:10:05.1Z", "last_updated": "2026-12-19T00:00:00Z" })),
                // no fraction of a second: earlier than .1, not later
                entry("UAL9", None, json!({ "logon_time": "2026-12-19T03:10:05Z", "last_updated": "2026-12-19T04:00:00Z" })),
                // the same time as AAL1, written with more digits
                entry("DAL2", Some(" 1830 "), json!({ "logon_time": "2026-12-19T03:10:05.1000000Z" })),
                entry("SKW4", Some("1700"), json!({ "logon_time": "not a time" })),
                entry("FFT5", Some("1800"), json!({})),
            ],
            "prefiles": [
                entry("N123", Some("2400"), json!({ "last_updated": "2026-12-19T01:00:00.1234567Z" })),
                // a prefile has no logon time; were one there, it wouldn't count
                entry("JBU6", Some("0130"), json!({ "logon_time": "2026-12-19T00:00:00Z" })),
            ]
        })
    }

    /// By EOBT, earliest first (vzdv-work#84), not in the order they were
    /// filed: read at 1800Z, SKW4's 1700Z is an hour past and first, and
    /// JBU6's 0130Z is tomorrow's; ties by callsign, and those without a valid
    /// EOBT last, by callsign. Each shows its EOBT as "HHMMZ", or nothing.
    /// When each was filed is still read, as near as the feed tells: a
    /// prefile's `last_updated`, a connected pilot's `logon_time`.
    #[test]
    fn flight_plans_are_listed_by_eobt_not_in_the_order_they_were_filed() {
        let read = read(filed_feed(), time(0));
        let keys: Vec<&str> = read.flight_plans.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(
            keys,
            ["SKW4", "FFT5", "AAL1", "DAL2", "JBU6", "N123", "UAL9"]
        );
        let listed: Vec<ListedPlan> = read.flight_plans.iter().map(ListedPlan::of).collect();
        let eobts: Vec<&str> = listed.iter().map(|p| p.eobt.as_str()).collect();
        assert_eq!(eobts, ["1700Z", "1800Z", "1830Z", "1830Z", "0130Z", "", ""]);
        let filed = |key: &str| {
            read.flight_plans
                .iter()
                .find(|p| p.key == key)
                .unwrap()
                .filed
        };
        let at = |stamp: &str| Some(DateTime::parse_from_rfc3339(stamp).unwrap().to_utc());
        assert_eq!(filed("N123"), at("2026-12-19T01:00:00.1234567Z"));
        assert_eq!(filed("UAL9"), at("2026-12-19T03:10:05Z"));
        assert_eq!(filed("AAL1"), at("2026-12-19T03:10:05.1Z"));
        assert_eq!(filed("DAL2"), filed("AAL1"));
        for key in ["FFT5", "JBU6", "SKW4"] {
            assert_eq!(filed(key), None, "{key}");
        }
        // the same order and EOBTs on the airport's page
        let mut state = TrafficState::default();
        state.update(&read, TimeDelta::minutes(30));
        let den: Vec<(String, String)> = state
            .plans_at("DEN")
            .unwrap()
            .into_iter()
            .map(|p| (p.key, p.eobt))
            .collect();
        assert_eq!(
            den,
            keys.iter()
                .zip(eobts)
                .map(|(key, eobt)| (key.to_string(), eobt.to_string()))
                .collect::<Vec<_>>()
        );
        // a read cached before this change has no times, and still reads
        let mut cached = serde_json::to_value(&read).unwrap();
        for plan in cached["flight_plans"].as_array_mut().unwrap() {
            plan.as_object_mut().unwrap().remove("filed");
        }
        let cached: FeedRead = serde_json::from_value(cached).unwrap();
        assert!(cached.flight_plans.iter().all(|p| p.filed.is_none()));
    }

    /// An EOBT is the feed's `deptime` as exactly four digits, HHMM in UTC, once
    /// trimmed; the lists show it as "HHMMZ", and nothing for anything else.
    #[test]
    fn an_eobt_is_four_digits_hhmm_shown_as_hhmmz() {
        for (deptime, minutes, shown) in [
            ("0000", Some(0), "0000Z"),
            ("0005", Some(5), "0005Z"),
            ("1530", Some(930), "1530Z"),
            (" 1530 ", Some(930), "1530Z"),
            ("2359", Some(1439), "2359Z"),
            ("2400", None, ""),
            ("1563", None, ""),
            ("930", None, ""),
            ("", None, ""),
            ("abcd", None, ""),
            ("15:30", None, ""),
            ("15301", None, ""),
            ("+930", None, ""),
            ("-930", None, ""),
            ("1 30", None, ""),
            ("\u{ff11}\u{ff15}\u{ff13}\u{ff10}", None, ""),
        ] {
            assert_eq!(eobt_minutes(deptime), minutes, "{deptime:?}");
            assert_eq!(eobt_text(deptime), shown, "{deptime:?}");
        }
    }

    /// The keys of a feed read's flight plans to KDEN, in its order: pilots
    /// and prefiles by callsign and `deptime`, read at `read_at` ("HH:MM") UTC.
    fn eobt_order(
        read_at: &str,
        pilots: &[(&str, &str)],
        prefiles: &[(&str, &str)],
    ) -> Vec<String> {
        let entries = |entries: &[(&str, &str)]| -> Vec<serde_json::Value> {
            entries
                .iter()
                .map(|(callsign, deptime)| {
                    json!({ "cid": 1, "callsign": callsign, "flight_plan": {
                        "departure": "KORD", "arrival": "KDEN", "deptime": deptime } })
                })
                .collect()
        };
        let read_at = DateTime::parse_from_rfc3339(&format!("2026-12-19T{read_at}:30Z"))
            .unwrap()
            .to_utc();
        let feed = json!({ "pilots": entries(pilots), "prefiles": entries(prefiles) });
        read(feed, read_at)
            .flight_plans
            .into_iter()
            .map(|p| p.key)
            .collect()
    }

    /// The day rule (vzdv-work#84): the feed's EOBT has no date, so it is read
    /// as its one time in the 24 h from 6 h before the read to 18 h after.
    #[test]
    fn an_eobt_is_read_in_the_24_h_from_6_h_before_the_read() {
        let at = |time: &str| {
            DateTime::parse_from_rfc3339(&format!("2026-12-19T{time}:00Z"))
                .unwrap()
                .to_utc()
        };
        let offset =
            |eobt: &str, read_at: &str| eobt_offset(eobt_minutes(eobt).unwrap(), at(read_at));
        // now, ahead, and up to 6 h past
        assert_eq!(offset("1800", "18:00"), 0);
        assert_eq!(offset("1900", "18:00"), 60);
        assert_eq!(offset("1600", "18:00"), -120);
        assert_eq!(offset("1200", "18:00"), -360);
        // more than 6 h earlier: tomorrow's, the latest there is
        assert_eq!(offset("1159", "18:00"), 1079);
        // across midnight both ways
        assert_eq!(offset("2330", "01:00"), -90);
        assert_eq!(offset("0030", "23:50"), 40);
        assert_eq!(offset("2355", "23:50"), 5);
        assert_eq!(offset("1800", "00:00"), -360);
        assert_eq!(offset("1759", "00:00"), 1079);
        // the read's seconds don't count, only its minute
        assert_eq!(eobt_offset(0, at("23:59") + TimeDelta::seconds(59)), 1);
    }

    /// Around midnight, by the day rule: read at 2350Z, a plan for 0030Z
    /// departs just after midnight, after those for 2355Z; read at 0100Z,
    /// 2330Z was 90 minutes ago and goes first.
    #[test]
    fn flight_plans_are_listed_by_eobt_across_midnight() {
        assert_eq!(
            eobt_order(
                "23:50",
                &[
                    ("AAL1", "0030"),
                    ("BAW2", "2355"),
                    ("CAL3", "2340"),
                    ("DAL4", "0005")
                ],
                &[]
            ),
            ["CAL3", "BAW2", "DAL4", "AAL1"]
        );
        assert_eq!(
            eobt_order(
                "01:00",
                &[
                    ("AAL1", "0200"),
                    ("BAW2", "2330"),
                    ("CAL3", "0100"),
                    ("DAL4", "0030")
                ],
                &[]
            ),
            ["BAW2", "DAL4", "CAL3", "AAL1"]
        );
    }

    /// A plan 2 h past its EOBT goes first; one more than 6 h past is read as
    /// tomorrow's and goes last, before those without a valid EOBT.
    #[test]
    fn a_late_flight_plan_goes_first_and_one_more_than_6_h_late_is_tomorrows() {
        assert_eq!(
            eobt_order(
                "18:00",
                &[("AAL1", "1900"), ("BAW2", "1600"), ("CAL3", "1800")],
                &[]
            ),
            ["BAW2", "CAL3", "AAL1"]
        );
        assert_eq!(
            eobt_order(
                "18:00",
                &[
                    ("AAL1", "1159"),
                    ("BAW2", "1200"),
                    ("CAL3", "2359"),
                    ("DAL4", "1158"),
                    ("EAL5", "")
                ],
                &[]
            ),
            ["BAW2", "CAL3", "DAL4", "AAL1", "EAL5"]
        );
    }

    /// Without a valid EOBT, missing or not four digits HHMM, last, by
    /// callsign; the same EOBT, by callsign; under the same callsign and EOBT,
    /// a pilot's before a prefile, and keys are given in the lists' order.
    #[test]
    fn flight_plans_without_an_eobt_go_last_and_ties_go_by_callsign() {
        let plan = |callsign: &str, deptime: serde_json::Value| json!({ "callsign": callsign, "flight_plan": { "departure": "KDEN", "arrival": "KORD", "deptime": deptime } });
        let feed = json!({ "pilots": [
            plan("ZZZ9", json!("1900")),
            plan("UAL2", json!("2400")),
            plan("SWA5", json!("abcd")),
            plan("FFT7", json!("930")),
            plan("DAL3", json!(1530)),
            plan("BAW4", json!(null)),
            { "callsign": "AAL6", "flight_plan": { "departure": "KDEN", "arrival": "KORD" } },
            plan("JBU8", json!("1563")),
            plan("EAL1", json!("")),
        ] });
        let plans = read(feed, time(0)).flight_plans;
        let keys: Vec<&str> = plans.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "ZZZ9", "AAL6", "BAW4", "DAL3", "EAL1", "FFT7", "JBU8", "SWA5", "UAL2"
            ]
        );
        // nothing to show, a dash on the page
        let eobts: Vec<String> = plans.iter().map(|p| ListedPlan::of(p).eobt).collect();
        assert_eq!(eobts[0], "1900Z");
        assert!(eobts[1..].iter().all(String::is_empty), "{eobts:?}");
        // the same EOBT: by callsign
        assert_eq!(
            eobt_order(
                "18:00",
                &[
                    ("UAL2", "1530"),
                    ("AAL1", "1530"),
                    ("DAL3", "1530"),
                    ("BAW4", "1529")
                ],
                &[]
            ),
            ["BAW4", "AAL1", "DAL3", "UAL2"]
        );
        // under the same callsign and EOBT, the pilot first; the key "UAL1 (2)" goes to the
        // second in the list, so to a prefile with an earlier EOBT, the pilot
        for (prefile_eobt, expected) in [
            ("1530", [("UAL1", false), ("UAL1 (2)", true)]),
            ("1500", [("UAL1", true), ("UAL1 (2)", false)]),
        ] {
            let feed = json!({
                "pilots": [plan("UAL1", json!("1530"))],
                "prefiles": [plan("UAL1", json!(prefile_eobt))],
            });
            let plans: Vec<(String, bool)> = read(feed, time(0))
                .flight_plans
                .into_iter()
                .map(|p| (p.key, p.prefile))
                .collect();
            let expected: Vec<(String, bool)> = expected
                .iter()
                .map(|(key, prefile)| (key.to_string(), *prefile))
                .collect();
            assert_eq!(plans, expected, "{prefile_eobt}");
        }
    }

    /// Without EOBTs (none in this feed), by callsign.
    #[test]
    fn flight_plans_are_listed_with_callsign_departure_arrival_altitude_and_route() {
        let read = read(named_feed(), time(0));
        let plan = |key: &str,
                    callsign: &str,
                    route: &str,
                    altitude: &str,
                    prefile,
                    (departure, departs): (&str, Option<&str>),
                    (arrival, arrives): (&str, Option<&str>)| FlightPlan {
            key: key.to_string(),
            callsign: callsign.to_string(),
            departure: departure.to_string(),
            route: route.to_string(),
            arrival: arrival.to_string(),
            altitude: altitude.to_string(),
            prefile,
            filed: None,
            departs: departs.map(str::to_string),
            arrives: arrives.map(str::to_string),
            details: PlanDetails::default(),
        };
        assert_eq!(
            read.flight_plans,
            [
                plan(
                    "AAL1",
                    "AAL1",
                    "",
                    "090",
                    false,
                    ("KCOS", Some("COS")),
                    ("K1V6", Some("1V6"))
                ),
                plan(
                    "N123",
                    "N123",
                    "",
                    "",
                    true,
                    ("KGXY", Some("GXY")),
                    ("KGXY", Some("GXY"))
                ),
                // the route on one line, the altitude one way; a second flight plan under a
                // callsign gets its own key
                FlightPlan {
                    details: PlanDetails {
                        aircraft_type: "B738".to_string(),
                        alternate: "KMDW".to_string(),
                        remarks: "/v/".to_string(),
                        ..PlanDetails::default()
                    },
                    ..plan(
                        "UAL123",
                        "UAL123",
                        "TOMSN6 TOMSN J10 OBH",
                        "350",
                        false,
                        ("KDEN", Some("DEN")),
                        ("KORD", None)
                    )
                },
                plan(
                    "UAL123 (2)",
                    "UAL123",
                    "DCT",
                    "370",
                    true,
                    ("KDEN", Some("DEN")),
                    ("KLAX", None)
                ),
            ]
        );
        // the overview's list: the IDS identifiers, and nothing about the pilot beyond the callsign
        let listed: Vec<ListedPlan> = read.flight_plans.iter().map(ListedPlan::of).collect();
        let sides = |plan: &ListedPlan| (plan.dep_airport.clone(), plan.arr_airport.clone());
        let ident = |ident: &str| Some(ident.to_string());
        assert_eq!(sides(&listed[0]), (ident("KCOS"), ident("1V6")));
        // there and back: the same airport on both sides
        assert_eq!(sides(&listed[1]), (ident("KGXY"), ident("KGXY")));
        // local (vzdv-work#85): both ends among the config airports, as COS to 1V6 and the there and back
        // at GXY; not with one end outside them
        let local: Vec<(&str, bool)> = listed.iter().map(|p| (p.key.as_str(), p.local)).collect();
        assert_eq!(
            local,
            [
                ("AAL1", true),
                ("N123", true),
                ("UAL123", false),
                ("UAL123 (2)", false)
            ]
        );
        assert_eq!(
            serde_json::to_value(&listed[2]).unwrap(),
            json!({
                "key": "UAL123", "callsign": "UAL123", "departure": "KDEN", "eobt": "",
                "route": "TOMSN6 TOMSN J10 OBH", "arrival": "KORD", "altitude": "350",
                "dep_airport": "KDEN", "arr_airport": null, "local": false, "prefile": false,
                "details": {
                    "flight_rules": "", "aircraft_type": "B738", "equipment_suffix": "",
                    "equipment_codes": "", "alternate": "KMDW", "cruise_tas": "",
                    "departure_time": "", "enroute_time": "", "fuel_time": "", "remarks": "/v/",
                    "beacon_code": ""
                }
            })
        );
        let mut state = TrafficState::default();
        state.update(&read, TimeDelta::minutes(30));
        // the same on an airport's page, from either end
        let local_at = |code: &str| -> Vec<(String, bool)> {
            let plans = state.plans_at(code).unwrap();
            plans.into_iter().map(|p| (p.key, p.local)).collect()
        };
        assert_eq!(local_at("COS"), [("AAL1".to_string(), true)]);
        assert_eq!(local_at("1V6"), [("AAL1".to_string(), true)]);
        assert_eq!(
            local_at("DEN"),
            [
                ("UAL123".to_string(), false),
                ("UAL123 (2)".to_string(), false)
            ]
        );
        let gxy = state.plans_at("GXY").unwrap();
        assert_eq!(
            serde_json::to_value(&gxy).unwrap(),
            json!([{
                "key": "N123", "callsign": "N123", "departure": "KGXY", "eobt": "", "route": "",
                "arrival": "KGXY", "altitude": "", "departs": true, "arrives": true, "local": true, "prefile": true,
                "details": serde_json::to_value(PlanDetails::default()).unwrap()
            }])
        );
    }

    /// A flight plan's card (vzdv-work#71): the rest of the plan as filed,
    /// empty where the plan has no value, and nothing about the pilot.
    #[test]
    fn flight_plans_carry_the_rest_of_the_plan_for_their_card() {
        let feed = json!({
            "pilots": [{
                "cid": 1234567, "name": "Jane Pilot KDEN", "callsign": "UAL1234", "server": "USA-EAST",
                "pilot_rating": 1, "latitude": 39.86, "longitude": -104.67, "altitude": 5434,
                "groundspeed": 0, "transponder": "1200", "heading": 80,
                "flight_plan": {
                    "flight_rules": "I", "aircraft": "B738/M-SDE2E3FGHIRWXY/LB1",
                    "aircraft_faa": "B738/L", "aircraft_short": "B738",
                    "departure": "KDEN", "arrival": "KSFO", "alternate": " koak ",
                    "cruise_tas": "453", "altitude": "35000", "deptime": "1830",
                    "enroute_time": "0215", "fuel_time": "0400",
                    "remarks": "PBN/A1B1C1D1L1O1S1 DOF/261219 RMK/TCAS /V/",
                    "route": "TOMSN6 TOMSN/N0453F350 J10 OBH",
                    "revision_id": 3, "assigned_transponder": "4521"
                },
                "logon_time": "2026-12-19T17:00:00Z"
            }],
            "prefiles": [
                // a VFR prefile that gives only an FAA type, a field that isn't text, no remarks and
                // no beacon code
                { "cid": 7654321, "name": "Joe Prefiler", "callsign": "N123", "flight_plan": {
                    "flight_rules": "V", "aircraft_faa": "C172/G", "departure": "KGXY",
                    "arrival": "KGXY", "altitude": 9500, "route": "", "assigned_transponder": "0000" } },
            ]
        });
        let read = read(feed, time(0));
        let plan = |key: &str| read.flight_plans.iter().find(|p| p.key == key).unwrap();
        assert_eq!(
            plan("UAL1234").details,
            PlanDetails {
                flight_rules: "IFR".to_string(),
                aircraft_type: "B738".to_string(),
                equipment_suffix: "L".to_string(),
                equipment_codes: "M-SDE2E3FGHIRWXY/LB1".to_string(),
                alternate: "KOAK".to_string(),
                cruise_tas: "453".to_string(),
                departure_time: "1830".to_string(),
                enroute_time: "0215".to_string(),
                fuel_time: "0400".to_string(),
                remarks: "PBN/A1B1C1D1L1O1S1 DOF/261219 RMK/TCAS /V/".to_string(),
                beacon_code: "4521".to_string(),
            }
        );
        // the speed and level group left as filed, and the altitude written as the table writes it
        assert_eq!(plan("UAL1234").route, "TOMSN6 TOMSN/N0453F350 J10 OBH");
        assert_eq!(plan("UAL1234").altitude, "350");
        assert_eq!(plan("N123").altitude, "");
        assert_eq!(
            plan("N123").details,
            PlanDetails {
                flight_rules: "VFR".to_string(),
                aircraft_type: "C172".to_string(),
                equipment_suffix: "G".to_string(),
                ..PlanDetails::default()
            }
        );
        // the lists' data: the plan, whether it is a prefile, and nothing about the pilot
        let mut state = TrafficState::default();
        state.update(&read, TimeDelta::minutes(30));
        let listed: Vec<ListedPlan> = read.flight_plans.iter().map(ListedPlan::of).collect();
        let at_gxy = state.plans_at("GXY").unwrap();
        assert_eq!(listed[0].details, plan("UAL1234").details);
        assert_eq!(listed[0].altitude, "350");
        assert_eq!((listed[0].prefile, listed[1].prefile), (false, true));
        assert!(at_gxy[0].prefile);
        for json in [
            serde_json::to_string(&listed).unwrap(),
            serde_json::to_string(&state.plans_at("DEN").unwrap()).unwrap(),
            serde_json::to_string(&at_gxy).unwrap(),
        ] {
            for pilot in ["1234567", "7654321", "Jane", "Joe", "cid", "name"] {
                assert!(!json.contains(pilot), "{pilot} in {json}");
            }
        }
        // a read cached before this change has no details, and still reads
        let mut cached = serde_json::to_value(&read).unwrap();
        for plan in cached["flight_plans"].as_array_mut().unwrap() {
            plan.as_object_mut().unwrap().remove("details");
        }
        let cached: FeedRead = serde_json::from_value(cached).unwrap();
        assert!(
            cached
                .flight_plans
                .iter()
                .all(|p| p.details == PlanDetails::default())
        );
    }

    #[test]
    fn the_equipment_suffix_is_the_code_after_the_faa_type() {
        for (faa, aircraft, suffix) in [
            ("B738/L", "B738", "L"),
            ("H/B744/L", "B744", "L"),
            ("H/B744", "B744", ""),
            ("C172", "C172", ""),
            ("", "", ""),
        ] {
            let parts = (aircraft.to_string(), suffix.to_string());
            assert_eq!(faa_type(faa), parts, "{faa}");
        }
    }

    /// The filed altitude in hundreds of feet whichever way it was filed, or
    /// as filed when it isn't one clear value (vzdv-work#70, the owner's rule).
    #[test]
    fn a_filed_altitude_is_written_one_way() {
        for (filed, shown) in [
            // feet, in whole hundreds
            ("35000", "350"),
            ("37000", "370"),
            ("18000", "180"),
            ("17500", "175"),
            ("10500", "105"),
            (" 10500 ", "105"),
            ("9500", "095"),
            ("7000", "070"),
            ("09500", "095"),
            // a flight level or an altitude in hundreds of feet, any case, spaces ignored
            ("FL350", "350"),
            ("FL370", "370"),
            ("fl 350", "350"),
            ("F370", "370"),
            ("FL070", "070"),
            ("A090", "090"),
            ("a095", "095"),
            // hundreds of feet
            ("370", "370"),
            ("120", "120"),
            ("090", "090"),
            // none, or zero
            ("", ""),
            ("  ", ""),
            ("0", ""),
            ("000", ""),
            ("FL000", ""),
            // not one clear value: as filed, in capitals
            ("VFR/085", "VFR/085"),
            ("vfr/135", "VFR/135"),
            ("VFR", "VFR"),
            ("350B370", "350B370"),
            ("320000", "320000"),
            ("35050", "35050"),
            ("95", "95"),
            ("FL35", "FL35"),
            ("FL3500", "FL3500"),
            ("A9000", "A9000"),
            ("S1130", "S1130"),
            ("M0840", "M0840"),
            ("FL", "FL"),
            ("+350", "+350"),
        ] {
            assert_eq!(cruise_altitude(filed), shown, "{filed:?}");
        }
        // as the feed gives it: a string, or nothing
        let read = read(
            json!({ "pilots": [
                { "callsign": "A1", "flight_plan": { "departure": "KDEN", "arrival": "KORD", "altitude": "37000" } },
                { "callsign": "A2", "flight_plan": { "departure": "KDEN", "arrival": "KORD", "altitude": null } },
                { "callsign": "A3", "flight_plan": { "departure": "KDEN", "arrival": "KORD", "altitude": 37000 } },
                { "callsign": "A4", "flight_plan": { "departure": "KDEN", "arrival": "KORD" } },
            ] }),
            time(0),
        );
        let altitudes: Vec<&str> = read
            .flight_plans
            .iter()
            .map(|p| p.altitude.as_str())
            .collect();
        assert_eq!(altitudes, ["370", "", "", ""]);
    }

    /// Every airport's list holds the flight plans its counts count: its
    /// departures and arrivals, no more and no fewer.
    #[test]
    fn the_lists_hold_what_the_counts_count() {
        for feed in [sample_feed(), named_feed(), filed_feed()] {
            let read = read(feed, time(0));
            let mut state = TrafficState::default();
            state.update(&read, TimeDelta::minutes(30));
            for code in [
                "1V6", "BDU", "CFO", "COS", "DEN", "EIK", "FLY", "GXY", "LMO",
            ] {
                let counts = state.counts(code);
                let plans = state.plans_at(code).unwrap();
                let departing = plans.iter().filter(|p| p.departs).count() as u32;
                let arriving = plans.iter().filter(|p| p.arrives).count() as u32;
                assert_eq!(Some(departing), counts.departures, "{code}");
                assert_eq!(Some(arriving), counts.arrivals, "{code}");
                // each once, in the order of the overview's list
                let keys: Vec<&str> = plans.iter().map(|p| p.key.as_str()).collect();
                assert!(keys.iter().all_unique(), "{code}");
                let order: Vec<usize> = keys
                    .iter()
                    .map(|key| {
                        read.flight_plans
                            .iter()
                            .position(|p| p.key == *key)
                            .unwrap()
                    })
                    .collect();
                assert!(order.is_sorted(), "{code}");
            }
            // the overview's list holds each flight plan once
            let keys: HashSet<&str> = read.flight_plans.iter().map(|p| p.key.as_str()).collect();
            assert_eq!(keys.len(), read.flight_plans.len());
        }
        // the sample's flight plans all file "TEST1": each still has its own key
        let read = read(sample_feed(), time(0));
        assert_eq!(
            read.flight_plans
                .iter()
                .map(|p| p.key.as_str())
                .collect::<Vec<_>>(),
            ["TEST1", "TEST1 (2)", "TEST1 (3)", "TEST1 (4)", "TEST1 (5)"]
        );
    }

    #[test]
    fn the_lists_are_unknown_until_the_feed_is_read_and_while_it_cannot_be() {
        let mut state = TrafficState::default();
        assert!(state.flight_plans().is_none() && state.plans_at("GXY").is_none());
        state.update(&read(named_feed(), time(0)), TimeDelta::minutes(30));
        assert_eq!(state.flight_plans().map(<[_]>::len), Some(4));
        assert_eq!(state.plans_at("BDU"), Some(Vec::new()));
        state.feed_unreadable();
        assert!(state.flight_plans().is_none() && state.plans_at("GXY").is_none());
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
