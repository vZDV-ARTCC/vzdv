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
//! `first_fixes_not_in` looks at the fixes among the first two names only. `sid`
//! holds for any procedure filed first, whether the airport has it or not.
//!
//! # A STAR's own fix
//!
//! The fix a STAR is named after may be filed right before it: `IRK SHAIN SHAIN2`.
//! For a rule on the end or on a sequence `anywhere` it is part of the STAR there,
//! so the route meets `IRK SHAIN# last`. A sequence with the fix in it (`HANKI
//! ENCEE ENCEE#`) still asks for it: `HANKI ENCEE2` doesn't meet it. A rule on the
//! start or on the whole route compares every name.
//!
//! # A direct flight
//!
//! A route of `DCT` alone has no names. It meets the sequence `["DCT"]`, and no
//! other. So does one that only has the arrival's own code: `DEN` to KDEN.
//!
//! # A route changed in flight
//!
//! When the first name is a fix with radial and distance (`BRL245009`), what is
//! before it has been flown, and the route is judged by the names ahead:
//!
//! - A rule on the start or on the whole route isn't applied.
//! - One on the end is met by a sequence at the end, as in any route, or when the
//!   names ahead are the rest of one: `BRL245009 SHAIN2` meets `IRK SHAIN# last`.
//!   With no name ahead it isn't applied.
//! - One on a sequence `anywhere` is met when it is there, or when the names
//!   ahead begin with the rest of one. Else it isn't applied: the flight may
//!   have passed it.
//!
//! A route changed in flight that starts at a plain fix is judged like any other.
//!
//! # When two rules meet
//!
//! 1. Where a rule of an LOA and one of an SOP contradict ([`contradict`]), the
//!    LOA's judges alone, whether the plan meets it or not. The SOP's is listed
//!    under `set_aside`. An `allows` rule of an LOA sets aside every SOP rule
//!    with a route requirement at the same place.
//! 2. Any other two that contradict both give a finding marked `conflict`, and
//!    neither judges; but a `preferred` rule only conflicts with another one. The
//!    log names each such pair once, for a plan of [`Checker::check_all`];
//!    nothing of a route someone typed is logged.
//! 3. A `preferred` rule gives way to a `required` one that judges and that it
//!    contradicts, and is listed under `set_aside` too. One on the start or on the
//!    whole route only does when the same flight, filed as preferred, would break
//!    the required rule: not one that is only for the way the flight filed.
//!
//! Rules that don't contradict each judge for themselves.
//!
//! # The verdict
//!
//! Its level is that of the worst finding without a conflict. With none, the
//! route is Checked if at least one rule with `requires` judged it or one with
//! `allows` accepts it, and else could not be validated, with the reason. An
//! `expect` rule gives an Info finding, which never changes the level.
//!
//! No rule is about a VFR flight: its verdict is only [`VerdictLevel::Vfr`].
//!
//! A verdict of a broken rule has one route to offer, which was checked in the
//! same way and came out as Checked, or what the rule accepts when there is no
//! single one. The module `suggest` says how it is found.
//!
//! # The cruise altitude
//!
//! Beside the route, and with [`Checker::with_airports`] only, every IFR plan's cruise
//! altitude is judged, also when no rule is about its route:
//!
//! - by the rules with `cruise` that are for the flight. An altitude that one names is
//!   right, whatever the direction, and one it doesn't accept is wrong;
//! - else by the direction of flight ([`super::altitude`]), which `not_applied` lists
//!   as [`altitude::RULE`] when a rule with `cruise` judges in its place or may, or when
//!   the direction can't be told.
//!
//! A wrong altitude is a finding with the altitudes to file instead, and the verdict is
//! at most Invalid (or a Warning, for an `advised` rule). A right one is no finding, and
//! a route that could not be validated stays so. The route's own part of the verdict,
//! `checked`, `reason` and the route to offer, is the same with any altitude.
//!
//! A finding about the route marks the names it is about in the text as filed:
//! the first one, or, for a rule on the end or on the whole route, those that
//! are in the way of the closest expected one. One on the end never marks a
//! STAR's own fix.

use super::{
    aircraft::AircraftTypes,
    altitude::{self, Airports},
    conflict::{conflict, contradict, is_there, sets_aside},
    equipment::rnav,
    navdata::NavData,
    parse::{ParsedRoute, RouteName, own_fix, parse_route},
    procedures::Procedures,
    rules::{
        At, Condition, Cruise, DIRECT, DocumentKind, Effect, Engine, Expectation, Level, Name,
        Requirement, RouteRules, Rule, RuleFile, Status, is_direct,
    },
    suggest::Suggestion,
};
use crate::{
    config::ConfigIDS,
    ids::{AirportProcedure, SplitProcedure, arr_entry, ids_ident},
};
use itertools::Itertools;
use log::{error, warn};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    cmp::Reverse,
    collections::{BTreeSet, HashMap},
    fmt::Display,
    ops::Range,
    panic::{self, AssertUnwindSafe},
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
    /// How many rules the route was checked against: those with `requires` that
    /// judged it (one that is set aside or in a conflict doesn't), and those with
    /// `allows` that accept it.
    pub checked: usize,
    /// The worst first.
    pub findings: Vec<Finding>,
    pub set_aside: Vec<SetAside>,
    pub not_applied: Vec<NotApplied>,
    /// Why the route could not be validated, also when its altitude is wrong.
    pub reason: Option<String>,
    /// Where a rule is broken and none is in a conflict: the route to offer.
    pub suggestion: Option<Suggestion>,
    /// Or, without a single one, what the rule accepts: `20 SIDs fit`. For a SID,
    /// the transitions to choose from: `ROCKI7 with transition DVC or MTJ`.
    pub no_suggestion: Option<String>,
    /// [`Checker::version`].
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
    /// A VFR flight plan, which isn't checked.
    Vfr,
}

/// What one rule says about the plan.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Finding {
    pub level: VerdictLevel,
    /// The rule's own sentence.
    pub reason: String,
    /// The same in a few words.
    pub short: Option<String>,
    /// `CONNR# or BAYLR# first`, `At or below FL340`.
    pub expected: String,
    /// `ROCKI7 first`, `FL380`. None with [`VerdictLevel::Info`].
    pub filed: Option<String>,
    /// The places in [`Plan::route`] that the finding is about, in bytes.
    pub marks: Vec<Range<usize>>,
    /// The altitudes to file instead, in feet and in order. Only and always there when
    /// the finding is about the cruise altitude.
    pub instead_ft: Vec<u32>,
    /// The rule's id, or [`altitude::RULE`].
    pub rule: String,
    pub document: String,
    pub revision: Option<String>,
    pub section: Option<String>,
    pub page: Option<u32>,
    /// The rule contradicts another one that is for this flight, so it doesn't
    /// judge. The plan may meet it.
    pub conflict: bool,
}

/// A rule of an SOP that an LOA is above, or a preference that gives way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SetAside {
    pub rule: String,
    /// The rule that judges in its place.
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
    pub(super) procedures: Option<Procedures>,
    pub(super) navdata: Option<Arc<NavData>>,
    /// The cruise altitude is only checked with it.
    places: Option<Airports>,
    version: String,
    /// The airports of `ids.json` with corridors, gates and their flows.
    pub(super) airports: HashMap<String, SplitProcedure>,
    /// The rules never change in a checker, so the plan alone is the key.
    kept: Mutex<HashMap<Plan, Arc<Verdict>>>,
    evaluations: AtomicU64,
}

/// Whether something holds. The error says why that can't be told.
type Answer = Result<bool, String>;

/// A plan as the conditions look at it.
pub(super) struct Flight<'a> {
    pub plan: &'a Plan,
    pub departure: String,
    pub arrival: String,
    pub route: ParsedRoute,
    aircraft_type: String,
    engine: Result<Engine, String>,
    rnav: Answer,
    true_airspeed: Result<u32, String>,
    altitude_ft: Result<u32, String>,
}

/// A rule with a requirement that judges a flight.
pub(super) struct Judge<'a> {
    pub rule: &'a Rule,
    file: &'a RuleFile,
    pub requirement: &'a Requirement,
    pub is_met: bool,
}

impl Checker {
    /// Without `procedures` every level is the same, but no suggestion knows a
    /// revision.
    pub fn new(
        rules: RouteRules,
        aircraft: Option<AircraftTypes>,
        procedures: Option<Procedures>,
        ids: &ConfigIDS,
    ) -> Self {
        let airports = ids.0.iter().filter_map(|(icao, airport)| match airport {
            AirportProcedure::Split(procedure) => Some((icao.clone(), procedure.clone())),
            AirportProcedure::Combined(_) => None,
        });
        let version = match &procedures {
            Some(procedures) => short_hash(&[&rules.version, &procedures.text]),
            None => rules.version.clone(),
        };
        Self {
            rules,
            aircraft,
            procedures,
            navdata: None,
            places: None,
            version,
            airports: airports.collect(),
            kept: Mutex::default(),
            evaluations: AtomicU64::new(0),
        }
    }

    /// With the places of fixes, which a suggestion needs to choose a departure gate.
    /// Every level is the same without them.
    pub fn with_navdata(self, navdata: Option<Arc<NavData>>) -> Self {
        Self { navdata, ..self }
    }

    /// With the places of airports, for the check of the cruise altitude. There is none
    /// without them.
    pub fn with_airports(self, places: Option<Airports>) -> Self {
        let version = match &places {
            Some(places) => short_hash(&[&self.version, &places.text]),
            None => self.version.clone(),
        };
        Self {
            places,
            version,
            ..self
        }
    }

    pub fn rules(&self) -> &RouteRules {
        &self.rules
    }

    pub fn procedures(&self) -> Option<&Procedures> {
        self.procedures.as_ref()
    }

    /// Tells one state of the rules and procedures from another:
    /// [`RouteRules::version`] with the texts of `procedures.json` and `airports.json`
    /// hashed in.
    pub fn version(&self) -> &str {
        &self.version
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

    /// How many plans were evaluated so far. The routes tried for a suggestion
    /// don't count.
    pub fn evaluations(&self) -> u64 {
        self.evaluations.load(Ordering::Relaxed)
    }

    /// A check that panics is a fault of this module, not of the plan: that plan
    /// could not be validated, and the others are still checked.
    fn evaluate(&self, plan: &Plan, is_filed: bool) -> Verdict {
        self.evaluations.fetch_add(1, Ordering::Relaxed);
        // a check changes nothing outside its own verdict, which is lost here
        let verdict = panic::catch_unwind(AssertUnwindSafe(|| self.verdict(plan, is_filed)));
        verdict.unwrap_or_else(|_| {
            if is_filed {
                let (departure, arrival) = (&plan.departure, &plan.arrival);
                error!(
                    "The route check of a flight plan {departure:?} to {arrival:?} failed: {:?}",
                    plan.route
                );
            }
            Verdict {
                reason: Some("The check itself failed.".to_string()),
                ..self.no_verdict()
            }
        })
    }

    fn verdict(&self, plan: &Plan, log_conflicts: bool) -> Verdict {
        let flight = self.flight(plan);
        let (mut verdict, judges) = self.judge(&flight, log_conflicts);
        let is_broken = verdict.level < VerdictLevel::Info;
        if is_broken && !verdict.findings.iter().any(|finding| finding.conflict) {
            match self.suggest(&flight, &judges) {
                Ok(suggestion) => verdict.suggestion = Some(suggestion),
                Err(accepted) => verdict.no_suggestion = Some(accepted),
            }
        }
        self.judge_altitude(&flight, &mut verdict);
        verdict
    }

    /// Add what the cruise altitude's part of the verdict is to the route's.
    fn judge_altitude(&self, flight: &Flight, verdict: &mut Verdict) {
        let Some(places) = &self.places else {
            return;
        };
        // without the rules an altitude that a document gives would be a wrong one
        if self.rules.rules.is_empty() || !flight.is_ifr() {
            return;
        }
        let mut findings = Vec::new();
        let mut given: Vec<&Cruise> = Vec::new();
        // whether the direction of flight counts, or why not
        let mut by_direction = Ok(());
        for (rule, file, cruise) in self.cruise_rules() {
            let filed = match self.all_hold(&rule.applies, flight) {
                Ok(true) => flight.altitude_ft.clone(),
                Ok(false) => continue,
                Err(reason) => Err(reason),
            };
            match filed {
                Ok(filed) => {
                    if !cruise.accepts(filed) {
                        findings.push(Finding {
                            short: Some(format!(
                                "Wrong altitude for {} to {}",
                                flight.departure, flight.arrival
                            )),
                            filed: Some(altitude_text(filed)),
                            instead_ft: cruise.named_ft().to_vec(),
                            ..finding(rule, file, cruise_text(cruise))
                        });
                    }
                    let is_named = cruise.named_ft().contains(&filed);
                    if is_named || !cruise.accepts(filed) || matches!(cruise, Cruise::OneOfFt(_)) {
                        let section = rule.section.as_deref().unwrap_or_default();
                        by_direction =
                            Err(format!("{} {section} gives the altitude", file.document));
                    }
                    given.push(cruise);
                }
                Err(reason) => {
                    verdict.not_applied.push(NotApplied {
                        rule: rule.id.clone(),
                        reason: reason.clone(),
                    });
                    by_direction = by_direction.and(Err(reason));
                }
            }
        }

        let judged = by_direction.and_then(|()| {
            let filed = flight.altitude_ft.clone()?;
            let wrong = places.wrong_altitude(&flight.departure, &flight.arrival, filed)?;
            Ok(wrong.map(|wrong| (filed, wrong)))
        });
        match judged {
            Ok(None) => {}
            Ok(Some((filed, mut wrong))) => {
                wrong
                    .instead_ft
                    .retain(|feet| given.iter().all(|cruise| cruise.accepts(*feet)));
                findings.push(direction_finding(filed, wrong));
            }
            Err(reason) => verdict.not_applied.push(NotApplied {
                rule: altitude::RULE.to_string(),
                reason,
            }),
        }
        if let Some(worst) = findings.iter().map(|finding| finding.level).min() {
            verdict.level = verdict.level.min(worst);
        }
        verdict.findings.extend(findings);
        verdict.findings.sort_by_key(|finding| finding.level);
    }

    fn cruise_rules(&self) -> impl Iterator<Item = (&Rule, &RuleFile, &Cruise)> {
        let rules = self.rules.rules.iter();
        let confirmed = rules.filter(|rule| rule.status != Status::Draft);
        confirmed.filter_map(|rule| match &rule.effect {
            Effect::Cruise(cruise) => Some((rule, self.rules.file(&rule.file)?, cruise)),
            _ => None,
        })
    }

    /// Whether the check of the same plan with this route comes out as Checked,
    /// whatever its altitude.
    pub(super) fn is_checked(&self, plan: &Plan, route: String) -> bool {
        let plan = Plan {
            route,
            ..plan.clone()
        };
        let (verdict, _) = self.judge(&self.flight(&plan), false);
        verdict.level == VerdictLevel::Checked
    }

    /// That of a plan no rule judged yet.
    fn no_verdict(&self) -> Verdict {
        Verdict {
            level: VerdictLevel::CouldNotValidate,
            checked: 0,
            findings: Vec::new(),
            set_aside: Vec::new(),
            not_applied: Vec::new(),
            reason: None,
            suggestion: None,
            no_suggestion: None,
            rules_version: self.version.clone(),
        }
    }

    /// The route's verdict without a suggestion, and the rules that judge it.
    fn judge(&self, flight: &Flight, log_conflicts: bool) -> (Verdict, Vec<Judge<'_>>) {
        let mut verdict = self.no_verdict();
        let flight_rules = flight.plan.flight_rules.trim().to_uppercase();
        if ["VFR", "V"].contains(&flight_rules.as_str()) {
            verdict.level = VerdictLevel::Vfr;
            return (verdict, Vec::new());
        }
        let reason = if self.rules.rules.is_empty() {
            Some("No rules loaded.")
        } else if !flight.is_ifr() {
            Some("This is not an IFR flight plan.")
        } else if flight.plan.route.trim().is_empty() {
            Some("The filed route is empty.")
        } else if flight.route.names.is_empty() && !flight.route.is_direct() {
            Some("The filed route could not be read.")
        } else {
            None
        };
        if reason.is_some() {
            verdict.reason = reason.map(str::to_string);
            return (verdict, Vec::new());
        }

        // the rules that are for the flight
        let mut applied: Vec<(&Rule, &RuleFile)> = Vec::new();
        for rule in &self.rules.rules {
            // a cruise altitude is judged apart from the route
            if rule.status == Status::Draft || matches!(rule.effect, Effect::Cruise(_)) {
                continue;
            }
            match self.is_for(rule, flight) {
                Ok(true) => applied.extend(self.rules.file(&rule.file).map(|file| (rule, file))),
                Ok(false) => {}
                Err(reason) => verdict.not_applied.push(NotApplied {
                    rule: rule.id.clone(),
                    reason,
                }),
            }
        }

        // those that judge it, without the SOPs' that an LOA is above
        let mut judges: Vec<Judge> = Vec::new();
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
                None => judges.push(Judge {
                    rule,
                    file,
                    requirement,
                    is_met: false,
                }),
            }
        }
        // a preference never conflicts with a required rule, so those that give
        // way to one can go when the conflicts among the others are known
        let in_conflict = conflicts(&judges);
        let required: Vec<(&Rule, &Requirement)> = judges
            .iter()
            .filter(|judge| judge.rule.level == Level::Required)
            .filter(|judge| !in_conflict.contains(judge.rule.id.as_str()))
            .map(|judge| (judge.rule, judge.requirement))
            .collect();
        judges.retain(|judge| {
            let above = required.iter().find(|required| {
                judge.rule.level == Level::Preferred
                    && self.gives_way(flight, judge.requirement, required)
            });
            verdict.set_aside.extend(above.map(|(above, _)| SetAside {
                rule: judge.rule.id.clone(),
                by: above.id.clone(),
            }));
            above.is_none()
        });
        let in_conflict = conflicts(&judges);
        if log_conflicts {
            for (a, b) in judges.iter().tuple_combinations() {
                if conflict((a.rule, a.requirement), (b.rule, b.requirement)) {
                    log_conflict(a.rule, b.rule, flight);
                }
            }
        }

        for judge in &mut judges {
            let conflict = in_conflict.contains(judge.rule.id.as_str());
            if !conflict {
                verdict.checked += 1;
            }
            let (is_met, filed) = flight.meets(judge.requirement);
            judge.is_met = is_met;
            if conflict || !is_met {
                verdict.findings.push(Finding {
                    filed: Some(filed),
                    marks: flight.marks(judge.requirement),
                    conflict,
                    ..finding(
                        judge.rule,
                        judge.file,
                        expected(judge.requirement, &Name::to_string),
                    )
                });
            }
        }
        for (rule, file) in &applied {
            match &rule.effect {
                Effect::Expects(expectation) => {
                    let expected = expectation_text(expectation);
                    verdict.findings.push(finding(rule, file, expected));
                }
                Effect::AllowsRoute(_) => verdict.checked += 1,
                Effect::Requires(_) | Effect::Cruise(_) => {}
            }
        }
        verdict.findings.sort_by_key(|finding| finding.level);

        let worst = verdict
            .findings
            .iter()
            .filter(|finding| !finding.conflict && finding.level != VerdictLevel::Info)
            .map(|finding| finding.level)
            .min();
        (verdict.level, verdict.reason) = if let Some(level) = worst {
            (level, None)
        } else if !in_conflict.is_empty() {
            let reason = "Two rules disagree.".to_string();
            (VerdictLevel::CouldNotValidate, Some(reason))
        } else if verdict.checked > 0 {
            (VerdictLevel::Checked, None)
        } else {
            // a rule is only set aside by one that is counted or in a conflict
            let reason = verdict.not_applied_text().unwrap_or_else(|| {
                let (departure, arrival) = (&flight.departure, &flight.arrival);
                format!("No confirmed rule covers {departure} to {arrival}.")
            });
            (VerdictLevel::CouldNotValidate, Some(reason))
        };
        (verdict, judges)
    }

    /// Whether a preference leaves the flight no route that meets the required
    /// rule.
    fn gives_way(
        &self,
        flight: &Flight,
        preference: &Requirement,
        (rule, required): &(&Rule, &Requirement),
    ) -> bool {
        let (at, one_of) = match (preference, required) {
            (
                Requirement::Route {
                    at: at @ (At::Start | At::Whole),
                    one_of,
                },
                Requirement::Route { .. },
            ) => (at, one_of),
            _ => return contradict(preference, required),
        };
        (*at == At::Whole || contradict(preference, required))
            && one_of.iter().all(|route| {
                let names = route.iter().map(|name| filed_name(&name.to_string()));
                let plan = Plan {
                    route: { names }.join(" "),
                    ..flight.plan.clone()
                };
                let flight = self.flight(&plan);
                self.is_for(rule, &flight) == Ok(true) && !flight.meets(required).0
            })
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
    /// or for a part of the route that may have been flown, can't be told either.
    fn is_for(&self, rule: &Rule, flight: &Flight) -> Answer {
        if !self.all_hold(&rule.applies, flight)? {
            return Ok(false);
        }
        let is_flown = match &rule.effect {
            Effect::Requires(Requirement::Altitude { .. }) => {
                flight.altitude_ft.as_ref().map_err(String::clone)?;
                false
            }
            Effect::Requires(Requirement::Route {
                at: At::Anywhere,
                one_of,
            }) => flight.route.starts_at_radial_and_distance() && !flight.has(At::Anywhere, one_of),
            Effect::Requires(Requirement::Route { at, .. }) | Effect::AllowsRoute(at) => {
                flight.has_flown(*at)
            }
            Effect::Expects(_) | Effect::Cruise(_) => false,
        };
        if is_flown {
            Err(NO_START.to_string())
        } else {
            Ok(true)
        }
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
            Condition::FiledAtOrBelowFt(feet) => {
                flight.altitude_ft.clone().map(|filed| filed <= *feet)
            }
            Condition::Rnav(wanted) => flight.rnav.clone().map(|rnav| rnav == *wanted),
            // its SID may have been flown
            Condition::Sid(_) if flight.route.starts_at_radial_and_distance() => {
                Err(NO_START.to_string())
            }
            Condition::Sid(wanted) => Ok(flight.route.sid().is_some() == *wanted),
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
pub(super) const NO_START: &str =
    "the route starts at a radial and distance, as one changed in flight does";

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
    fn is_ifr(&self) -> bool {
        let rules = self.plan.flight_rules.trim();
        ["IFR", "I"]
            .iter()
            .any(|ifr| rules.eq_ignore_ascii_case(ifr))
    }

    /// Whether this place of the route is behind a flight whose route was changed
    /// in the air.
    fn has_flown(&self, at: At) -> bool {
        self.route.starts_at_radial_and_distance()
            && match at {
                At::Start | At::Whole => true,
                At::End => self.route.ahead().is_empty(),
                At::Anywhere => false,
            }
    }

    /// Whether one of the sequences is at this place; for a route changed in flight
    /// also whether the names ahead are (`end`), or begin with (`anywhere`), the
    /// last names of one.
    fn has(&self, at: At, one_of: &[Vec<Name>]) -> bool {
        if self.is_direct() && one_of.iter().any(|sequence| is_direct(sequence)) {
            return true;
        }
        let names: Vec<&RouteName> = self.route.names.iter().collect();
        let short = match at {
            At::End | At::Anywhere => without_own_fix(&self.route.names),
            At::Start | At::Whole => None,
        };
        let in_flight = self.route.starts_at_radial_and_distance();
        [Some(names), short].into_iter().flatten().any(|names| {
            let names: Vec<&Name> = names.iter().map(|name| &name.name).collect();
            one_of.iter().any(|sequence| {
                let is_there = is_there(&names, at, sequence);
                let sequence: Vec<&Name> = sequence.iter().collect();
                let is_rest_ahead = |flown| match at {
                    At::End => names[1..] == sequence[flown..],
                    At::Anywhere => names[1..].starts_with(&sequence[flown..]),
                    At::Start | At::Whole => false,
                };
                is_there || (in_flight && (0..sequence.len()).any(is_rest_ahead))
            })
        })
    }

    /// Whether the route has no name, or only the arrival's own.
    fn is_direct(&self) -> bool {
        let faa = self.arrival.strip_prefix('K').unwrap_or(&self.arrival);
        match &self.route.names[..] {
            [] => true,
            [name] => name.filed == faa,
            _ => false,
        }
    }

    /// Whether the plan meets the requirement, and what it has there.
    fn meets(&self, requirement: &Requirement) -> (bool, String) {
        match requirement {
            Requirement::Route { at, one_of } => {
                // as many names as the rule asks for; the STAR's own fix is one more
                let own = match at {
                    At::End => own_fix(self.route.names.iter().map(|name| &name.name)),
                    _ => None,
                };
                let is_more = |sequence: &[Name]| {
                    own.is_some_and(|index| !sequence.contains(&self.route.names[index].name))
                };
                let counts = one_of.iter().map(|s| s.len() + usize::from(is_more(s)));
                let count = counts.max().unwrap_or(1);
                let filed = |names: &[RouteName]| names.iter().map(|name| &name.filed).join(" ");
                let count = count.min(self.route.names.len());
                let filed = match at {
                    _ if self.route.names.is_empty() => DIRECT.to_string(),
                    At::Start => format!("{} first", filed(&self.route.names[..count])),
                    At::End => format!(
                        "{} last",
                        filed(&self.route.names[self.route.names.len() - count..])
                    ),
                    At::Anywhere | At::Whole => filed(&self.route.names),
                };
                (self.has(*at, one_of), filed)
            }
            Requirement::Altitude { min_ft, max_ft } => match self.altitude_ft {
                Ok(filed) => (
                    min_ft.is_none_or(|min| filed >= min) && max_ft.is_none_or(|max| filed <= max),
                    altitude_text(filed),
                ),
                // such a rule isn't applied
                Err(_) => (true, String::new()),
            },
        }
    }

    /// The part of the filed route that a finding on this requirement is about.
    pub(super) fn marks(&self, requirement: &Requirement) -> Vec<Range<usize>> {
        let names = &self.route.names;
        let marked: Vec<&RouteName> = match requirement {
            Requirement::Route { at, one_of } => match at {
                At::Start => names.first().into_iter().collect(),
                At::End => in_the_way(self.route.ahead(), one_of, true),
                At::Whole => in_the_way(names, one_of, false),
                At::Anywhere => Vec::new(),
            },
            Requirement::Altitude { .. } => Vec::new(),
        };
        marked.into_iter().map(|name| name.place.clone()).collect()
    }
}

/// The names without a STAR's own fix right before the STAR, if it is there.
fn without_own_fix(names: &[RouteName]) -> Option<Vec<&RouteName>> {
    let fix = own_fix(names.iter().map(|name| &name.name))?;
    Some(names[..fix].iter().chain(&names[fix + 1..]).collect())
}

/// The names that keep a route from being one of the sequences, or from ending
/// with one: those to take out. The sequence is the one that has most in common
/// with the route, and then the one with the fewest names to take out. If names
/// are only missing, it is the one before the first gap (the first name, if the
/// gap is before it).
///
/// At the end a sequence is looked for in as many last names as it has, and from
/// its own first name on, if that is there. A STAR's own fix is no name there,
/// unless the sequence has it.
fn in_the_way<'a>(
    names: &'a [RouteName],
    one_of: &[Vec<Name>],
    at_the_end: bool,
) -> Vec<&'a RouteName> {
    let all: Vec<&RouteName> = names.iter().collect();
    let fix = own_fix(names.iter().map(|name| &name.name)).map(|index| &names[index].name);
    let short = fix.zip(without_own_fix(names));
    let closest = one_of
        .iter()
        .map(|sequence| {
            if !at_the_end {
                return (&all[..], sequence, in_common(&all, sequence));
            }
            let names = match &short {
                // with nothing before the fix only the STAR can be marked
                Some((fix, short)) if short.len() == 1 || !sequence.contains(fix) => short,
                _ => &all,
            };
            let names = &names[names.len().saturating_sub(sequence.len())..];
            let mut common = in_common(names, sequence);
            let begins = |from: &usize| {
                Some(&names[*from].name) == sequence.first() && common[*from][0] == common[0][0]
            };
            let from = (0..names.len()).find(begins).unwrap_or(0);
            common.drain(..from);
            (&names[from..], sequence, common)
        })
        .min_by_key(|(names, _, common)| (Reverse(common[0][0]), names.len() - common[0][0]));
    let Some((names, sequence, common)) = closest else {
        return Vec::new();
    };
    let (mut extra, mut gap, mut next) = (Vec::new(), None, 0);
    for (index, name) in names.iter().copied().enumerate() {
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
        extra.extend(gap.and_then(|gap| names.get(gap.saturating_sub(1)).copied()));
    }
    extra
}

/// How many names two sequences have in common in the same order, from each name
/// of the one and of the other on.
fn in_common(names: &[&RouteName], sequence: &[Name]) -> Vec<Vec<usize>> {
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

/// The first 12 characters of the SHA-256 over the texts.
fn short_hash(texts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for text in texts {
        hash.update(text);
    }
    let hash = hash.finalize();
    hash[..6].iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `CONNR#` as someone would file it. The checker takes any number.
pub(super) fn filed_name(name: &str) -> String {
    name.replace('#', "1")
}

/// The rules that are in a conflict with another one, by id.
fn conflicts<'a>(judges: &[Judge<'a>]) -> BTreeSet<&'a str> {
    let pairs = judges.iter().tuple_combinations();
    let pairs = pairs.filter(|(a, b)| conflict((a.rule, a.requirement), (b.rule, b.requirement)));
    let rules = pairs.flat_map(|(a, b)| [a.rule, b.rule]);
    rules.map(|rule| rule.id.as_str()).collect()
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
        short: rule.short.clone(),
        expected,
        filed: None,
        marks: Vec::new(),
        instead_ft: Vec::new(),
        rule: rule.id.clone(),
        document: file.document.clone(),
        revision: file.revision.clone(),
        section: rule.section.clone(),
        page: rule.page,
        conflict: false,
    }
}

/// The finding on an altitude that is wrong for the direction of flight.
fn direction_finding(filed_ft: u32, wrong: altitude::WrongAltitude) -> Finding {
    let altitudes = altitude::Direction::of(wrong.course).altitudes_text();
    let instead: Vec<String> = wrong.instead_ft.iter().map(|f| altitude_text(*f)).collect();
    Finding {
        level: VerdictLevel::Invalid,
        reason: format!(
            "On a magnetic course of {:.0} degrees an IFR flight cruises at {altitudes}.",
            wrong.course
        ),
        short: Some("Wrong altitude for direction".to_string()),
        expected: either(&instead),
        filed: Some(altitude_text(filed_ft)),
        marks: Vec::new(),
        instead_ft: wrong.instead_ft,
        rule: altitude::RULE.to_string(),
        document: altitude::DOCUMENT.to_string(),
        revision: None,
        section: Some(altitude::SECTION.to_string()),
        page: None,
        conflict: false,
    }
}

/// `11,000 ft`, `At or above 15,000 ft`.
fn cruise_text(cruise: &Cruise) -> String {
    let named = cruise.named_ft().iter().map(|feet| altitude_text(*feet));
    let named = either(&named.collect::<Vec<_>>());
    match cruise {
        Cruise::OneOfFt(_) => named,
        Cruise::MinFt(_) => format!("At or above {named}"),
        Cruise::MaxFt(_) => format!("At or below {named}"),
    }
}

/// `CONNR# or BAYLR# first`, `At or below FL340`, with each name as the function
/// writes it.
pub(super) fn expected(requirement: &Requirement, write: &dyn Fn(&Name) -> String) -> String {
    match requirement {
        Requirement::Route { at, one_of } => {
            let sequences: Vec<String> = one_of
                .iter()
                .map(|names| names.iter().map(write).join(" "))
                .collect();
            let sequences = either(&sequences);
            match at {
                At::Start => format!("{sequences} first"),
                At::End => format!("{sequences} last"),
                At::Anywhere => format!("{sequences} in the route"),
                At::Whole => sequences,
            }
        }
        Requirement::Altitude { min_ft, max_ft } => match (min_ft, max_ft) {
            (Some(min), Some(max)) if min == max => format!("At {}", altitude_text(*min)),
            (Some(min), Some(max)) => {
                format!("{} to {}", altitude_text(*min), altitude_text(*max))
            }
            (Some(min), None) => format!("At or above {}", altitude_text(*min)),
            (None, Some(max)) => format!("At or below {}", altitude_text(*max)),
            (None, None) => String::new(),
        },
    }
}

/// `DBL, DVC or EKR`.
pub(super) fn either(names: &[impl Display]) -> String {
    match names {
        [others @ .., last] if !others.is_empty() => {
            format!("{} or {last}", others.iter().join(", "))
        }
        all => all.iter().join(""),
    }
}

/// `10,000 ft instead of climb via SID`, `direct CYS`, `DEN# departure`.
fn expectation_text(expectation: &Expectation) -> String {
    let parts = [
        expectation.altitude_ft.map(altitude_text),
        expectation.speed.clone(),
        expectation.place.clone(),
        expectation
            .direct
            .as_ref()
            .map(|name| format!("direct {name}")),
        expectation
            .sid
            .as_ref()
            .map(|name| format!("{name} departure")),
    ];
    let given = parts.into_iter().flatten().join(", ");
    match &expectation.instead_of {
        Some(usual) if given.is_empty() => format!("not {usual}"),
        Some(usual) => format!("{given} instead of {usual}"),
        None => given,
    }
}

/// `FL340`, and `12,000 ft` under 18,000.
pub fn altitude_text(feet: u32) -> String {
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
