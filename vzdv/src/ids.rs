use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

use crate::{
    aviation::{AirportWeather, WeatherConditions, is_variable_wind},
    sql::Atis,
};

const NO_METAR: &str = "No METAR available";
const NO_WIND: &str = "METAR has no wind";
const NO_VISIBILITY: &str = "METAR has no visibility";
const NO_SKY: &str = "METAR has no sky condition or cloud height";
const NO_RULE: &str = "No rule matches the current weather";
/// Instead of [`NO_RULE`] at an airport whose SOP gives no flow for a variable
/// wind (see [`CombinedProcedure::sop_has_no_variable_wind_rule`]).
const VARIABLE_WIND_NO_SOP_RULE: &str = "Variable wind: SOP gives no rule";

/// What a weather-based flow is chosen from.
#[derive(Debug, Clone, Copy)]
struct FlowWeather {
    wind: (u16, u8, u8),
    conditions: WeatherConditions,
}

/// The wind and flight rules from the METAR, or what's missing: the flow
/// can't be estimated from incomplete weather.
fn flow_weather(weather: Option<&AirportWeather>) -> Result<FlowWeather, &'static str> {
    let weather = weather.ok_or(NO_METAR)?;
    let wind = weather.wind.ok_or(NO_WIND)?;
    let conditions = weather.conditions.ok_or(if weather.visibility.is_none() {
        NO_VISIBILITY
    } else {
        NO_SKY
    })?;
    Ok(FlowWeather { wind, conditions })
}

/// The kind of ATIS a vATIS station broadcasts.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize, sqlx::Type,
)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub enum AtisType {
    Combined,
    Departure,
    Arrival,
}

impl AtisType {
    /// Callsign vATIS connects to VATSIM with for this ATIS.
    pub fn callsign(self, facility: &str) -> String {
        match self {
            Self::Combined => format!("{facility}_ATIS"),
            Self::Departure => format!("{facility}_D_ATIS"),
            Self::Arrival => format!("{facility}_A_ATIS"),
        }
    }
}

/// Where a resolved flow came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FlowSource {
    /// The preset of an online vATIS.
    Atis,
    /// Matched to another airport's current flow (`tryMatch`).
    Matched,
    /// Estimated from the weather using the configured rules.
    Weather,
}

/// One side (departures or arrivals) of an airport's flow.
#[derive(Debug, Clone, PartialEq)]
pub struct FlowSide {
    /// The flow as its vATIS preset names it, which is what the IDS shows: the
    /// `ids.json` flow the ATIS preset or the wind rule chose. For a converging
    /// arrival flow, that flow, never the variant whose runways it has.
    pub name: String,
    /// For an arrival flow with variants, the variant shown: the `ids.json` flow
    /// whose runways and gates `rwys` holds (see [`SplitFlow::variants`]).
    pub variant: Option<String>,
    /// Runway → departure corridors or arrival gates and STARs (empty lists for combined airports).
    pub rwys: HashMap<String, Vec<String>>,
    pub source: FlowSource,
}

impl FlowSide {
    /// The `ids.json` flow whose runways this side has: its variant, or the flow itself.
    pub fn shown_flow(&self) -> &str {
        self.variant.as_deref().unwrap_or(&self.name)
    }
}

/// An airport's current flow. Either side may be missing if it couldn't be determined.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ResolvedFlow {
    pub dep: Option<FlowSide>,
    pub arr: Option<FlowSide>,
    /// Problems hit while resolving, e.g. an unknown ATIS preset or missing weather.
    pub issues: Vec<String>,
}

impl ResolvedFlow {
    pub fn dep_name(&self) -> Option<&str> {
        self.dep.as_ref().map(|side| side.name.as_str())
    }

    pub fn arr_name(&self) -> Option<&str> {
        self.arr.as_ref().map(|side| side.name.as_str())
    }

    fn issue(&mut self, issue: impl Into<String>) {
        let issue = issue.into();
        if !self.issues.contains(&issue) {
            self.issues.push(issue);
        }
    }

    fn with_combined(mut self, flow: &Flow, source: FlowSource) -> Self {
        let side = |rwys: &[String]| FlowSide {
            name: flow.name.clone(),
            variant: None,
            rwys: rwys_to_map(rwys),
            source,
        };
        self.dep = Some(side(&flow.dep_rwys));
        self.arr = Some(side(&flow.arr_rwys));
        self
    }
}

#[derive(Deserialize, Debug, Clone)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum AirportProcedure {
    Combined(CombinedProcedure),
    Split(SplitProcedure),
}

impl AirportProcedure {
    /// Resolve the airport's current flow.
    ///
    /// An online ATIS's preset wins. Otherwise the flow is matched to the
    /// reference airport's flow in `current` (`tryMatch`), or estimated from
    /// the weather. Passing no ATIS gives the weather-based suggestion.
    pub fn resolve(
        &self,
        icao: &str,
        weather: Option<&AirportWeather>,
        atis: &[Atis],
        current: &HashMap<String, ResolvedFlow>,
    ) -> ResolvedFlow {
        match self {
            Self::Combined(proc) => proc.resolve(icao, weather, atis, current),
            Self::Split(proc) => proc.resolve(icao, weather, atis),
        }
    }

    /// The airport whose flow this one tries to match, if any.
    pub fn try_match_icao(&self) -> Option<&str> {
        match self {
            Self::Combined(proc) => proc.try_match.as_ref().map(|t| t.icao.as_str()),
            Self::Split(_) => None,
        }
    }

    /// Wind bounds of every rule, for config validation.
    pub(crate) fn rule_bounds(
        &self,
    ) -> Vec<(Option<&WindDirectionBounds>, Option<&WindSpeedBounds>)> {
        match self {
            Self::Combined(proc) => proc
                .rules
                .iter()
                .map(|r| (r.direction_bounds.as_ref(), r.speed_bounds.as_ref()))
                .collect(),
            Self::Split(proc) => proc
                .rules
                .iter()
                .map(|r| (r.direction_bounds.as_ref(), r.speed_bounds.as_ref()))
                .collect(),
        }
    }
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CombinedProcedure {
    pub flows: HashMap<String, Flow>,
    pub rules: Vec<FlowRule>,
    pub try_match: Option<TryMatchProcedure>,
    /// The airport's SOP chooses the flow by the wind's direction alone and says
    /// nothing about a variable wind (KPUB: PUB ATCT SOP 7110.71106A, 5-3). When
    /// a variable wind above calm then matches no rule, the IDS says so
    /// ([`VARIABLE_WIND_NO_SOP_RULE`]) instead of [`NO_RULE`]. No flow is guessed.
    #[serde(default)]
    pub sop_has_no_variable_wind_rule: bool,
}

impl CombinedProcedure {
    fn resolve(
        &self,
        icao: &str,
        weather: Option<&AirportWeather>,
        atis: &[Atis],
        current: &HashMap<String, ResolvedFlow>,
    ) -> ResolvedFlow {
        let mut resolved = ResolvedFlow::default();
        if let Some(atis) = find_atis(atis, icao, AtisType::Combined) {
            match self.flows.get(&atis.preset) {
                Some(flow) => return resolved.with_combined(flow, FlowSource::Atis),
                None => resolved.issue(format!("ATIS preset '{}' is not configured", atis.preset)),
            }
        }
        let weather = match flow_weather(weather) {
            Ok(weather) => weather,
            Err(issue) => {
                resolved.issue(issue);
                return resolved;
            }
        };
        if let Some(flow) = self.matched_flow(&weather, current) {
            return resolved.with_combined(flow, FlowSource::Matched);
        }
        match find_matching_rule(&self.rules, &weather)
            .and_then(|rule| self.flows.get(&rule.use_flow))
        {
            Some(flow) => resolved.with_combined(flow, FlowSource::Weather),
            None => {
                let variable = is_variable_above_calm(weather.wind);
                resolved.issue(if variable && self.sop_has_no_variable_wind_rule {
                    VARIABLE_WIND_NO_SOP_RULE
                } else {
                    NO_RULE
                });
                resolved
            }
        }
    }

    /// The local flow mapped to the reference airport's current departure
    /// flow, if the wind allows it: under `matchWhenWindLt` and, with
    /// `matchWhenTailwind`, a tailwind on the flow's arrival runways within
    /// its limit.
    fn matched_flow(
        &self,
        weather: &FlowWeather,
        current: &HashMap<String, ResolvedFlow>,
    ) -> Option<&Flow> {
        let try_match = self.try_match.as_ref()?;
        let wind_kts = u32::from(weather.wind.1.max(weather.wind.2));
        if try_match
            .match_when_wind_lt
            .is_some_and(|limit| wind_kts >= limit)
        {
            return None;
        }
        let reference = current.get(&try_match.icao)?.dep_name()?;
        let local = try_match
            .match_flows
            .get(reference)?
            .for_conditions(&weather.conditions);
        let flow = self.flows.get(local)?;
        if let Some(limit) = &try_match.match_when_tailwind
            && !limit.allows(flow, weather.wind)
        {
            return None;
        }
        Some(flow)
    }
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DepCorridor {
    pub direction: String,
    pub gates: Vec<String>,
}

/// An arrival gate, named for the direction arrivals come from (`NE`, `SE`, ...).
#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArrGate {
    /// The STARs that come in through this gate.
    pub stars: Vec<String>,
}

/// What an entry of an arrival flow's runway list names: a gate, which brings all
/// of its STARs to that runway, or a single STAR of a gate. Returns the gate and the
/// STARs the entry brings, or `None` when it names neither.
pub fn arr_entry<'a>(
    arr_gates: &'a HashMap<String, ArrGate>,
    entry: &str,
) -> Option<(&'a str, Vec<&'a str>)> {
    if let Some((gate, info)) = arr_gates.get_key_value(entry) {
        return Some((
            gate.as_str(),
            info.stars.iter().map(String::as_str).collect(),
        ));
    }
    arr_gates.iter().find_map(|(gate, info)| {
        let star = info.stars.iter().find(|star| *star == entry)?;
        Some((gate.as_str(), vec![star.as_str()]))
    })
}

/// One row of an arrival flow's gate table: a gate, a runway its arrivals land on,
/// and those of its STARs that land there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArrLanding {
    pub gate: String,
    pub rwy: String,
    /// In the gate's order.
    pub stars: Vec<String>,
}

/// The rows of an arrival flow's gate table, sorted by gate, then runway. A gate whose
/// STARs land on different runways has a row for each of them. Entries that name
/// neither a gate nor a STAR are skipped; the config check refuses them.
pub fn arrival_landings(
    rwys: &HashMap<String, Vec<String>>,
    arr_gates: &HashMap<String, ArrGate>,
) -> Vec<ArrLanding> {
    let mut landings: BTreeMap<(&str, &str), HashSet<&str>> = BTreeMap::new();
    for (rwy, entries) in rwys {
        for (gate, stars) in entries
            .iter()
            .filter_map(|entry| arr_entry(arr_gates, entry))
        {
            landings
                .entry((gate, rwy.as_str()))
                .or_default()
                .extend(stars);
        }
    }
    landings
        .into_iter()
        .map(|((gate, rwy), landing)| ArrLanding {
            gate: gate.to_string(),
            rwy: rwy.to_string(),
            stars: arr_gates[gate]
                .stars
                .iter()
                .filter(|star| landing.contains(star.as_str()))
                .cloned()
                .collect(),
        })
        .collect()
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SplitProcedure {
    pub dep_corridors: HashMap<String, DepCorridor>,
    pub dep_flows: HashMap<String, SplitFlow>,
    /// The gates an arrival flow can assign to its runways, with their STARs. An
    /// arrival flow's runway lists name gates (all their STARs) or single STARs
    /// (see [`arrival_landings`]). Optional: an airport whose arrival flows have no
    /// gates leaves it out.
    #[serde(default)]
    pub arr_gates: HashMap<String, ArrGate>,
    pub arr_flows: HashMap<String, SplitFlow>,
    pub rules: Vec<SplitFlowRule>,
}

impl SplitProcedure {
    fn resolve(&self, icao: &str, weather: Option<&AirportWeather>, atis: &[Atis]) -> ResolvedFlow {
        let rule = flow_weather(weather)
            .and_then(|weather| find_matching_split_rule(&self.rules, &weather).ok_or(NO_RULE));
        let mut resolved = ResolvedFlow::default();
        let dep = split_side(
            &mut resolved,
            "Departure",
            &self.dep_flows,
            weather,
            find_atis(atis, icao, AtisType::Departure),
            rule.map(|r| r.use_dep_flow.as_str()),
        );
        let arr = split_side(
            &mut resolved,
            "Arrival",
            &self.arr_flows,
            weather,
            find_atis(atis, icao, AtisType::Arrival),
            rule.map(|r| r.use_arr_flow.as_str()),
        );
        resolved.dep = dep;
        resolved.arr = arr;
        resolved
    }
}

/// Resolve one side of a split airport: its ATIS preset if known, else the
/// weather rule's flow.
fn split_side(
    resolved: &mut ResolvedFlow,
    label: &str,
    flows: &HashMap<String, SplitFlow>,
    weather: Option<&AirportWeather>,
    atis: Option<&Atis>,
    rule_flow: Result<&str, &str>,
) -> Option<FlowSide> {
    if let Some(atis) = atis {
        match flows.get(&atis.preset) {
            Some(flow) => {
                return Some(flow_side(
                    resolved,
                    label,
                    flows,
                    weather,
                    (&atis.preset, flow),
                    FlowSource::Atis,
                ));
            }
            None => resolved.issue(format!(
                "{label} ATIS preset '{}' is not configured",
                atis.preset
            )),
        }
    }
    match rule_flow {
        Ok(name) => flows.get(name).map(|flow| {
            flow_side(
                resolved,
                label,
                flows,
                weather,
                (name, flow),
                FlowSource::Weather,
            )
        }),
        Err(issue) => {
            resolved.issue(issue);
            None
        }
    }
}

/// A side's flow: named as chosen, with the runways of the flow itself or, for a
/// flow with variants, of the variant that fits the weather (see
/// [`SplitFlow::variants`]).
fn flow_side(
    resolved: &mut ResolvedFlow,
    label: &str,
    flows: &HashMap<String, SplitFlow>,
    weather: Option<&AirportWeather>,
    (name, flow): (&str, &SplitFlow),
    source: FlowSource,
) -> FlowSide {
    let (variant, flow) = match flow.variants.as_slice() {
        [] => (None, flow),
        variants => {
            let variant = variants
                .iter()
                .find(|v| v.fits_conditions(weather) && v.fits_direction(weather))
                .unwrap_or_else(|| {
                    let fallback = variants
                        .iter()
                        .find(|v| v.fits_conditions(weather))
                        .unwrap_or(&variants[0]);
                    resolved.issue(format!(
                        "{label} flow {name} has no variant for this wind; using the runways and gates of {}",
                        fallback.flow
                    ));
                    fallback
                });
            // the config check makes sure a variant is a flow without variants
            match flows.get(&variant.flow) {
                Some(shown) => (Some(variant.flow.clone()), shown),
                None => (None, flow),
            }
        }
    };
    FlowSide {
        name: name.to_string(),
        variant,
        rwys: flow.rwys.clone(),
        source,
    }
}

fn find_atis<'a>(atis: &'a [Atis], icao: &str, atis_type: AtisType) -> Option<&'a Atis> {
    atis.iter()
        .find(|a| a.facility == icao && a.atis_type == atis_type)
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SplitFlow {
    /// Runway → departure corridors (or arrival gates and STARs) assigned to it.
    /// Empty for an arrival flow with variants.
    #[serde(default)]
    pub rwys: HashMap<String, Vec<String>>,
    /// Arrival flows only: the flows whose runways and gates this one uses, the
    /// first whose flight rules and wind direction fit the weather. Its vATIS
    /// preset and the wind rules both name this flow, and the IDS shows it by this
    /// name; the runways and the gate table are the variant's. When none fits (a
    /// calm, variable or missing wind, or a wind outside all of them), the first
    /// variant for the flight rules is used, with an issue.
    #[serde(default)]
    pub variants: Vec<FlowVariant>,
}

/// One variant of an arrival flow (see [`SplitFlow::variants`]).
#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FlowVariant {
    /// The flight rules it is for; any when empty.
    #[serde(default)]
    pub conds: Vec<WeatherConditions>,
    /// The wind directions it is for; any when missing.
    pub direction_bounds: Option<WindDirectionBounds>,
    /// The arrival flow whose runways and gates are used, by name.
    pub flow: String,
}

impl FlowVariant {
    fn fits_conditions(&self, weather: Option<&AirportWeather>) -> bool {
        self.conds.is_empty()
            || weather
                .and_then(|w| w.conditions)
                .is_some_and(|c| self.conds.contains(&c))
    }

    /// The wind comes from these directions. A calm or variable wind (direction
    /// 0) has no direction.
    fn fits_direction(&self, weather: Option<&AirportWeather>) -> bool {
        let Some(bounds) = &self.direction_bounds else {
            return true;
        };
        weather
            .and_then(|w| w.wind)
            .is_some_and(|(dir, _, _)| dir != 0 && bounds.is_within_bounds(dir))
    }
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SplitFlowRule {
    #[serde(default)]
    pub calm: bool,
    pub conds: Vec<WeatherConditions>,
    pub use_dep_flow: String,
    pub use_arr_flow: String,
    /// Wind directions this rule applies to, in degrees true (see [`WindDirectionBounds`]).
    pub direction_bounds: Option<WindDirectionBounds>,
    pub speed_bounds: Option<WindSpeedBounds>,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TryMatchProcedure {
    pub icao: String,
    pub match_flows: HashMap<String, TryMatchFlowByConditions>,
    /// Match only while the wind, gust included, is under this many knots.
    pub match_when_wind_lt: Option<u32>,
    /// Match only while the tailwind on the matched flow's arrival runways is
    /// within a limit.
    pub match_when_tailwind: Option<TailwindLimit>,
}

/// The most tailwind a matched flow's arrival runways may have, e.g. CFO SOP
/// 5-3: land in DEN's direction unless "tailwind components of more than 9
/// knots exist".
#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TailwindLimit {
    /// The highest tailwind in whole knots that still matches.
    pub max_kts: u8,
    /// Runway → its heading in degrees true, the reference of the METAR wind
    /// (see [`WindDirectionBounds`]). Every arrival runway of a matched flow
    /// needs one.
    pub rwy_headings: HashMap<String, u16>,
}

impl TailwindLimit {
    /// Whether every arrival runway of `flow` has a tailwind of at most
    /// `max_kts` in this wind. A runway without a heading does not.
    fn allows(&self, flow: &Flow, wind: (u16, u8, u8)) -> bool {
        flow.arr_rwys.iter().all(|rwy| {
            self.rwy_headings
                .get(rwy)
                .is_some_and(|&heading| tailwind_kts(wind, heading) <= self.max_kts)
        })
    }
}

/// The tailwind component of a METAR wind on a runway heading `heading`
/// degrees true, rounded to whole knots, and 0 for a headwind. The gust counts
/// when there is one. A variable wind ("VRB05KT") has no direction and may
/// blow from behind, so all of it counts: it is not taken as calm.
fn tailwind_kts(wind @ (direction, speed, gust): (u16, u8, u8), heading: u16) -> u8 {
    let kts = speed.max(gust);
    if is_variable_wind(wind) {
        return kts;
    }
    let angle = (f64::from(direction) - f64::from(heading)).to_radians();
    // rounded, so a float error just over a whole knot counts as that knot:
    // 18 kt from 120° on a heading of 360° is 9.000000000000007
    (-f64::from(kts) * angle.cos()).round().max(0.0) as u8
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TryMatchFlowByConditions {
    pub(crate) vmc: String,
    pub(crate) imc: String,
}

impl TryMatchFlowByConditions {
    fn for_conditions(&self, conditions: &WeatherConditions) -> &str {
        match conditions {
            WeatherConditions::VFR | WeatherConditions::MVFR => &self.vmc,
            WeatherConditions::IFR | WeatherConditions::LIFR => &self.imc,
        }
    }
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Flow {
    pub name: String,
    pub dep_rwys: Vec<String>,
    pub arr_rwys: Vec<String>,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FlowRule {
    #[serde(default)]
    pub calm: bool,
    pub conds: Vec<WeatherConditions>,
    pub use_flow: String,
    /// Wind directions this rule applies to, in degrees true (see [`WindDirectionBounds`]).
    pub direction_bounds: Option<WindDirectionBounds>,
    pub speed_bounds: Option<WindSpeedBounds>,
}

/// Convert a simple runway list (from combined flows) into the standard
/// runway→gate list map (combined airports have no gate data).
fn rwys_to_map(rwys: &[String]) -> HashMap<String, Vec<String>> {
    rwys.iter().map(|r| (r.clone(), Vec::new())).collect()
}

/// Sorted runway names from a runway→gate list map, for display.
pub fn sorted_rwy_names(map: &HashMap<String, Vec<String>>) -> Vec<String> {
    let mut names: Vec<String> = map.keys().cloned().collect();
    names.sort();
    names
}

/// The wind speed the rules go by: the gust when there is one.
fn rule_wind_kts((_, speed, gust): (u16, u8, u8)) -> u8 {
    if gust > 0 { gust } else { speed }
}

/// A variable wind above calm ("VRB05KT") has no direction, so it matches no
/// direction range, and it isn't calm, so calm rules don't take it: only rules
/// without a direction range can. VRB 3 kt or less is calm.
fn is_variable_above_calm(wind: (u16, u8, u8)) -> bool {
    rule_wind_kts(wind) > 3 && is_variable_wind(wind)
}

fn matches_wind_rule(
    weather: &FlowWeather,
    calm: bool,
    conds: &[WeatherConditions],
    direction_bounds: &Option<WindDirectionBounds>,
    speed_bounds: &Option<WindSpeedBounds>,
) -> bool {
    let wind_kts = rule_wind_kts(weather.wind);
    let is_calm = wind_kts <= 3;
    let is_variable = is_variable_above_calm(weather.wind);

    let within_directional_bounds = match direction_bounds {
        None => true,
        Some(_) if is_variable => false,
        Some(bounds) => bounds.is_within_bounds(weather.wind.0),
    };
    let within_speed_bounds = speed_bounds
        .as_ref()
        .is_some_and(|r| r.is_within_bounds(wind_kts))
        || speed_bounds.is_none();
    let matches_conditions = conds.contains(&weather.conditions);

    if calm {
        // Calm rules: wind must be calm, conditions must match, and direction
        // bounds (if specified) must also match
        is_calm && matches_conditions && within_directional_bounds
    } else {
        within_directional_bounds && within_speed_bounds && matches_conditions
    }
}

fn find_matching_rule<'a>(rules: &'a [FlowRule], weather: &FlowWeather) -> Option<&'a FlowRule> {
    rules.iter().find(|rule| {
        matches_wind_rule(
            weather,
            rule.calm,
            &rule.conds,
            &rule.direction_bounds,
            &rule.speed_bounds,
        )
    })
}

fn find_matching_split_rule<'a>(
    rules: &'a [SplitFlowRule],
    weather: &FlowWeather,
) -> Option<&'a SplitFlowRule> {
    rules.iter().find(|rule| {
        matches_wind_rule(
            weather,
            rule.calm,
            &rule.conds,
            &rule.direction_bounds,
            &rule.speed_bounds,
        )
    })
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WindSpeedBounds {
    pub(crate) min_kts: u8,
    pub(crate) max_kts: u8,
}

impl WindSpeedBounds {
    #[inline]
    pub fn is_within_bounds(&self, wind_kts: u8) -> bool {
        wind_kts >= self.min_kts && wind_kts <= self.max_kts
    }
}

/// The wind directions a rule applies to, in degrees true: the same
/// reference as the METAR wind they are compared with. The wind is compared
/// as reported, with no magnetic conversion.
///
/// A runway's number is magnetic, so a bound worked out from a runway heading
/// needs the local variation added (about 8° east in Colorado): runway 35
/// points about 358° true, and its crosswind line is about 088°/268° true.
///
/// `cw` covers `windFrom` clockwise to `windTo`, both inclusive, wrapping
/// through 360 (`260 cw 79` is 260 to 360 and 0 to 79); `ccw` runs the other
/// way, from `windFrom` counterclockwise to `windTo`.
#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WindDirectionBounds {
    /// Where the range starts, in degrees true (0 to 360), inclusive.
    pub wind_from: u16,
    /// Which way the range runs from `windFrom` to `windTo`.
    pub clock_dir: ClockDir,
    /// Where the range ends, in degrees true (0 to 360), inclusive.
    pub wind_to: u16,
}

impl WindDirectionBounds {
    #[inline]
    pub fn is_within_bounds(&self, wind_dir: u16) -> bool {
        // METARs report a north wind as 360°, which is 000°
        let wind_dir = wind_dir % 360;

        // If clock_dir is CW, then consider range (wind_from..=wind_to)
        // If clock_dir is CCW, then consider range (wind_to..=wind_from)
        // Adding 360 if we know the wind dir wraps around 360

        let range = match self.clock_dir {
            ClockDir::Clockwise => {
                let lower_bound = self.wind_from;
                let upper_bound = if self.wind_to < self.wind_from {
                    self.wind_to + 360
                } else {
                    self.wind_to
                };
                lower_bound..=upper_bound
            }
            ClockDir::CounterClockwise => {
                let lower_bound = self.wind_to;
                let upper_bound = if self.wind_from < self.wind_to {
                    self.wind_from + 360
                } else {
                    self.wind_from
                };
                lower_bound..=upper_bound
            }
        };

        // The (+360) is for ranges that wrap past north, e.g. 350°-010° is 350..=370
        range.contains(&wind_dir) || range.contains(&(wind_dir + 360))
    }
}

#[derive(Deserialize, Debug, Clone)]
pub enum ClockDir {
    #[serde(rename = "cw")]
    Clockwise,
    #[serde(rename = "ccw")]
    CounterClockwise,
}

#[cfg(test)]
mod tests {
    use chrono::Utc;

    use crate::config::ConfigIDS;
    use std::fs;

    use super::*;

    fn load_config() -> ConfigIDS {
        let file_s = fs::read_to_string("../ids.json").unwrap();
        serde_json::from_str(&file_s).unwrap()
    }

    /// A runway list names whole gates or single STARs; a gate whose STARs land on
    /// different runways gets a row for each, its STARs in the gate's order.
    #[test]
    fn arrival_landings_split_a_gate_by_the_runways_of_its_stars() {
        let gates: HashMap<String, ArrGate> = serde_json::from_value(serde_json::json!({
            "NE": { "stars": ["AALLE", "LAWGR", "LANDR"] },
            "SW": { "stars": ["SSKII", "TBARR", "LARKS"] },
        }))
        .unwrap();
        let rwys: HashMap<String, Vec<String>> = serde_json::from_value(serde_json::json!({
            "35L": ["TBARR", "LARKS"],
            "35R": ["NE", "LARKS", "SSKII", "BOGUS"],
        }))
        .unwrap();
        let row = |gate: &str, rwy: &str, stars: &[&str]| ArrLanding {
            gate: gate.into(),
            rwy: rwy.into(),
            stars: stars.iter().map(|star| star.to_string()).collect(),
        };
        assert_eq!(
            arrival_landings(&rwys, &gates),
            [
                row("NE", "35R", &["AALLE", "LAWGR", "LANDR"]),
                row("SW", "35L", &["TBARR", "LARKS"]),
                row("SW", "35R", &["SSKII", "LARKS"]),
            ]
        );
        assert_eq!(
            arr_entry(&gates, "SW").unwrap().1,
            ["SSKII", "TBARR", "LARKS"]
        );
        assert_eq!(arr_entry(&gates, "LAWGR"), Some(("NE", vec!["LAWGR"])));
        assert_eq!(arr_entry(&gates, "BOGUS"), None);
    }

    fn weather(name: &str, conditions: WeatherConditions, wind: (u16, u8, u8)) -> AirportWeather {
        AirportWeather {
            ceiling: Some(crate::aviation::NO_CEILING),
            conditions: Some(conditions),
            name: name.into(),
            raw: String::new(),
            visibility: Some(10),
            wind: Some(wind),
            altimeter: None,
        }
    }

    fn atis(facility: &str, atis_type: AtisType, preset: &str) -> Atis {
        Atis {
            airport_conditions: String::new(),
            atis_letter: "A".into(),
            atis_type,
            facility: facility.into(),
            id: 0,
            notams: String::new(),
            preset: preset.into(),
            timestamp: Utc::now(),
            version: String::new(),
            text_atis: String::new(),
        }
    }

    /// Resolve an airport from the real config with no other airports' flows.
    fn resolve(
        config: &ConfigIDS,
        icao: &str,
        weather: Option<&AirportWeather>,
        atis: &[Atis],
    ) -> ResolvedFlow {
        config.0[icao].resolve(icao, weather, atis, &HashMap::new())
    }

    fn try_match_procedure() -> AirportProcedure {
        serde_json::from_value(serde_json::json!({
            "type": "combined",
            "flows": {
                "LOCAL EAST VMC": { "name": "LOCAL EAST VMC", "depRwys": ["17"], "arrRwys": ["17"] },
                "LOCAL EAST IMC": { "name": "LOCAL EAST IMC", "depRwys": ["18"], "arrRwys": ["18"] },
                "LOCAL WEST": { "name": "LOCAL WEST", "depRwys": ["35"], "arrRwys": ["35"] }
            },
            "rules": [{
                "conds": ["VFR"],
                "useFlow": "LOCAL WEST",
                "directionBounds": null,
                "speedBounds": null
            }],
            "tryMatch": {
                "icao": "KDEN",
                "matchFlows": {
                    "DEN EAST": { "vmc": "LOCAL EAST VMC", "imc": "LOCAL EAST IMC" }
                },
                "matchWhenWindLt": 15
            }
        }))
        .unwrap()
    }

    fn den_east() -> HashMap<String, ResolvedFlow> {
        let side = FlowSide {
            name: "DEN EAST".into(),
            variant: None,
            rwys: HashMap::new(),
            source: FlowSource::Atis,
        };
        HashMap::from([(
            "KDEN".to_string(),
            ResolvedFlow {
                dep: Some(side.clone()),
                arr: Some(side),
                issues: Vec::new(),
            },
        )])
    }

    #[test]
    fn try_match_selects_mapped_flow_when_wind_allows() {
        let weather = weather("APA", WeatherConditions::VFR, (180, 8, 0));
        let flow = try_match_procedure().resolve("KAPA", Some(&weather), &[], &den_east());
        assert_eq!(flow.dep_name(), Some("LOCAL EAST VMC"));
        assert_eq!(flow.dep.unwrap().source, FlowSource::Matched);
    }

    #[test]
    fn try_match_selects_imc_flow_for_ifr_conditions() {
        let weather = weather("APA", WeatherConditions::IFR, (180, 8, 0));
        let flow = try_match_procedure().resolve("KAPA", Some(&weather), &[], &den_east());
        assert_eq!(flow.dep_name(), Some("LOCAL EAST IMC"));
    }

    #[test]
    fn try_match_falls_back_to_weather_at_wind_limit() {
        let weather = weather("APA", WeatherConditions::VFR, (180, 10, 15));
        let flow = try_match_procedure().resolve("KAPA", Some(&weather), &[], &den_east());
        assert_eq!(flow.dep_name(), Some("LOCAL WEST"));
        assert_eq!(flow.dep.unwrap().source, FlowSource::Weather);
    }

    /// Even if winds favor another flow, choose whichever vATIS has sent
    #[test]
    fn atis_override() {
        let config = load_config();
        let weather = weather("APA", WeatherConditions::VFR, (180, 5, 10));
        let atis = atis("KAPA", AtisType::Combined, "NORTH VMC");
        let flow = resolve(&config, "KAPA", Some(&weather), &[atis]);
        assert_eq!(flow.dep_name(), Some("NORTH VMC"));
        assert_eq!(flow.dep.unwrap().source, FlowSource::Atis);
        assert!(flow.issues.is_empty());
    }

    #[test]
    fn atis_resolves_without_weather() {
        let config = load_config();
        let atis = atis("KAPA", AtisType::Combined, "NORTH VMC");
        let flow = resolve(&config, "KAPA", None, &[atis]);
        assert_eq!(flow.dep_name(), Some("NORTH VMC"));
        assert!(flow.issues.is_empty());
    }

    #[test]
    fn unknown_atis_preset_falls_back_to_weather() {
        let config = load_config();
        let weather = weather("APA", WeatherConditions::VFR, (350, 5, 10));
        let atis = atis("KAPA", AtisType::Combined, "BOGUS");
        let flow = resolve(&config, "KAPA", Some(&weather), &[atis]);
        assert_eq!(flow.dep_name(), Some("NORTH VMC"));
        assert_eq!(flow.dep.unwrap().source, FlowSource::Weather);
        assert_eq!(flow.issues, ["ATIS preset 'BOGUS' is not configured"]);
    }

    #[test]
    fn no_weather_or_atis_reports_why() {
        let config = load_config();
        for icao in ["KAPA", "KDEN"] {
            let flow = resolve(&config, icao, None, &[]);
            assert_eq!(flow.dep, None);
            assert_eq!(flow.arr, None);
            assert_eq!(flow.issues, [NO_METAR]);
        }
    }

    /// Real METARs missing what a flow is chosen from.
    #[test]
    fn incomplete_weather_reports_what_is_missing() {
        let config = load_config();
        for (metar, issue) in [
            ("KAPA 042211Z AUTO 10SM CLR 15/M04 A3070 RMK AO2", NO_WIND),
            (
                "KAPA 042215Z AUTO 27009KT CLR 29/03 A3028 RMK AO2 T02940034 PWINO",
                NO_VISIBILITY,
            ),
            (
                "KAPA 042215Z AUTO 27009KT 10SM 29/03 A3028 RMK AO2 PWINO",
                NO_SKY,
            ),
            (
                "KAPA 042215Z AUTO 27009KT 10SM BKN/// OVC045 29/03 A3028",
                NO_SKY,
            ),
        ] {
            let weather = crate::aviation::parse_metar(metar).unwrap();
            for icao in ["KAPA", "KDEN"] {
                let flow = resolve(&config, icao, Some(&weather), &[]);
                assert_eq!(flow.dep, None, "{icao} {metar}");
                assert_eq!(flow.arr, None, "{icao} {metar}");
                assert_eq!(flow.issues, [issue], "{icao} {metar}");
            }
            // an online ATIS still sets the flow
            let flow = resolve(
                &config,
                "KAPA",
                Some(&weather),
                &[atis("KAPA", AtisType::Combined, "NORTH VMC")],
            );
            assert_eq!(flow.dep_name(), Some("NORTH VMC"));
            assert!(flow.issues.is_empty());
        }

        // a LIFR ceiling settles the flight rules without the visibility
        let weather = crate::aviation::parse_metar(
            "KAPA 070435Z AUTO 03007KT OVC003 M13/M15 A3013 RMK AO2 PWINO",
        )
        .unwrap();
        let flow = resolve(&config, "KAPA", Some(&weather), &[]);
        assert!(flow.dep.is_some());
        assert!(flow.issues.is_empty());
    }

    #[test]
    fn flow_from_calm_winds() {
        let config = load_config();
        let weather = weather("APA", WeatherConditions::VFR, (350, 1, 0));
        let flow = resolve(&config, "KAPA", Some(&weather), &[]);
        assert_eq!(flow.dep_name(), Some("SOUTH VMC"))
    }

    #[test]
    fn flow_from_non_calm_winds() {
        let config = load_config();
        let weather = weather("APA", WeatherConditions::VFR, (350, 5, 10));
        let flow = resolve(&config, "KAPA", Some(&weather), &[]);
        assert_eq!(flow.dep_name(), Some("NORTH VMC"))
    }

    /// METARs report a north wind as 360°, never 000°.
    #[test]
    fn kcys_north_winds_give_a_flow() {
        let config = load_config();
        for conditions in [WeatherConditions::VFR, WeatherConditions::IFR] {
            for dir in [360, 10, 350] {
                let weather = weather("CYS", conditions, (dir, 12, 0));
                let flow = resolve(&config, "KCYS", Some(&weather), &[]);
                assert!(
                    flow.dep.is_some() && flow.arr.is_some(),
                    "KCYS has no flow for {conditions:?} and wind {dir:03}12KT: {:?}",
                    flow.issues
                );
            }
        }
    }

    #[test]
    fn dir_bounds_cw_north_wrap() {
        let bounds = WindDirectionBounds {
            wind_from: 260,
            clock_dir: ClockDir::Clockwise,
            wind_to: 79,
        };

        assert!(bounds.is_within_bounds(350));
        assert!(bounds.is_within_bounds(0));
        assert!(!bounds.is_within_bounds(180));
    }

    // Variable (VRB) winds

    /// The parsed weather for a VFR METAR at `icao` with this wind group.
    fn metar_with_wind(icao: &str, wind: &str) -> AirportWeather {
        crate::aviation::parse_metar(&format!("{icao} 081853Z {wind} 10SM SCT055 16/02 A3027"))
            .unwrap()
    }

    /// The parsed weather for an IFR METAR at `icao` with this wind group.
    fn ifr_metar_with_wind(icao: &str, wind: &str) -> AirportWeather {
        crate::aviation::parse_metar(&format!("{icao} 081853Z {wind} 2SM BR OVC006 06/05 A3027"))
            .unwrap()
    }

    /// Other airports' current flows: `icao`'s departures and arrivals are
    /// `flow`, from its ATIS.
    fn reference_flow(icao: &str, flow: &str) -> HashMap<String, ResolvedFlow> {
        let side = FlowSide {
            name: flow.into(),
            variant: None,
            rwys: HashMap::new(),
            source: FlowSource::Atis,
        };
        HashMap::from([(
            icao.to_string(),
            ResolvedFlow {
                dep: Some(side.clone()),
                arr: Some(side),
                issues: Vec::new(),
            },
        )])
    }

    /// A variable wind above calm has no direction, so KAPA's direction rules
    /// can't take it, and it isn't calm, so its calm rule can't either. With no
    /// KDEN flow to follow, no rule matches.
    #[test]
    fn kapa_variable_wind_matches_no_rule() {
        let config = load_config();
        let weather =
            crate::aviation::parse_metar("KAPA 081853Z VRB05KT 10SM SCT055 16/02 A3027").unwrap();
        let flow = resolve(&config, "KAPA", Some(&weather), &[]);
        assert_eq!((flow.dep_name(), flow.arr_name()), (None, None));
        assert_eq!(flow.issues, [NO_RULE]);
    }

    /// These airports have a calm rule and otherwise only rules with a
    /// direction range, so a variable wind above calm matches none of them.
    #[test]
    fn calm_rules_do_not_take_a_variable_wind_above_calm() {
        let config = load_config();
        for icao in ["KBJC", "KCOS", "KCYS", "KFMN"] {
            for weather in [
                metar_with_wind(icao, "VRB05KT"),
                ifr_metar_with_wind(icao, "VRB05KT"),
            ] {
                let flow = resolve(&config, icao, Some(&weather), &[]);
                assert_eq!(
                    (flow.dep_name(), flow.arr_name()),
                    (None, None),
                    "{}",
                    weather.raw
                );
                assert_eq!(flow.issues, [NO_RULE], "{}", weather.raw);
            }
        }
    }

    /// A rule without a direction range applies whatever the direction, so
    /// it takes a variable wind on its speeds and conditions.
    #[test]
    fn rules_without_a_direction_range_take_a_variable_wind() {
        let config = load_config();
        for (weather, expected) in [
            (metar_with_wind("KEGE", "VRB05KT"), Some("WEST")),
            (ifr_metar_with_wind("KEGE", "VRB25G35KT"), Some("WEST")),
            // KASE's VMC and IMC rules are for up to 10 kt
            (metar_with_wind("KASE", "VRB05KT"), Some("VMC")),
            (ifr_metar_with_wind("KASE", "VRB10KT"), Some("IMC")),
            (metar_with_wind("KASE", "VRB12KT"), None),
            (metar_with_wind("KASE", "VRB05G15KT"), None),
            // KGUR's runway 32 rule is for up to 4 kt
            (metar_with_wind("KGUR", "VRB04KT"), Some("32")),
            (metar_with_wind("KGUR", "VRB05KT"), None),
            // KFNL's IMC rule is for IFR and LIFR; VFR has only a calm rule
            (ifr_metar_with_wind("KFNL", "VRB05KT"), Some("IMC")),
            (metar_with_wind("KFNL", "VRB05KT"), None),
        ] {
            let icao = format!("K{}", weather.name);
            let flow = resolve(&config, &icao, Some(&weather), &[]);
            assert_eq!(flow.dep_name(), expected, "{}", weather.raw);
            match expected {
                Some(_) => assert!(flow.issues.is_empty(), "{}", weather.raw),
                None => assert_eq!(flow.issues, [NO_RULE], "{}", weather.raw),
            }
        }
    }

    /// `tryMatch` goes by the wind speed alone, so KAPA follows KDEN in a
    /// variable wind below 11 kt, and above that no rule matches.
    #[test]
    fn kapa_follows_kden_in_a_light_variable_wind() {
        let config = load_config();
        let kden = reference_flow("KDEN", "SOUTH CALM");
        let weather = metar_with_wind("KAPA", "VRB05KT");
        let flow = config.0["KAPA"].resolve("KAPA", Some(&weather), &[], &kden);
        assert_eq!(flow.dep_name(), Some("SOUTH VMC"));
        assert_eq!(flow.dep.unwrap().source, FlowSource::Matched);
        assert!(flow.issues.is_empty());

        let weather = metar_with_wind("KAPA", "VRB12KT");
        let flow = config.0["KAPA"].resolve("KAPA", Some(&weather), &[], &kden);
        assert_eq!((flow.dep_name(), flow.arr_name()), (None, None));
        assert_eq!(flow.issues, [NO_RULE]);
    }

    /// KDEN's rules all have a direction, so a variable wind above calm
    /// matches none of them instead of a north wind's.
    #[test]
    fn kden_variable_wind_matches_no_rule() {
        let config = load_config();
        let weather =
            crate::aviation::parse_metar("KDEN 041853Z VRB05KT 10SM FEW085 24/07 A3034").unwrap();
        let flow = resolve(&config, "KDEN", Some(&weather), &[]);
        assert_eq!((flow.dep_name(), flow.arr_name()), (None, None));
        assert_eq!(flow.issues, [NO_RULE]);
    }

    /// Calm winds, VRB at 3 kt or less included, still take KAPA's calm rule.
    #[test]
    fn kapa_calm_winds_unchanged() {
        let config = load_config();
        for wind in ["VRB02KT", "00000KT"] {
            let metar = format!("KAPA 081853Z {wind} 10SM SCT055 16/02 A3027");
            let weather = crate::aviation::parse_metar(&metar).unwrap();
            let flow = resolve(&config, "KAPA", Some(&weather), &[]);
            assert_eq!(flow.dep_name(), Some("SOUTH VMC"), "{metar}");
        }
    }

    /// Calm winds, VRB at 3 kt or less included, still give KDEN its north
    /// calm flow: their direction of 0 counts as 360.
    #[test]
    fn kden_calm_winds_unchanged() {
        let config = load_config();
        for wind in ["VRB02KT", "00000KT"] {
            let metar = format!("KDEN 041853Z {wind} 10SM FEW085 24/07 A3034");
            let weather = crate::aviation::parse_metar(&metar).unwrap();
            let flow = resolve(&config, "KDEN", Some(&weather), &[]);
            assert_eq!(
                (flow.dep_name(), flow.arr_name()),
                (Some("NORTH CALM"), Some("NORTH CALM")),
                "{metar}"
            );
        }
    }

    /// PUB ATCT SOP 7110.71106A, 5-3 picks East or West by the wind's direction
    /// "at any velocity" and says nothing about a variable wind, so KPUB gets no
    /// flow for one and says why (vzdv-work#30, AC1).
    #[test]
    fn kpub_variable_wind_says_the_sop_gives_no_rule() {
        let config = load_config();
        for weather in [
            crate::aviation::parse_metar("KPUB 181753Z VRB05KT 10SM CLR 08/M09 A3018").unwrap(),
            metar_with_wind("KPUB", "VRB12KT"),
            metar_with_wind("KPUB", "VRB03G15KT"),
            ifr_metar_with_wind("KPUB", "VRB05KT"),
        ] {
            let flow = resolve(&config, "KPUB", Some(&weather), &[]);
            assert_eq!(
                (flow.dep_name(), flow.arr_name()),
                (None, None),
                "{}",
                weather.raw
            );
            assert_eq!(flow.issues, [VARIABLE_WIND_NO_SOP_RULE], "{}", weather.raw);
        }
    }

    /// A wind with a direction still picks KPUB's flow as before (vzdv-work#30,
    /// AC2): east from 350 to 179, west from 180 to 349, in degrees true as the
    /// METAR gives them (vzdv-work#31 is about magnetic). Calm, VRB 3 kt or less
    /// included, is 360 and so east.
    #[test]
    fn kpub_direction_winds_choose_the_flow_as_before() {
        let config = load_config();
        for (weather, expected) in [
            (metar_with_wind("KPUB", "09010KT"), "EAST VMC"),
            (metar_with_wind("KPUB", "27010KT"), "WEST VMC"),
            (ifr_metar_with_wind("KPUB", "09010KT"), "EAST IMC"),
            (ifr_metar_with_wind("KPUB", "27010KT"), "WEST IMC"),
            (metar_with_wind("KPUB", "35008KT"), "EAST VMC"),
            (metar_with_wind("KPUB", "17008KT"), "EAST VMC"),
            (metar_with_wind("KPUB", "18008KT"), "WEST VMC"),
            (metar_with_wind("KPUB", "34008KT"), "WEST VMC"),
            (metar_with_wind("KPUB", "00000KT"), "EAST VMC"),
            (metar_with_wind("KPUB", "VRB03KT"), "EAST VMC"),
        ] {
            let flow = resolve(&config, "KPUB", Some(&weather), &[]);
            assert_eq!(
                (flow.dep_name(), flow.arr_name()),
                (Some(expected), Some(expected)),
                "{}",
                weather.raw
            );
            assert!(flow.issues.is_empty(), "{}", weather.raw);
        }
    }

    /// `sopHasNoVariableWindRule` changes only what a variable wind above calm
    /// says when no rule takes it; other weather that no rule takes still says
    /// that no rule matches.
    #[test]
    fn sop_has_no_variable_wind_rule_is_only_for_a_variable_wind() {
        let procedure: AirportProcedure = serde_json::from_value(serde_json::json!({
            "type": "combined",
            "sopHasNoVariableWindRule": true,
            "flows": { "EAST": { "name": "EAST", "depRwys": ["9"], "arrRwys": ["9"] } },
            "rules": [{
                "conds": ["VFR"],
                "useFlow": "EAST",
                "directionBounds": { "windFrom": 1, "clockDir": "cw", "windTo": 179 },
                "speedBounds": null
            }]
        }))
        .unwrap();
        for (wind, expected) in [
            ("VRB05KT", VARIABLE_WIND_NO_SOP_RULE),
            ("27010KT", NO_RULE),
            // calm is 360, outside the rule's range
            ("00000KT", NO_RULE),
            ("VRB02KT", NO_RULE),
        ] {
            let weather = metar_with_wind("KXYZ", wind);
            let flow = procedure.resolve("KXYZ", Some(&weather), &[], &HashMap::new());
            assert_eq!((flow.dep_name(), flow.arr_name()), (None, None), "{wind}");
            assert_eq!(flow.issues, [expected], "{wind}");
        }
    }

    /// The METAR wind is in degrees true, like the bounds, and is compared
    /// unconverted. An 8° magnetic conversion would move 080 to NORTH, so this
    /// fails if anyone adds one.
    #[test]
    fn direction_bounds_are_true_like_the_metar() {
        let rule = |use_flow: &str, wind_from, wind_to| FlowRule {
            calm: false,
            conds: vec![WeatherConditions::VFR, WeatherConditions::MVFR],
            use_flow: use_flow.into(),
            direction_bounds: Some(WindDirectionBounds {
                wind_from,
                clock_dir: ClockDir::Clockwise,
                wind_to,
            }),
            speed_bounds: None,
        };
        let rules = [rule("NORTH", 260, 79), rule("SOUTH", 80, 259)];
        for (direction, expected) in [(80, "SOUTH"), (79, "NORTH"), (260, "NORTH"), (259, "SOUTH")]
        {
            let metar = format!("KDEN 111853Z {direction:03}12KT 10SM FEW100 05/M10 A3010");
            let weather = crate::aviation::parse_metar(&metar).unwrap();
            let weather = flow_weather(Some(&weather)).unwrap();
            assert_eq!(weather.wind.0, direction, "{metar}");
            let rule = find_matching_rule(&rules, &weather).unwrap();
            assert_eq!(rule.use_flow, expected, "{metar}");
        }
    }

    /// Every bound in the shipped config is a compass direction in degrees.
    #[test]
    fn ids_json_direction_bounds_are_compass_degrees() {
        let config = load_config();
        let mut checked = 0;
        for (icao, procedure) in &config.0 {
            let bounds: Vec<&WindDirectionBounds> = match procedure {
                AirportProcedure::Combined(proc) => proc
                    .rules
                    .iter()
                    .filter_map(|rule| rule.direction_bounds.as_ref())
                    .collect(),
                AirportProcedure::Split(proc) => proc
                    .rules
                    .iter()
                    .filter_map(|rule| rule.direction_bounds.as_ref())
                    .collect(),
            };
            for bounds in bounds {
                for degrees in [bounds.wind_from, bounds.wind_to] {
                    assert!((0..=360).contains(&degrees), "{icao}: {bounds:?}");
                }
                checked += 1;
            }
        }
        assert!(checked > 0, "ids.json has no direction bounds to check");
    }

    // ASE Tests

    #[test]
    fn ase_flows() {
        let config = load_config();
        for (conditions, wind, expected) in [
            (WeatherConditions::VFR, (350, 5, 9), "VMC"),
            (WeatherConditions::VFR, (350, 5, 15), "VMC 15 TAILWIND"),
            (WeatherConditions::VFR, (150, 5, 15), "VMC 33 TAILWIND"),
            (WeatherConditions::IFR, (350, 5, 9), "IMC"),
            (WeatherConditions::IFR, (350, 5, 15), "IMC 15 TAILWIND"),
            (WeatherConditions::IFR, (150, 5, 15), "IMC 33 TAILWIND"),
        ] {
            let weather = weather("ASE", conditions, wind);
            let flow = resolve(&config, "KASE", Some(&weather), &[]);
            assert_eq!(flow.dep_name(), Some(expected), "{conditions:?} {wind:?}");
        }
    }

    // KDEN Split ATIS Tests

    #[test]
    fn kden_split_atis_both_present() {
        let config = load_config();
        let weather = weather("DEN", WeatherConditions::VFR, (180, 5, 10));
        let dep_atis = atis("KDEN", AtisType::Departure, "SOUTH ALL");
        let arr_atis = atis("KDEN", AtisType::Arrival, "SOUTH ALL (VMC)");

        let flow = resolve(&config, "KDEN", Some(&weather), &[dep_atis, arr_atis]);
        assert_eq!(flow.dep_name(), Some("SOUTH ALL"));
        assert_eq!(flow.arr_name(), Some("SOUTH ALL (VMC)"));
        let (dep, arr) = (flow.dep.unwrap(), flow.arr.unwrap());
        assert_eq!(sorted_rwy_names(&dep.rwys), vec!["16L", "17L"]);
        assert_eq!(sorted_rwy_names(&arr.rwys), vec!["16L", "16R", "17R"]);
        assert_eq!(
            (dep.source, arr.source),
            (FlowSource::Atis, FlowSource::Atis)
        );
    }

    #[test]
    fn kden_split_atis_only_departure() {
        let config = load_config();
        // VMC, south wind 11-25 kts -> weather should pick SOUTH EAST arr
        let weather = weather("DEN", WeatherConditions::VFR, (130, 5, 15));
        let dep_atis = atis("KDEN", AtisType::Departure, "SOUTH EAST");

        let flow = resolve(&config, "KDEN", Some(&weather), &[dep_atis]);
        let (dep, arr) = (flow.dep.unwrap(), flow.arr.unwrap());
        assert_eq!(dep.name, "SOUTH EAST");
        assert_eq!(sorted_rwy_names(&dep.rwys), vec!["17L", "8"]);
        // Arrival should be weather-determined: SOUTH EAST, as vATIS names it, with
        // the runways of its VFR variant for a wind from east of 135°
        assert_eq!(arr.name, "SOUTH EAST");
        assert_eq!(
            arr.variant.as_deref(),
            Some("SOUTH EAST VISUAL (MORE EAST)")
        );
        assert_eq!(arr.source, FlowSource::Weather);
        assert_eq!(sorted_rwy_names(&arr.rwys), vec!["16L", "16R", "17R", "7"]);
    }

    #[test]
    fn kden_split_atis_only_departure_without_weather() {
        let config = load_config();
        let dep_atis = atis("KDEN", AtisType::Departure, "SOUTH EAST");
        let flow = resolve(&config, "KDEN", None, &[dep_atis]);
        assert_eq!(flow.dep_name(), Some("SOUTH EAST"));
        assert_eq!(flow.arr, None);
        assert_eq!(flow.issues, [NO_METAR]);
    }

    #[test]
    fn kden_weather_fallback() {
        let config = load_config();
        for (conditions, wind, dep_name, arr_name, dep_rwys, arr_rwys) in [
            (
                WeatherConditions::VFR,
                (180, 1, 0),
                "SOUTH CALM",
                "SOUTH CALM",
                vec!["17L", "25", "8"],
                vec!["16L", "16R", "17R"],
            ),
            (
                WeatherConditions::VFR,
                (90, 7, 0),
                "SOUTH CALM",
                "SOUTH CALM",
                vec!["17L", "25", "8"],
                vec!["16L", "16R", "17R"],
            ),
            (
                WeatherConditions::IFR,
                (180, 1, 0),
                "SOUTH CALM",
                "SOUTH IMC",
                vec!["17L", "25", "8"],
                vec!["16R", "17L", "17R"],
            ),
            (
                WeatherConditions::VFR,
                (350, 10, 30),
                "NORTH ALL",
                "NORTH ALL (VMC)",
                vec!["34L", "34R"],
                vec!["34R", "35L", "35R"],
            ),
        ] {
            let weather = weather("DEN", conditions, wind);
            let flow = resolve(&config, "KDEN", Some(&weather), &[]);
            let (dep, arr) = (flow.dep.unwrap(), flow.arr.unwrap());
            assert_eq!((dep.name.as_str(), arr.name.as_str()), (dep_name, arr_name));
            assert_eq!(sorted_rwy_names(&dep.rwys), dep_rwys);
            assert_eq!(sorted_rwy_names(&arr.rwys), arr_rwys);
            assert_eq!(dep.source, FlowSource::Weather);
        }
    }

    /// KDEN's converging arrival flows split their wind band at the diagonal between
    /// the two directions they are named after: North East at 045°, South East at
    /// 135°, South West at 225°, North West at 315° (vzdv-work#17). South East lands
    /// on visual approaches in VFR and on instrument approaches in MVFR; in IFR and
    /// LIFR, South East and South West land on SOUTH IMC. Departures don't change.
    #[test]
    fn kden_converging_flows_split_by_wind_direction() {
        let config = load_config();
        let vfr = |wind: &str| format!("KDEN 181653Z {wind} 10SM SCT055 16/02 A3027");
        let mvfr = |wind: &str| format!("KDEN 181653Z {wind} 10SM OVC015 06/02 A3027");
        let ifr = |wind: &str| format!("KDEN 181653Z {wind} 2SM BR OVC006 06/05 A3027");
        for (metar, dep, arr, arr_rwys) in [
            (
                vfr("35015KT"),
                "NORTH EAST",
                "NORTH EAST (MORE NORTH)",
                vec!["34R", "35L", "35R"],
            ),
            (
                vfr("04415KT"),
                "NORTH EAST",
                "NORTH EAST (MORE NORTH)",
                vec!["34R", "35L", "35R"],
            ),
            (
                vfr("04515KT"),
                "NORTH EAST",
                "NORTH EAST (MORE EAST)",
                vec!["35L", "35R", "7"],
            ),
            (
                mvfr("07915KT"),
                "NORTH EAST",
                "NORTH EAST (MORE EAST)",
                vec!["35L", "35R", "7"],
            ),
            (
                ifr("04515KT"),
                "NORTH EAST",
                "NORTH IMC",
                vec!["34R", "35L", "35R"],
            ),
            (
                vfr("13415KT"),
                "SOUTH EAST",
                "SOUTH EAST VISUAL (MORE EAST)",
                vec!["16L", "16R", "17R", "7"],
            ),
            (
                vfr("13515KT"),
                "SOUTH EAST",
                "SOUTH EAST VISUAL (MORE SOUTH)",
                vec!["16L", "16R", "17R"],
            ),
            (
                mvfr("13415KT"),
                "SOUTH EAST",
                "SOUTH EAST INSTRUMENT (MORE EAST)",
                vec!["16R", "17R", "7"],
            ),
            (
                mvfr("13515KT"),
                "SOUTH EAST",
                "SOUTH EAST INSTRUMENT (MORE SOUTH)",
                vec!["16R", "17R"],
            ),
            (
                ifr("13415KT"),
                "SOUTH EAST",
                "SOUTH IMC",
                vec!["16R", "17L", "17R"],
            ),
            (
                ifr("13515KT"),
                "SOUTH EAST",
                "SOUTH IMC",
                vec!["16R", "17L", "17R"],
            ),
            (
                vfr("22415KT"),
                "SOUTH WEST (VMC)",
                "SOUTH WEST (MORE SOUTH)",
                vec!["16L", "16R"],
            ),
            (
                vfr("22515KT"),
                "SOUTH WEST (VMC)",
                "SOUTH WEST (MORE WEST)",
                vec!["16L", "16R", "26"],
            ),
            (
                mvfr("22415KT"),
                "SOUTH WEST (VMC)",
                "SOUTH WEST (MORE SOUTH)",
                vec!["16L", "16R"],
            ),
            (
                mvfr("22515KT"),
                "SOUTH WEST (VMC)",
                "SOUTH WEST (MORE WEST)",
                vec!["16L", "16R", "26"],
            ),
            (
                ifr("22415KT"),
                "SOUTH WEST (IMC)",
                "SOUTH IMC",
                vec!["16R", "17L", "17R"],
            ),
            (
                ifr("22515KT"),
                "SOUTH WEST (IMC)",
                "SOUTH IMC",
                vec!["16R", "17L", "17R"],
            ),
            (
                vfr("31415KT"),
                "NORTH WEST",
                "NORTH WEST (MORE WEST)",
                vec!["26", "34R", "35L", "35R"],
            ),
            (
                vfr("31515KT"),
                "NORTH WEST",
                "NORTH WEST (MORE NORTH)",
                vec!["34R", "35L", "35R"],
            ),
            (
                ifr("31515KT"),
                "NORTH WEST",
                "NORTH IMC",
                vec!["34R", "35L", "35R"],
            ),
        ] {
            let weather = crate::aviation::parse_metar(&metar).unwrap();
            let flow = resolve(&config, "KDEN", Some(&weather), &[]);
            assert!(flow.issues.is_empty(), "{metar}: {:?}", flow.issues);
            let (dep_side, arr_side) = (flow.dep.unwrap(), flow.arr.unwrap());
            assert_eq!(
                (dep_side.name.as_str(), arr_side.shown_flow()),
                (dep, arr),
                "{metar}"
            );
            // shown by the flow's own name, the one the wind rules and vATIS use
            let named = match &arr_side.variant {
                Some(_) => kden_converging_flow_of(&config, arr),
                None => arr,
            };
            assert_eq!(arr_side.name, named, "{metar}");
            assert_eq!(sorted_rwy_names(&arr_side.rwys), arr_rwys, "{metar}");
            assert_eq!(arr_side.source, FlowSource::Weather, "{metar}");
        }
    }

    /// A vATIS preset that names a converging flow is shown by that name, with the
    /// runways of its variant for the wind, whatever the wind rules would pick;
    /// without a variant for the wind, those of the first one for the flight
    /// rules, with an issue.
    #[test]
    fn kden_converging_atis_preset_shows_the_variant_for_the_wind() {
        let config = load_config();
        for (metar, preset, arr, issue) in [
            // 8 kt: the wind rules would pick NORTH CALM
            (
                "KDEN 181653Z 06008KT 10SM SCT055 16/02 A3027",
                "NORTH EAST",
                "NORTH EAST (MORE EAST)",
                false,
            ),
            (
                "KDEN 181653Z 15008KT 10SM OVC015 06/02 A3027",
                "SOUTH EAST",
                "SOUTH EAST INSTRUMENT (MORE SOUTH)",
                false,
            ),
            (
                "KDEN 181653Z 30015KT 10SM SCT055 16/02 A3027",
                "NORTH WEST",
                "NORTH WEST (MORE WEST)",
                false,
            ),
            (
                "KDEN 181653Z 00000KT 10SM SCT055 16/02 A3027",
                "SOUTH WEST",
                "SOUTH WEST (MORE SOUTH)",
                true,
            ),
            (
                "KDEN 181653Z VRB05KT 10SM OVC015 06/02 A3027",
                "SOUTH EAST",
                "SOUTH EAST INSTRUMENT (MORE SOUTH)",
                true,
            ),
            (
                "KDEN 181653Z 18010KT 10SM SCT055 16/02 A3027",
                "SOUTH EAST",
                "SOUTH EAST VISUAL (MORE SOUTH)",
                true,
            ),
        ] {
            let weather = crate::aviation::parse_metar(metar).unwrap();
            let arr_atis = atis("KDEN", AtisType::Arrival, preset);
            let flow = resolve(&config, "KDEN", Some(&weather), &[arr_atis]);
            let arr_side = flow.arr.clone().unwrap();
            assert_eq!(
                (
                    arr_side.name.as_str(),
                    arr_side.variant.as_deref(),
                    arr_side.source
                ),
                (preset, Some(arr), FlowSource::Atis),
                "{metar}"
            );
            let expected: Vec<String> = if issue {
                vec![format!(
                    "Arrival flow {preset} has no variant for this wind; using the runways and gates of {arr}"
                )]
            } else {
                vec![]
            };
            // the departure side has no ATIS here: a variable wind has no rule for it
            let arr_issues: Vec<String> = flow
                .issues
                .iter()
                .filter(|issue| issue.starts_with("Arrival"))
                .cloned()
                .collect();
            assert_eq!(arr_issues, expected, "{metar}");
        }
    }

    /// Whatever the wind and flight rules, KDEN's estimated arrival flow is one
    /// with gates, found without an issue.
    #[test]
    fn kden_estimated_arrival_flow_always_has_gates() {
        let config = load_config();
        let AirportProcedure::Split(kden) = &config.0["KDEN"] else {
            panic!("KDEN is a split airport");
        };
        for conditions in [
            WeatherConditions::VFR,
            WeatherConditions::MVFR,
            WeatherConditions::IFR,
            WeatherConditions::LIFR,
        ] {
            for kts in 0..=40 {
                for dir in 1..=360 {
                    let weather = weather("DEN", conditions, (dir, kts, 0));
                    let flow = resolve(&config, "KDEN", Some(&weather), &[]);
                    let arr = flow.arr.as_ref().unwrap();
                    assert!(
                        flow.issues.is_empty()
                            && kden.arr_flows[arr.shown_flow()].variants.is_empty(),
                        "{conditions:?} {dir:03}{kts:02}KT: {} {:?}",
                        arr.shown_flow(),
                        flow.issues
                    );
                    assert!(
                        !arrival_landings(&arr.rwys, &kden.arr_gates).is_empty(),
                        "{conditions:?} {dir:03}{kts:02}KT: {} has no gates",
                        arr.shown_flow()
                    );
                }
            }
        }
    }

    /// Every airport has a rule for any wind with a direction (or calm) and
    /// flight category, so the IDS can always estimate a flow from the
    /// weather. A variable wind above calm has no direction and only rules
    /// without a direction range take it, so it's left out: see
    /// [`variable_winds_without_a_flow`].
    #[test]
    fn rules_cover_all_weather() {
        let config = load_config();
        for (icao, procedure) in &config.0 {
            for conditions in [
                WeatherConditions::VFR,
                WeatherConditions::MVFR,
                WeatherConditions::IFR,
                WeatherConditions::LIFR,
            ] {
                for kts in 0..100 {
                    for dir in 0..360 {
                        if dir == 0 && kts > 3 {
                            continue;
                        }
                        let weather = FlowWeather {
                            wind: (dir, kts, 0),
                            conditions,
                        };
                        let matched = match procedure {
                            AirportProcedure::Combined(proc) => {
                                find_matching_rule(&proc.rules, &weather).is_some()
                            }
                            AirportProcedure::Split(proc) => {
                                find_matching_split_rule(&proc.rules, &weather).is_some()
                            }
                        };
                        assert!(matched, "{icao} has no rule for {weather:?}");
                    }
                }
            }
        }
    }

    /// Every airport, flight category and speed range where a variable wind
    /// above calm ("VRB04KT" to "VRB60KT") gives no flow from the weather,
    /// with no other airport's flow to follow, and what the IDS says instead.
    /// Only rules without a direction range take a variable wind; with a KDEN
    /// flow, KAPA still follows it below its `matchWhenWindLt`, and KCFO while
    /// all of it is within its `matchWhenTailwind`. KPUB, whose SOP gives no
    /// rule for a variable wind, says so; the others still say that no rule
    /// matches (vzdv-work#30, AC3). Run with `--nocapture` to see the table.
    #[test]
    fn variable_winds_without_a_flow() {
        use WeatherConditions::{IFR, LIFR, MVFR, VFR};
        type Gap = (String, WeatherConditions, u8, u8, String);

        /// (airport, flight category, lowest and highest speed in kt, what it
        /// says) with no flow.
        fn gaps(config: &ConfigIDS, current: &HashMap<String, ResolvedFlow>) -> Vec<Gap> {
            let mut icaos: Vec<&String> = config.0.keys().collect();
            icaos.sort();
            let mut gaps: Vec<Gap> = Vec::new();
            for icao in icaos {
                for conditions in [VFR, MVFR, IFR, LIFR] {
                    for kts in 4..=60 {
                        let metar = format!("{icao} 081853Z VRB{kts:02}KT 10SM CLR A3000");
                        let wind = crate::aviation::parse_metar(&metar).unwrap().wind;
                        assert_eq!(wind, Some((0, kts, 0)), "{metar}");
                        let weather = weather(&icao[1..], conditions, (0, kts, 0));
                        let flow = config.0[icao].resolve(icao, Some(&weather), &[], current);
                        if flow.dep.is_some() || flow.arr.is_some() {
                            continue;
                        }
                        let [issue] = flow.issues.as_slice() else {
                            panic!("{metar} {conditions:?}: {:?}", flow.issues);
                        };
                        match gaps.last_mut() {
                            Some((gap_icao, gap_conditions, _, to, gap_issue))
                                if gap_icao == icao
                                    && *gap_conditions == conditions
                                    && *to + 1 == kts
                                    && gap_issue == issue =>
                            {
                                *to = kts;
                            }
                            _ => gaps.push((icao.clone(), conditions, kts, kts, issue.clone())),
                        }
                    }
                }
            }
            gaps
        }

        fn print(title: &str, gaps: &[Gap]) {
            println!("{title}");
            for (icao, conditions, from, to, issue) in gaps {
                println!("  {icao} {conditions:?} VRB {from}-{to} kt: no flow, \"{issue}\"");
            }
        }

        /// Every gap runs up to 60 kt. Only KPUB says its SOP gives no rule.
        fn expand(table: &[(&str, &[WeatherConditions], u8)]) -> Vec<Gap> {
            table
                .iter()
                .flat_map(|(icao, all_conditions, from)| {
                    let issue = match *icao {
                        "KPUB" => VARIABLE_WIND_NO_SOP_RULE,
                        _ => NO_RULE,
                    };
                    all_conditions.iter().map(move |conditions| {
                        (icao.to_string(), *conditions, *from, 60, issue.to_string())
                    })
                })
                .collect()
        }

        const ALL: &[WeatherConditions] = &[VFR, MVFR, IFR, LIFR];
        const VMC: &[WeatherConditions] = &[VFR, MVFR];
        // (airport, flight categories, lowest speed with no flow)
        let mut expected = [
            ("KAPA", ALL, 4),
            ("KASE", ALL, 11),
            ("KBJC", ALL, 4),
            ("KCFO", ALL, 4),
            ("KCOS", ALL, 4),
            ("KCPR", VMC, 4),
            ("KCYS", ALL, 4),
            ("KDEN", ALL, 4),
            // KEGE always has a flow
            ("KFMN", ALL, 4),
            ("KFNL", VMC, 4),
            ("KGJT", ALL, 4),
            ("KGUR", ALL, 5),
            ("KPUB", ALL, 4),
            ("KRAP", VMC, 4),
        ];
        let config = load_config();

        let without = gaps(&config, &HashMap::new());
        print(
            "Variable winds with no flow, no other airport's flow to follow:",
            &without,
        );
        assert_eq!(without, expand(&expected));

        // in a variable wind above calm, KDEN's flow can only come from its ATIS
        let with_kden = gaps(&config, &reference_flow("KDEN", "SOUTH CALM"));
        print(
            "Variable winds with no flow, KDEN in SOUTH CALM:",
            &with_kden,
        );
        for (icao, _, from) in &mut expected {
            *from = match *icao {
                "KAPA" => 11, // matchWhenWindLt 11
                "KCFO" => 10, // matchWhenTailwind 9: all of a variable wind counts
                _ => *from,
            };
        }
        assert_eq!(with_kden, expand(&expected));
    }

    #[test]
    fn unknown_config_fields_are_rejected() {
        let result = serde_json::from_value::<AirportProcedure>(serde_json::json!({
            "type": "combined",
            "flows": {},
            "rules": [{ "conds": ["VFR"], "useFlow": "X", "directionBound": null }]
        }));
        assert!(result.unwrap_err().to_string().contains("directionBound"));
    }

    #[test]
    fn atis_callsigns_match_vatis() {
        assert_eq!(AtisType::Combined.callsign("KAPA"), "KAPA_ATIS");
        assert_eq!(AtisType::Departure.callsign("KDEN"), "KDEN_D_ATIS");
        assert_eq!(AtisType::Arrival.callsign("KDEN"), "KDEN_A_ATIS");
    }

    /// Airports in `ids.json` without a station in `static/vatis.json`. The IDS
    /// shows their flows by their `ids.json` names.
    const WITHOUT_VATIS: [&str; 1] = ["KRAP"];

    /// The preset names of each station in `static/vatis.json` (the facility's vATIS
    /// profile), by airport and ATIS type.
    fn vatis_presets() -> HashMap<(String, AtisType), HashSet<String>> {
        let file_s = fs::read_to_string("../static/vatis.json").unwrap();
        let profile: serde_json::Value = serde_json::from_str(&file_s).unwrap();
        let mut presets: HashMap<(String, AtisType), HashSet<String>> = HashMap::new();
        for station in profile["stations"].as_array().unwrap() {
            let atis_type = match station["atisType"].as_str().unwrap() {
                "Combined" => AtisType::Combined,
                "Departure" => AtisType::Departure,
                "Arrival" => AtisType::Arrival,
                other => panic!("unknown atisType {other}"),
            };
            let names = station["presets"]
                .as_array()
                .unwrap()
                .iter()
                .map(|preset| preset["name"].as_str().unwrap().to_string());
            presets
                .entry((
                    station["identifier"].as_str().unwrap().to_string(),
                    atis_type,
                ))
                .or_default()
                .extend(names);
        }
        presets
    }

    /// The flow of KDEN's arrival flows that has `variant` as a variant, e.g.
    /// SOUTH EAST for SOUTH EAST VISUAL (MORE SOUTH).
    fn kden_converging_flow_of<'a>(config: &'a ConfigIDS, variant: &str) -> &'a str {
        let AirportProcedure::Split(kden) = &config.0["KDEN"] else {
            panic!("KDEN is a split airport");
        };
        kden.arr_flows
            .iter()
            .find(|(_, flow)| flow.variants.iter().any(|v| v.flow == variant))
            .map(|(name, _)| name.as_str())
            .unwrap_or_else(|| panic!("{variant} is no flow's variant"))
    }

    /// Each airport's flows by ATIS type: the flows the IDS can show by name, and
    /// the variants of converging arrival flows, which it never shows by name.
    fn named_flows(config: &ConfigIDS) -> Vec<(String, AtisType, Vec<String>, Vec<String>)> {
        let mut sides = Vec::new();
        let mut airports: Vec<_> = config.0.iter().collect();
        airports.sort_by_key(|(icao, _)| icao.as_str());
        for (icao, procedure) in airports {
            match procedure {
                AirportProcedure::Combined(proc) => {
                    let mut named: Vec<_> = proc.flows.values().map(|f| f.name.clone()).collect();
                    named.sort();
                    sides.push((icao.clone(), AtisType::Combined, named, Vec::new()));
                }
                AirportProcedure::Split(proc) => {
                    for (atis_type, flows) in [
                        (AtisType::Departure, &proc.dep_flows),
                        (AtisType::Arrival, &proc.arr_flows),
                    ] {
                        let variants: HashSet<&str> = flows
                            .values()
                            .flat_map(|flow| &flow.variants)
                            .map(|variant| variant.flow.as_str())
                            .collect();
                        let (mut variants, mut named): (Vec<String>, Vec<String>) = flows
                            .keys()
                            .cloned()
                            .partition(|name| variants.contains(name.as_str()));
                        variants.sort();
                        named.sort();
                        sides.push((icao.clone(), atis_type, named, variants));
                    }
                }
            }
        }
        sides
    }

    /// Every flow the IDS can show by name, departures and arrivals, at every
    /// airport, is a preset of the airport's vATIS station for it in
    /// `static/vatis.json`, by exactly that name, and the variants of KDEN's
    /// converging arrival flows are not (vzdv-work#17: the flow is "only references
    /// to the vatis.json entry"). Airports without a station are listed in
    /// [`WITHOUT_VATIS`].
    #[test]
    fn flow_names_are_vatis_presets() {
        let config = load_config();
        let presets = vatis_presets();
        let (mut named_checked, mut variants_checked) = (0, 0);
        for (icao, atis_type, named, variants) in named_flows(&config) {
            let Some(station) = presets.get(&(icao.clone(), atis_type)) else {
                assert!(
                    WITHOUT_VATIS.contains(&icao.as_str()),
                    "{icao} has no {atis_type:?} station in vatis.json and is not in WITHOUT_VATIS"
                );
                continue;
            };
            for name in &named {
                assert!(
                    station.contains(name),
                    "{icao} {atis_type:?} flow {name} is not a vATIS preset"
                );
                named_checked += 1;
            }
            for variant in &variants {
                assert!(
                    !station.contains(variant),
                    "{icao} {atis_type:?} variant {variant} is a vATIS preset"
                );
                variants_checked += 1;
            }
        }
        // KDEN: 13 departure and 14 arrival flows, 10 variants
        assert!(named_checked >= 27, "{named_checked}");
        assert_eq!(variants_checked, 10);
        for icao in WITHOUT_VATIS {
            assert!(config.0.contains_key(icao), "{icao} is not in ids.json");
            assert!(
                !presets.keys().any(|(station, _)| station == icao),
                "{icao} has a vATIS station now: take it out of WITHOUT_VATIS"
            );
        }
    }

    /// What the IDS shows as each side's flow, chosen by a vATIS preset or by the
    /// wind rules in any weather, is a preset of the airport's vATIS station, never a
    /// variant; a converging flow keeps its name and has its variant's runways.
    #[test]
    fn shown_flow_names_are_vatis_presets() {
        let config = load_config();
        let presets = vatis_presets();
        let is_preset = |icao: &str, atis_type: AtisType, name: &str| {
            presets
                .get(&(icao.to_string(), atis_type))
                .map_or(WITHOUT_VATIS.contains(&icao), |names| names.contains(name))
        };
        let check = |icao: &str, flow: &ResolvedFlow, what: &str| {
            let (dep_type, arr_type) = match config.0[icao] {
                AirportProcedure::Split(_) => (AtisType::Departure, AtisType::Arrival),
                AirportProcedure::Combined(_) => (AtisType::Combined, AtisType::Combined),
            };
            for (side, atis_type) in [(&flow.dep, dep_type), (&flow.arr, arr_type)] {
                let Some(side) = side else { continue };
                assert!(
                    is_preset(icao, atis_type, &side.name),
                    "{icao} {what}: {atis_type:?} {} is not a vATIS preset",
                    side.name
                );
                if let Some(variant) = &side.variant {
                    let AirportProcedure::Split(proc) = &config.0[icao] else {
                        panic!("{icao} {what}: a combined flow has a variant");
                    };
                    assert_eq!(proc.arr_flows[variant].rwys, side.rwys, "{icao} {what}");
                    assert_eq!(
                        kden_converging_flow_of(&config, variant),
                        side.name,
                        "{icao} {what}"
                    );
                }
            }
        };
        let mut shown_variants = HashSet::new();
        let mut airports: Vec<_> = config.0.keys().cloned().collect();
        airports.sort();
        for icao in &airports {
            for conditions in [
                WeatherConditions::VFR,
                WeatherConditions::MVFR,
                WeatherConditions::IFR,
                WeatherConditions::LIFR,
            ] {
                for kts in [0, 5, 10, 15, 20, 25, 30, 40] {
                    for dir in 1..=360 {
                        let weather = weather(&icao[1..], conditions, (dir, kts, 0));
                        let flow = resolve(&config, icao, Some(&weather), &[]);
                        check(icao, &flow, &format!("{conditions:?} {dir:03}{kts:02}KT"));
                        if let Some(variant) = flow.arr.as_ref().and_then(|a| a.variant.clone()) {
                            shown_variants.insert(variant);
                        }
                    }
                }
            }
        }
        // the wind rules reach every variant
        assert_eq!(shown_variants.len(), 10, "{shown_variants:?}");
        // a vATIS preset on any airport's station, in a wind inside and outside the
        // converging bands, is shown by its own name
        for ((icao, atis_type), names) in &presets {
            if !config.0.contains_key(icao) {
                continue;
            }
            for name in names {
                for wind in [(150, 15, 0), (60, 15, 0), (0, 0, 0)] {
                    let weather = weather(&icao[1..], WeatherConditions::VFR, wind);
                    let flow = resolve(
                        &config,
                        icao,
                        Some(&weather),
                        &[atis(icao, *atis_type, name)],
                    );
                    let what = format!("ATIS {name} {:03}{:02}KT", wind.0, wind.1);
                    check(icao, &flow, &what);
                    let side = match atis_type {
                        AtisType::Arrival => &flow.arr,
                        _ => &flow.dep,
                    };
                    let side = side
                        .as_ref()
                        .unwrap_or_else(|| panic!("{icao} {what}: no flow"));
                    assert_eq!(
                        (side.name.as_str(), side.source),
                        (name.as_str(), FlowSource::Atis),
                        "{icao} {what}"
                    );
                }
            }
        }
    }

    // COS tests

    /// KCOS (17/35) takes the runway that faces the wind. Its flows change at
    /// 080 and 260 true, each 8° from the crosswind line (088 / 268 true).
    #[test]
    fn kcos_flows_face_the_wind() {
        let config = load_config();
        for (metar, expected) in [
            ("KCOS 121854Z 25512KT 10SM FEW120 08/M08 A3012", "SOUTH VMC"),
            ("KCOS 121854Z 25012KT 10SM FEW120 08/M08 A3012", "SOUTH VMC"),
            ("KCOS 121854Z 26012KT 10SM FEW120 08/M08 A3012", "NORTH VMC"),
            ("KCOS 121854Z 08012KT 10SM FEW120 08/M08 A3012", "SOUTH VMC"),
            ("KCOS 121854Z 07012KT 10SM FEW120 08/M08 A3012", "NORTH VMC"),
            (
                "KCOS 121854Z 25512KT 2SM BR OVC005 03/02 A3012",
                "SOUTH IMC",
            ),
            (
                "KCOS 121854Z 26012KT 2SM BR OVC005 03/02 A3012",
                "NORTH IMC",
            ),
        ] {
            let weather = crate::aviation::parse_metar(metar).unwrap();
            let flow = resolve(&config, "KCOS", Some(&weather), &[]);
            assert_eq!(flow.dep_name(), Some(expected), "{metar}");
            let rwys = if expected.starts_with("SOUTH") {
                ["17L", "17R"]
            } else {
                ["35L", "35R"]
            };
            let dep = flow.dep.as_ref().unwrap();
            assert_eq!(sorted_rwy_names(&dep.rwys), rwys, "{metar}");
        }
    }

    /// What KAPA and KCFO do in each KDEN departure flow (decided 2026-12-13).
    /// `Some((vmc, imc))`: follow KDEN to that flow. `None`: stay on the
    /// airport's own weather rule, the stated fallback. Both airports have
    /// the same flow names, so one table serves both.
    const KDEN_FLOW_TABLE: [(&str, Option<(&str, &str)>); 13] = [
        ("NORTH CALM", Some(("NORTH VMC", "NORTH IMC"))),
        ("NORTH EAST", Some(("NORTH VMC", "NORTH IMC"))),
        ("NORTH WEST", Some(("NORTH VMC", "NORTH IMC"))),
        ("NORTH ALL", Some(("NORTH VMC", "NORTH IMC"))),
        ("SOUTH CALM", Some(("SOUTH VMC", "SOUTH IMC"))),
        ("SOUTH EAST", Some(("SOUTH VMC", "SOUTH IMC"))),
        ("SOUTH WEST (VMC)", Some(("SOUTH VMC", "SOUTH IMC"))),
        ("SOUTH WEST (IMC)", Some(("SOUTH VMC", "SOUTH IMC"))),
        ("SOUTH ALL", Some(("SOUTH VMC", "SOUTH IMC"))),
        ("EAST ALL", None),
        ("WEST ALL", None),
        ("HONEY BADGER (ARR)", None),
        ("HONEY BADGER (DEP)", None),
    ];

    /// Every KDEN departure flow in `ids.json` has a row in `KDEN_FLOW_TABLE`,
    /// and KAPA and KCFO each do what the row says. The wind (300 at 5 kt) is
    /// light enough to follow KDEN, and their own rules give NORTH, so a
    /// fallback is told from a followed flow by its source.
    #[test]
    fn kapa_and_kcfo_follow_the_table_in_every_kden_flow() {
        let config = load_config();
        let AirportProcedure::Split(kden) = &config.0["KDEN"] else {
            panic!("KDEN is not a split airport");
        };
        let mut in_config: Vec<&str> = kden.dep_flows.keys().map(String::as_str).collect();
        in_config.sort_unstable();
        let mut in_table: Vec<&str> = KDEN_FLOW_TABLE.iter().map(|(flow, _)| *flow).collect();
        in_table.sort_unstable();
        assert_eq!(
            in_config, in_table,
            "a KDEN departure flow is missing from KDEN_FLOW_TABLE"
        );

        for icao in ["KAPA", "KCFO"] {
            for (kden_flow, row) in KDEN_FLOW_TABLE {
                let current = reference_flow("KDEN", kden_flow);
                for (is_imc, weather) in [
                    (false, metar_with_wind(icao, "30005KT")),
                    (true, ifr_metar_with_wind(icao, "30005KT")),
                ] {
                    let flow = config.0[icao].resolve(icao, Some(&weather), &[], &current);
                    let (expected, source) = match row {
                        Some((vmc, imc)) => (if is_imc { imc } else { vmc }, FlowSource::Matched),
                        None => (
                            if is_imc { "NORTH IMC" } else { "NORTH VMC" },
                            FlowSource::Weather,
                        ),
                    };
                    let at = format!("{icao}, KDEN {kden_flow}, {}", weather.raw);
                    assert_eq!(flow.dep_name(), Some(expected), "{at}");
                    assert_eq!(flow.arr_name(), Some(expected), "{at}");
                    assert_eq!(flow.dep.unwrap().source, source, "{at}");
                    assert!(flow.issues.is_empty(), "{at}");
                }
            }
        }
    }

    /// With KDEN on SOUTH ALL, KAPA follows it south in a light north-west
    /// wind instead of staying on its own rule (NORTH).
    #[test]
    fn kapa_follows_kden_south_all() {
        let config = load_config();
        let kden = reference_flow("KDEN", "SOUTH ALL");
        for (weather, expected) in [
            (metar_with_wind("KAPA", "30005KT"), "SOUTH VMC"),
            (ifr_metar_with_wind("KAPA", "30005KT"), "SOUTH IMC"),
        ] {
            let flow = config.0["KAPA"].resolve("KAPA", Some(&weather), &[], &kden);
            assert_eq!(flow.dep_name(), Some(expected), "{}", weather.raw);
            assert_eq!(
                flow.dep.unwrap().source,
                FlowSource::Matched,
                "{}",
                weather.raw
            );
        }
    }

    /// APA SOP 4.3.1: KAPA uses DEN's flow unless the wind favors another flow
    /// and is greater than 10 kt, the gust counting when there is one.
    #[test]
    fn kapa_follows_kden_up_to_10_kt_with_gusts() {
        let config = load_config();
        let kden = reference_flow("KDEN", "SOUTH ALL");
        for (wind, expected, source) in [
            ("30010KT", "SOUTH VMC", FlowSource::Matched),
            ("30011KT", "NORTH VMC", FlowSource::Weather),
            ("30008G11KT", "NORTH VMC", FlowSource::Weather),
        ] {
            let weather = metar_with_wind("KAPA", wind);
            let flow = config.0["KAPA"].resolve("KAPA", Some(&weather), &[], &kden);
            assert_eq!(flow.dep_name(), Some(expected), "{wind}");
            assert_eq!(flow.dep.unwrap().source, source, "{wind}");
        }
    }

    /// The tailwind component in whole knots: (direction, speed, gust) on a
    /// runway heading in degrees true.
    #[test]
    fn tailwind_component() {
        for (wind, heading, expected) in [
            ((360, 10, 0), 180, 10), // straight behind
            ((180, 10, 0), 180, 0),  // headwind
            ((90, 25, 0), 180, 0),   // straight across
            ((270, 25, 0), 180, 0),
            ((300, 18, 0), 180, 9), // 120° off the nose: half of it
            ((300, 20, 0), 180, 10),
            ((330, 10, 0), 180, 9), // 8.66
            ((180, 9, 0), 360, 9),
            ((360, 10, 0), 360, 0),
            ((360, 5, 10), 180, 10), // the gust counts
            ((0, 5, 0), 180, 5),     // VRB05KT: all of it
            ((0, 5, 12), 360, 12),   // VRB05G12KT
            ((0, 0, 0), 180, 0),     // calm
        ] {
            assert_eq!(
                tailwind_kts(wind, heading),
                expected,
                "{wind:?} on {heading}"
            );
        }
    }

    /// CFO SOP 5-3: KCFO lands in DEN's direction unless "tailwind components
    /// of more than 9 knots exist". KDEN south puts KCFO on runway 17 (180°
    /// true), KDEN north on 35 (360°); over 9 kt of tailwind KCFO takes its
    /// own rule, which here faces the wind.
    #[test]
    fn kcfo_follows_kden_with_a_tailwind_up_to_9_kt() {
        let config = load_config();
        for (kden_flow, wind, expected, source) in [
            ("SOUTH ALL", "36009KT", "SOUTH VMC", FlowSource::Matched),
            ("SOUTH ALL", "36010KT", "NORTH VMC", FlowSource::Weather),
            // more total wind, the same tailwind
            ("SOUTH ALL", "33010KT", "SOUTH VMC", FlowSource::Matched),
            ("SOUTH ALL", "30018KT", "SOUTH VMC", FlowSource::Matched),
            ("SOUTH ALL", "30020KT", "NORTH VMC", FlowSource::Weather),
            ("SOUTH CALM", "30018KT", "SOUTH VMC", FlowSource::Matched),
            ("NORTH ALL", "18009KT", "NORTH VMC", FlowSource::Matched),
            ("NORTH ALL", "18010KT", "SOUTH VMC", FlowSource::Weather),
            ("NORTH ALL", "12018KT", "NORTH VMC", FlowSource::Matched),
            ("NORTH ALL", "15012KT", "SOUTH VMC", FlowSource::Weather),
            ("NORTH EAST", "12018KT", "NORTH VMC", FlowSource::Matched),
        ] {
            let kden = reference_flow("KDEN", kden_flow);
            let weather = metar_with_wind("KCFO", wind);
            let flow = config.0["KCFO"].resolve("KCFO", Some(&weather), &[], &kden);
            let at = format!("KDEN {kden_flow}, {wind}");
            assert_eq!(flow.dep_name(), Some(expected), "{at}");
            assert_eq!(flow.arr_name(), Some(expected), "{at}");
            assert_eq!(flow.dep.unwrap().source, source, "{at}");
            assert!(flow.issues.is_empty(), "{at}");
        }

        // the same in IFR, with the IMC flows
        let kden = reference_flow("KDEN", "SOUTH ALL");
        for (wind, expected, source) in [
            ("30018KT", "SOUTH IMC", FlowSource::Matched),
            ("30020KT", "NORTH IMC", FlowSource::Weather),
        ] {
            let weather = ifr_metar_with_wind("KCFO", wind);
            let flow = config.0["KCFO"].resolve("KCFO", Some(&weather), &[], &kden);
            assert_eq!(flow.dep_name(), Some(expected), "{wind}");
            assert_eq!(flow.dep.unwrap().source, source, "{wind}");
        }
    }

    /// CFO SOP 5-3 does not mention gusts, so the gust counts when there is
    /// one. A variable wind has no direction and may blow from behind, so all
    /// of it counts: it is not taken as calm (#15). Over 9 kt it matches no
    /// rule of KCFO's own, which all have a direction except the calm ones.
    #[test]
    fn kcfo_tailwind_counts_gusts_and_variable_winds() {
        use FlowSource::{Matched, Weather};
        let config = load_config();
        for (kden_flow, wind, expected) in [
            ("SOUTH ALL", "36005G09KT", Some(("SOUTH VMC", Matched))),
            ("SOUTH ALL", "36005G10KT", Some(("NORTH VMC", Weather))),
            ("SOUTH ALL", "30010G18KT", Some(("SOUTH VMC", Matched))),
            ("SOUTH ALL", "30010G20KT", Some(("NORTH VMC", Weather))),
            // a gusty crosswind has no tailwind
            ("SOUTH ALL", "27010G30KT", Some(("SOUTH VMC", Matched))),
            ("SOUTH ALL", "VRB03KT", Some(("SOUTH VMC", Matched))),
            ("SOUTH ALL", "VRB09KT", Some(("SOUTH VMC", Matched))),
            ("SOUTH ALL", "VRB10KT", None),
            ("SOUTH ALL", "VRB05G10KT", None),
            // calm would take KCFO's calm rule, SOUTH VMC
            ("NORTH ALL", "VRB09KT", Some(("NORTH VMC", Matched))),
            ("NORTH ALL", "VRB10KT", None),
        ] {
            let kden = reference_flow("KDEN", kden_flow);
            let weather = metar_with_wind("KCFO", wind);
            let flow = config.0["KCFO"].resolve("KCFO", Some(&weather), &[], &kden);
            let at = format!("KDEN {kden_flow}, {wind}");
            match expected {
                Some((name, source)) => {
                    assert_eq!(flow.dep_name(), Some(name), "{at}");
                    assert_eq!(flow.dep.unwrap().source, source, "{at}");
                }
                None => {
                    assert_eq!((flow.dep_name(), flow.arr_name()), (None, None), "{at}");
                    assert_eq!(flow.issues, [NO_RULE], "{at}");
                }
            }
        }
    }

    /// Only KCFO has a tailwind limit: KAPA still goes by its total wind, gust
    /// included (APA SOP 4.3.1), so a crosswind of 11 kt takes it off DEN's
    /// flow and a tailwind of 10 kt does not.
    #[test]
    fn kapa_still_goes_by_total_wind() {
        let config = load_config();
        for (icao, procedure) in &config.0 {
            if let AirportProcedure::Combined(CombinedProcedure {
                try_match: Some(try_match),
                ..
            }) = procedure
            {
                assert_eq!(
                    try_match.match_when_tailwind.is_some(),
                    icao == "KCFO",
                    "{icao}"
                );
            }
        }
        let kden = reference_flow("KDEN", "SOUTH ALL");
        for (wind, expected, source) in [
            ("27011KT", "NORTH VMC", FlowSource::Weather),
            ("27008G11KT", "NORTH VMC", FlowSource::Weather),
            ("36010KT", "SOUTH VMC", FlowSource::Matched),
        ] {
            let weather = metar_with_wind("KAPA", wind);
            let flow = config.0["KAPA"].resolve("KAPA", Some(&weather), &[], &kden);
            assert_eq!(flow.dep_name(), Some(expected), "{wind}");
            assert_eq!(flow.dep.unwrap().source, source, "{wind}");
        }
    }

    /// CFO SOP 5-3 keeps KCFO landing in DEN's direction unless the tailwind
    /// is over 9 kt, so a crosswind of any speed, gusts included, keeps it on
    /// DEN's flow. KCFO's runway 17 points 180° true and 35 points 360°, so
    /// 090 and 270 are straight across them.
    #[test]
    fn kcfo_follows_kden_in_a_crosswind() {
        let config = load_config();
        for (kden_flow, weather, expected) in [
            ("SOUTH ALL", metar_with_wind("KCFO", "27015KT"), "SOUTH VMC"),
            (
                "SOUTH ALL",
                metar_with_wind("KCFO", "27025G35KT"),
                "SOUTH VMC",
            ),
            (
                "SOUTH ALL",
                ifr_metar_with_wind("KCFO", "27015KT"),
                "SOUTH IMC",
            ),
            ("NORTH ALL", metar_with_wind("KCFO", "09015KT"), "NORTH VMC"),
            (
                "NORTH ALL",
                metar_with_wind("KCFO", "09025G35KT"),
                "NORTH VMC",
            ),
            (
                "NORTH ALL",
                ifr_metar_with_wind("KCFO", "09015KT"),
                "NORTH IMC",
            ),
        ] {
            let kden = reference_flow("KDEN", kden_flow);
            let flow = config.0["KCFO"].resolve("KCFO", Some(&weather), &[], &kden);
            let at = format!("KDEN {kden_flow}, {}", weather.raw);
            assert_eq!(flow.dep_name(), Some(expected), "{at}");
            assert_eq!(flow.arr_name(), Some(expected), "{at}");
            assert_eq!(flow.dep.unwrap().source, FlowSource::Matched, "{at}");
        }
    }
}
