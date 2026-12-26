//! Checking one flight plan against the rules.
//!
//! # Which rules are for a flight
//!
//! Each condition of a confirmed rule holds, doesn't, or can't be told (no
//! equipment filed, an unknown aircraft type, no flow). When one doesn't hold,
//! the rule isn't for the flight. Else, when one can't be told, the rule isn't
//! applied, and the verdict lists it under `not_applied` with the reason. Drafts
//! are never looked at.
//!
//! `first_names_in` and `last_names_in` look at two names, and there a filed
//! procedure is also its plain name: CONNR8 is `CONNR#` and `CONNR`. In
//! `requires`, `CONNR#` is only the filed procedure and `CONNR` only the fix.
//!
//! When the first name is a fix with radial and distance (`BRL245009`), as in a
//! route changed in flight, a rule on the start or on the whole route isn't
//! applied either.
//!
//! # When two rules meet
//!
//! 1. Where a rule of an LOA and one of an SOP contradict ([`contradict`]), the
//!    LOA's judges alone, whether the plan meets it or not. The SOP's is listed
//!    under `set_aside`. An `allows` rule of an LOA sets aside every SOP rule
//!    with a route requirement at the same place.
//! 2. Any other two that contradict both give a finding marked `conflict`, and
//!    neither judges. The log names each such pair once, for a plan of
//!    [`Checker::check_all`]; nothing of a route someone typed is logged.
//!
//! Rules that don't contradict each judge for themselves.
//!
//! # The verdict
//!
//! Its level is that of the worst finding without a conflict. With none, the
//! route is Checked if at least one rule with `requires` judged it, and else
//! could not be validated, with the reason. An `expect` rule gives an Info
//! finding, which never changes the level.
//!
//! A finding about the route marks the names it is about in the text as filed:
//! the first one, the last one, or, for a rule on the whole route, those that
//! are in the way of the expected one.

use super::{
    aircraft::AircraftTypes,
    conflict::{contradict, sets_aside},
    equipment::rnav,
    parse::{ParsedRoute, RouteName, parse_route},
    rules::{
        At, Condition, DocumentKind, Effect, Engine, Expectation, Level, Name, Requirement,
        RouteRules, Rule, RuleFile, Status,
    },
};
use crate::{
    config::ConfigIDS,
    ids::{AirportProcedure, SplitProcedure, arr_entry, ids_ident},
};
use itertools::Itertools;
use log::warn;
use serde::Serialize;
use std::{
    cmp::Reverse,
    collections::{BTreeSet, HashMap},
    ops::Range,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

/// What the check looks at in a flight plan, as the site has it. Empty is not
/// filed, or not known.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Plan {
    /// ICAO code, like the arrival.
    pub departure: String,
    pub arrival: String,
    pub route: String,
    /// The cruise altitude in hundreds of feet, three digits: `350`. Anything
    /// else is not one clear altitude.
    pub altitude: String,
    /// `IFR` or `VFR`.
    pub flight_rules: String,
    /// The ICAO type designator: `B738`.
    pub aircraft_type: String,
    /// The FAA suffix: `L`.
    pub equipment_suffix: String,
    /// The ICAO form's codes: `M-SDE2E3FGHIRWXY/LB1`.
    pub equipment_codes: String,
    /// The filed true airspeed, in knots.
    pub true_airspeed: String,
    /// The departure airport's active departure flow, by its name in `ids.json`.
    pub departure_flow: String,
    /// The arrival airport's active arrival flow. For a flow with variants, the
    /// variant's name ([`crate::ids::FlowSide::shown_flow`]), which has the runways.
    pub arrival_flow: String,
}

/// What the rules say about a flight plan.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Verdict {
    pub level: VerdictLevel,
    /// How many rules with `requires` judged the flight. One that is set aside
    /// or in a conflict doesn't.
    pub checked: usize,
    /// The worst first.
    pub findings: Vec<Finding>,
    pub set_aside: Vec<SetAside>,
    pub not_applied: Vec<NotApplied>,
    /// Why the route could not be validated.
    pub reason: Option<String>,
    /// [`RouteRules::version`].
    pub rules_version: String,
}

/// In order, the worst first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VerdictLevel {
    /// A `required` rule is broken.
    Invalid,
    /// An `advised` rule is broken.
    Warning,
    /// ZDV prefers another route.
    PreferredRoute,
    /// Only for a finding: what the flight will get.
    Info,
    /// The rules that judged the route are met.
    Checked,
    CouldNotValidate,
}

/// What one rule says about the plan.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Finding {
    pub level: VerdictLevel,
    /// The rule's own sentence.
    pub reason: String,
    /// `CONNR# or BAYLR# first`, `At or below FL340`.
    pub expected: String,
    /// `ROCKI7 first`, `FL380`. None with [`VerdictLevel::Info`].
    pub filed: Option<String>,
    /// The places in [`Plan::route`] that the finding is about, in bytes.
    pub marks: Vec<Range<usize>>,
    /// The rule's id.
    pub rule: String,
    pub document: String,
    pub revision: Option<String>,
    pub section: Option<String>,
    pub page: Option<u32>,
    /// The rule contradicts another one that is for this flight, so it doesn't
    /// judge. The plan may meet it.
    pub conflict: bool,
}

/// A rule of an SOP that an LOA is above.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SetAside {
    pub rule: String,
    /// The LOA's rule.
    pub by: String,
}

/// A rule that may be for the flight or not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NotApplied {
    pub rule: String,
    pub reason: String,
}

/// The rules and what they need, and the verdicts of the last [`Self::check_all`].
/// The default has no rules.
#[derive(Debug, Default)]
pub struct Checker {
    rules: RouteRules,
    aircraft: Option<AircraftTypes>,
    /// The airports of `ids.json` with corridors, gates and their flows.
    airports: HashMap<String, SplitProcedure>,
    /// The rules never change in a checker, so the plan alone is the key.
    kept: Mutex<HashMap<Plan, Arc<Verdict>>>,
    evaluations: AtomicU64,
}

/// Whether something holds. The error says why that can't be told.
type Answer = Result<bool, String>;

/// A plan as the conditions look at it.
struct Flight<'a> {
    plan: &'a Plan,
    departure: String,
    arrival: String,
    route: ParsedRoute,
    aircraft_type: String,
    engine: Result<Engine, String>,
    rnav: Answer,
    true_airspeed: Result<u32, String>,
    altitude_ft: Result<u32, String>,
}

impl Checker {
    pub fn new(rules: RouteRules, aircraft: Option<AircraftTypes>, ids: &ConfigIDS) -> Self {
        let airports = ids.0.iter().filter_map(|(icao, airport)| match airport {
            AirportProcedure::Split(procedure) => Some((icao.clone(), procedure.clone())),
            AirportProcedure::Combined(_) => None,
        });
        Self {
            rules,
            aircraft,
            airports: airports.collect(),
            kept: Mutex::default(),
            evaluations: AtomicU64::new(0),
        }
    }

    pub fn rules(&self) -> &RouteRules {
        &self.rules
    }

    /// The verdicts of all plans there are now, in their order. A plan that was
    /// in the last call, the same in every field, isn't evaluated again. The
    /// verdicts of plans that aren't in this call are forgotten.
    pub fn check_all(&self, plans: &[Plan]) -> Vec<Arc<Verdict>> {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let mut used: HashMap<Plan, Arc<Verdict>> = HashMap::with_capacity(plans.len());
        let verdicts = plans
            .iter()
            .map(|plan| {
                if let Some(verdict) = used.get(plan) {
                    return verdict.clone();
                }
                let (plan, verdict) = kept
                    .remove_entry(plan)
                    .unwrap_or_else(|| (plan.clone(), Arc::new(self.evaluate(plan, true))));
                used.insert(plan, verdict.clone());
                verdict
            })
            .collect();
        *kept = used;
        verdicts
    }

    /// The verdict of one plan, like a route someone typed. Nothing of it is
    /// kept or logged.
    pub fn check_once(&self, plan: &Plan) -> Verdict {
        self.evaluate(plan, false)
    }

    /// How many plans were evaluated so far.
    pub fn evaluations(&self) -> u64 {
        self.evaluations.load(Ordering::Relaxed)
    }

    fn evaluate(&self, plan: &Plan, log_conflicts: bool) -> Verdict {
        self.evaluations.fetch_add(1, Ordering::Relaxed);
        let mut verdict = Verdict {
            level: VerdictLevel::CouldNotValidate,
            checked: 0,
            findings: Vec::new(),
            set_aside: Vec::new(),
            not_applied: Vec::new(),
            reason: None,
            rules_version: self.rules.version.clone(),
        };
        let flight = self.flight(plan);
        verdict.reason = if self.rules.rules.is_empty() {
            Some("No rules loaded.")
        } else {
            match plan.flight_rules.trim().to_uppercase().as_str() {
                "IFR" | "I" if plan.route.trim().is_empty() => Some("The filed route is empty."),
                "IFR" | "I" if flight.route.names.is_empty() => {
                    Some("The filed route could not be read.")
                }
                "IFR" | "I" => None,
                "VFR" | "V" => Some("This is a VFR flight plan."),
                _ => Some("This is not an IFR flight plan."),
            }
        }
        .map(str::to_string);
        if verdict.reason.is_some() {
            return verdict;
        }

        // the rules that are for the flight
        let mut applied: Vec<(&Rule, &RuleFile)> = Vec::new();
        for rule in &self.rules.rules {
            if rule.status == Status::Draft {
                continue;
            }
            match self.is_for(rule, &flight) {
                Ok(true) => applied.extend(self.rules.file(&rule.file).map(|file| (rule, file))),
                Ok(false) => {}
                Err(reason) => verdict.not_applied.push(NotApplied {
                    rule: rule.id.clone(),
                    reason,
                }),
            }
        }

        // those that judge it, without the SOPs' that an LOA is above
        let mut judges: Vec<(&Rule, &RuleFile, &Requirement)> = Vec::new();
        for (rule, file) in &applied {
            let Effect::Requires(requirement) = &rule.effect else {
                continue;
            };
            let above = applied.iter().find(|(loa, loa_file)| {
                file.kind == DocumentKind::Sop
                    && loa_file.kind == DocumentKind::Loa
                    && sets_aside(&loa.effect, requirement)
            });
            match above {
                Some((loa, _)) => verdict.set_aside.push(SetAside {
                    rule: rule.id.clone(),
                    by: loa.id.clone(),
                }),
                None => judges.push((rule, file, requirement)),
            }
        }
        let mut in_conflict = BTreeSet::new();
        for (a, b) in (0..judges.len()).tuple_combinations() {
            if contradict(judges[a].2, judges[b].2) {
                in_conflict.extend([a, b]);
                if log_conflicts {
                    log_conflict(judges[a].0, judges[b].0, &flight);
                }
            }
        }

        for (index, (rule, file, requirement)) in judges.iter().enumerate() {
            let conflict = in_conflict.contains(&index);
            if !conflict {
                verdict.checked += 1;
            }
            let (is_met, filed) = flight.meets(requirement);
            if conflict || !is_met {
                verdict.findings.push(Finding {
                    filed: Some(filed),
                    marks: flight.marks(requirement),
                    conflict,
                    ..finding(rule, file, expected(requirement))
                });
            }
        }
        for (rule, file) in &applied {
            if let Effect::Expects(expectation) = &rule.effect {
                let expected = expectation_text(expectation);
                verdict.findings.push(finding(rule, file, expected));
            }
        }
        verdict.findings.sort_by_key(|finding| finding.level);

        let worst = verdict
            .findings
            .iter()
            .filter(|finding| !finding.conflict && finding.level != VerdictLevel::Info)
            .map(|finding| finding.level)
            .min();
        let legs = || format!("{} to {}", flight.departure, flight.arrival);
        (verdict.level, verdict.reason) = if let Some(level) = worst {
            (level, None)
        } else if !in_conflict.is_empty() {
            let reason = "Two rules disagree.".to_string();
            (VerdictLevel::CouldNotValidate, Some(reason))
        } else if verdict.checked > 0 {
            (VerdictLevel::Checked, None)
        } else {
            let reason = if let Some(not_applied) = verdict.not_applied_text() {
                not_applied
            } else if !verdict.set_aside.is_empty() {
                format!("An LOA sets every rule for {} aside.", legs())
            } else {
                format!("No confirmed rule covers {}.", legs())
            };
            (VerdictLevel::CouldNotValidate, Some(reason))
        };
        verdict
    }

    fn flight<'a>(&self, plan: &'a Plan) -> Flight<'a> {
        let airport = |filed: &str| ids_ident(&filed.trim().to_uppercase());
        let route = parse_route(&plan.route, &plan.departure, &plan.arrival);
        let aircraft_type = plan.aircraft_type.trim().to_uppercase();
        let engine = match &self.aircraft {
            _ if aircraft_type.is_empty() => Err(NO_TYPE.to_string()),
            None => Err("there is no aircraft list".to_string()),
            Some(list) => list.engine(&aircraft_type).ok_or_else(|| {
                format!("aircraft type {aircraft_type} is not in the aircraft list")
            }),
        };
        // a 0 is what a form has when nothing was filed
        let number = |text: &str| {
            let is_number = text.bytes().all(|b| b.is_ascii_digit());
            let number = is_number.then(|| text.parse::<u32>().ok())?;
            number.filter(|number| *number > 0)
        };
        let altitude = plan.altitude.trim();
        Flight {
            plan,
            departure: airport(&plan.departure),
            arrival: airport(&plan.arrival),
            route,
            engine,
            aircraft_type,
            rnav: rnav(&plan.equipment_suffix, &plan.equipment_codes),
            true_airspeed: number(plan.true_airspeed.trim())
                .ok_or_else(|| "no filed true airspeed".to_string()),
            altitude_ft: match number(altitude) {
                Some(hundreds) if altitude.len() == 3 => Ok(hundreds * 100),
                _ if altitude.is_empty() => Err("no altitude filed".to_string()),
                _ => Err(format!("the filed altitude {altitude} is not a clear one")),
            },
        }
    }

    /// Whether the rule is for the flight. One for an altitude that isn't known,
    /// or for a start of the route that is gone, can't be told either.
    fn is_for(&self, rule: &Rule, flight: &Flight) -> Answer {
        if !self.all_hold(&rule.applies, flight)? {
            return Ok(false);
        }
        match rule.effect {
            Effect::Requires(Requirement::Altitude { .. }) => {
                flight.altitude_ft.as_ref().map_err(String::clone)?;
            }
            Effect::Requires(Requirement::Route {
                at: At::Start | At::Whole,
                ..
            }) if flight.route.starts_at_radial_and_distance() => {
                return Err(NO_START.to_string());
            }
            _ => {}
        }
        Ok(true)
    }

    /// No when one condition doesn't hold, whatever can't be told of the others.
    fn all_hold(&self, conditions: &[Condition], flight: &Flight) -> Answer {
        let mut answer = Ok(true);
        for condition in conditions {
            match self.holds(condition, flight) {
                Ok(true) => {}
                Ok(false) => return Ok(false),
                unknown => answer = answer.and(unknown),
            }
        }
        answer
    }

    fn holds(&self, condition: &Condition, flight: &Flight) -> Answer {
        let filed = |text: &str, missing: &str| match text {
            "" => Err(missing.to_string()),
            _ => Ok(text.to_string()),
        };
        let departure = || filed(&flight.departure, "no departure filed");
        let arrival = || filed(&flight.arrival, "no arrival filed");
        let aircraft_type = || filed(&flight.aircraft_type, NO_TYPE);
        let is_on = |runways: Vec<&str>, list: &[String]| {
            Ok(runways.iter().any(|rwy| list.iter().any(|on| on == rwy)))
        };
        match condition {
            Condition::Departure(list) => Ok(list.contains(&departure()?)),
            Condition::DepartureNot(list) => Ok(!list.contains(&departure()?)),
            Condition::Arrival(list) => Ok(list.contains(&arrival()?)),
            Condition::ArrivalNot(list) => Ok(!list.contains(&arrival()?)),
            Condition::FirstNamesIn(list) => Ok(flight
                .route
                .names
                .iter()
                .take(2)
                .any(|name| is_in(name, list))),
            Condition::FirstFixesNotIn(list) => {
                let mut first = flight.route.names.iter().take(2);
                Ok(!first.any(|name| list.contains(&name.name)))
            }
            Condition::LastNamesIn(list) => {
                let mut last = flight.route.names.iter().rev().take(2);
                Ok(last.any(|name| is_in(name, list)))
            }
            Condition::Engine(list) => flight.engine.clone().map(|engine| list.contains(&engine)),
            Condition::Type(list) => Ok(list.contains(&aircraft_type()?)),
            Condition::TypeNot(list) => Ok(!list.contains(&aircraft_type()?)),
            Condition::TasOver(knots) => flight.true_airspeed.clone().map(|tas| tas > *knots),
            Condition::TasMax(knots) => flight.true_airspeed.clone().map(|tas| tas <= *knots),
            Condition::FiledAtOrAboveFt(feet) => {
                flight.altitude_ft.clone().map(|filed| filed >= *feet)
            }
            Condition::Rnav(wanted) => flight.rnav.clone().map(|rnav| rnav == *wanted),
            Condition::DepRunway(list) => is_on(self.departure_runways(flight)?, list),
            Condition::ArrRunway(list) => is_on(self.arrival_runways(flight)?, list),
            Condition::Group(group) => {
                let mut answer = Ok(false);
                for set in &group.any {
                    match self.all_hold(set, flight) {
                        Ok(true) => return Ok(true),
                        Ok(false) => {}
                        unknown => answer = answer.and(unknown),
                    }
                }
                answer
            }
        }
    }

    /// The runways that the active departure flow gives the flight's SID.
    fn departure_runways(&self, flight: &Flight) -> Result<Vec<&str>, String> {
        let (icao, flow) = (&flight.departure, flight.plan.departure_flow.as_str());
        let airport = self.airports.get(icao).ok_or_else(|| no_flow(icao))?;
        let rwys = airport.dep_flows.get(flow).ok_or_else(|| no_flow(icao))?;
        let sid = flight.route.sid().ok_or("the route has no SID")?;
        let given = rwys
            .rwys
            .iter()
            .filter(|(_, sids)| sids.iter().any(|s| s == sid));
        some_runway(
            given.map(|(rwy, _)| rwy.as_str()).collect(),
            icao,
            flow,
            sid,
        )
    }

    /// The runways that the active arrival flow gives the flight's STAR, by its
    /// own name or its gate's.
    fn arrival_runways(&self, flight: &Flight) -> Result<Vec<&str>, String> {
        let (icao, flow) = (&flight.arrival, flight.plan.arrival_flow.as_str());
        let airport = self.airports.get(icao).ok_or_else(|| no_flow(icao))?;
        let rwys = airport.arr_flows.get(flow).ok_or_else(|| no_flow(icao))?;
        let star = flight.route.star().ok_or("the route has no STAR")?;
        let given = rwys.rwys.iter().filter(|(_, entries)| {
            let mut landing = entries
                .iter()
                .filter_map(|entry| arr_entry(&airport.arr_gates, entry));
            landing.any(|(_, stars)| stars.contains(&star))
        });
        some_runway(
            given.map(|(rwy, _)| rwy.as_str()).collect(),
            icao,
            flow,
            star,
        )
    }
}

const NO_TYPE: &str = "no aircraft type filed";
const NO_START: &str = "the route starts at a radial and distance, as one changed in flight does";

fn no_flow(icao: &str) -> String {
    format!("no flow is known for {icao}")
}

fn some_runway<'a>(
    runways: Vec<&'a str>,
    icao: &str,
    flow: &str,
    procedure: &str,
) -> Result<Vec<&'a str>, String> {
    if runways.is_empty() {
        return Err(format!("the flow {flow} of {icao} has no {procedure}"));
    }
    Ok(runways)
}

/// Whether the list has the filed name; a filed procedure is there under its
/// plain name too.
fn is_in(filed: &RouteName, list: &[Name]) -> bool {
    list.iter().any(|name| match (name, &filed.name) {
        (Name::Exact(name), Name::Procedure(filed)) => name == filed,
        (name, filed) => name == filed,
    })
}

impl Flight<'_> {
    /// Whether the plan meets the requirement, and what it has there.
    fn meets(&self, requirement: &Requirement) -> (bool, String) {
        match requirement {
            Requirement::Route { at, one_of } => {
                let names: Vec<&Name> = self.route.names.iter().map(|name| &name.name).collect();
                let is_met = one_of.iter().any(|sequence| {
                    let sequence: Vec<&Name> = sequence.iter().collect();
                    match at {
                        At::Start => names.starts_with(&sequence),
                        At::End => names.ends_with(&sequence),
                        At::Anywhere => names
                            .windows(sequence.len().max(1))
                            .any(|names| names == sequence),
                        At::Whole => names == sequence,
                    }
                });
                // as many names as the rule asks for
                let count = one_of.iter().map(Vec::len).max().unwrap_or(1);
                let filed = |names: &[RouteName]| names.iter().map(|name| &name.filed).join(" ");
                let count = count.min(self.route.names.len());
                let filed = match at {
                    At::Start => format!("{} first", filed(&self.route.names[..count])),
                    At::End => format!(
                        "{} last",
                        filed(&self.route.names[self.route.names.len() - count..])
                    ),
                    At::Anywhere | At::Whole => filed(&self.route.names),
                };
                (is_met, filed)
            }
            Requirement::Altitude { min_ft, max_ft } => match self.altitude_ft {
                Ok(filed) => (
                    min_ft.is_none_or(|min| filed >= min) && max_ft.is_none_or(|max| filed <= max),
                    altitude(filed),
                ),
                // such a rule isn't applied
                Err(_) => (true, String::new()),
            },
        }
    }

    /// The part of the filed route that a finding on this requirement is about.
    fn marks(&self, requirement: &Requirement) -> Vec<Range<usize>> {
        let names = &self.route.names;
        let marked: Vec<&RouteName> = match requirement {
            Requirement::Route { at, one_of } => match at {
                At::Start => names.first().into_iter().collect(),
                At::End => names.last().into_iter().collect(),
                At::Whole => in_the_way(names, one_of),
                At::Anywhere => Vec::new(),
            },
            Requirement::Altitude { .. } => Vec::new(),
        };
        marked.into_iter().map(|name| name.place.clone()).collect()
    }
}

/// The names that keep a route from being one of the sequences, the one it has
/// most in common with: those to take out. If names are only missing, the one
/// before the first gap (the first name, if the gap is before it).
fn in_the_way<'a>(names: &'a [RouteName], one_of: &[Vec<Name>]) -> Vec<&'a RouteName> {
    let closest = one_of
        .iter()
        .map(|sequence| (sequence, in_common(names, sequence)))
        .min_by_key(|(_, common)| Reverse(common[0][0]));
    let Some((sequence, common)) = closest else {
        return Vec::new();
    };
    let (mut extra, mut gap, mut next) = (Vec::new(), None, 0);
    for (index, name) in names.iter().enumerate() {
        // past the expected names that have no match
        while next < sequence.len()
            && name.name != sequence[next]
            && common[index][next + 1] == common[index][next]
        {
            gap.get_or_insert(index);
            next += 1;
        }
        if sequence.get(next) == Some(&name.name) {
            next += 1;
        } else {
            extra.push(name);
        }
    }
    if extra.is_empty() {
        let gap = gap.or((next < sequence.len()).then_some(names.len()));
        extra.extend(gap.and_then(|gap| names.get(gap.saturating_sub(1))));
    }
    extra
}

/// How many names two sequences have in common in the same order, from each name
/// of the one and of the other on.
fn in_common(names: &[RouteName], sequence: &[Name]) -> Vec<Vec<usize>> {
    let mut common = vec![vec![0; sequence.len() + 1]; names.len() + 1];
    for (index, name) in names.iter().enumerate().rev() {
        for (other, expected) in sequence.iter().enumerate().rev() {
            common[index][other] = if name.name == *expected {
                common[index + 1][other + 1] + 1
            } else {
                common[index + 1][other].max(common[index][other + 1])
            };
        }
    }
    common
}

impl Verdict {
    /// `2 rules not applied: no equipment filed; no aircraft type filed.` None
    /// when each rule could be told to be for the flight or not.
    pub fn not_applied_text(&self) -> Option<String> {
        let rules = match self.not_applied.len() {
            0 => return None,
            1 => "1 rule".to_string(),
            count => format!("{count} rules"),
        };
        let reasons = self.not_applied.iter().map(|rule| &rule.reason).unique();
        Some(format!("{rules} not applied: {}.", reasons.format("; ")))
    }
}

/// What the rule and its document give a finding.
fn finding(rule: &Rule, file: &RuleFile, expected: String) -> Finding {
    Finding {
        level: match rule.level {
            Level::Required => VerdictLevel::Invalid,
            Level::Advised => VerdictLevel::Warning,
            Level::Preferred => VerdictLevel::PreferredRoute,
            Level::Info => VerdictLevel::Info,
        },
        reason: rule.reason.clone(),
        expected,
        filed: None,
        marks: Vec::new(),
        rule: rule.id.clone(),
        document: file.document.clone(),
        revision: file.revision.clone(),
        section: rule.section.clone(),
        page: rule.page,
        conflict: false,
    }
}

/// `CONNR# or BAYLR# first`, `At or below FL340`.
fn expected(requirement: &Requirement) -> String {
    match requirement {
        Requirement::Route { at, one_of } => {
            let sequences: Vec<String> =
                one_of.iter().map(|names| names.iter().join(" ")).collect();
            let sequences = match sequences.as_slice() {
                [others @ .., last] if !others.is_empty() => {
                    format!("{} or {last}", others.join(", "))
                }
                all => all.concat(),
            };
            match at {
                At::Start => format!("{sequences} first"),
                At::End => format!("{sequences} last"),
                At::Anywhere => format!("{sequences} in the route"),
                At::Whole => sequences,
            }
        }
        Requirement::Altitude { min_ft, max_ft } => match (min_ft, max_ft) {
            (Some(min), Some(max)) if min == max => format!("At {}", altitude(*min)),
            (Some(min), Some(max)) => format!("{} to {}", altitude(*min), altitude(*max)),
            (Some(min), None) => format!("At or above {}", altitude(*min)),
            (None, Some(max)) => format!("At or below {}", altitude(*max)),
            (None, None) => String::new(),
        },
    }
}

/// `10,000 ft instead of climb via SID`, `direct CYS`.
fn expectation_text(expectation: &Expectation) -> String {
    let parts = [
        expectation.altitude_ft.map(altitude),
        expectation.speed.clone(),
        expectation.place.clone(),
        expectation
            .direct
            .as_ref()
            .map(|name| format!("direct {name}")),
    ];
    let given = parts.into_iter().flatten().join(", ");
    match &expectation.instead_of {
        Some(usual) if given.is_empty() => format!("not {usual}"),
        Some(usual) => format!("{given} instead of {usual}"),
        None => given,
    }
}

/// `FL340`, and `12,000 ft` under 18,000.
fn altitude(feet: u32) -> String {
    if feet >= 18_000 {
        format!("FL{:03}", feet / 100)
    } else if feet >= 1_000 {
        format!("{},{:03} ft", feet / 1_000, feet % 1_000)
    } else {
        format!("{feet} ft")
    }
}

/// Log two rules that contradict, once in the life of the process.
fn log_conflict(a: &Rule, b: &Rule, flight: &Flight) {
    static LOGGED: Mutex<BTreeSet<[String; 2]>> = Mutex::new(BTreeSet::new());
    let pair = [a.id.clone(), b.id.clone()];
    let mut logged = LOGGED.lock().unwrap_or_else(PoisonError::into_inner);
    if logged.insert(pair) {
        warn!(
            "IDS route rules: {} and {} disagree, first for {} to {}",
            a.id, b.id, flight.departure, flight.arrival
        );
    }
}
