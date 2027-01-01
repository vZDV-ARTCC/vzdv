//! When two rules ask for things that no flight plan can both do.
//!
//! Two route requirements for the same place contradict when no sequence of the
//! one begins with a sequence of the other (`end`: ends with it, a STAR's own fix
//! before the STAR left out of both; `whole`: is it).
//! `BAYLR# or CYS first` and `BAYLR# first` don't contradict: BAYLR6 meets both.
//! Two altitude requirements contradict when their ranges don't overlap. Two
//! `anywhere` never do, and neither do requirements for different places.
//!
//! An LOA is above an SOP: where they contradict, the LOA's rule judges alone.
//! A preference is a choice among the routes the other rules leave open: where a
//! `preferred` rule contradicts a `required` one, the required one judges alone
//! ([`super::check`]). Any other two rules that contradict are a
//! [`DisagreementKind::Conflict`], which someone has to settle in the rules,
//! unless exactly one of them is `preferred`.

use super::{
    parse::own_fix,
    rules::{
        At, Condition, DocumentKind, Effect, Engine, Level, Name, Requirement, RouteRules, Rule,
        Status,
    },
};
use itertools::Itertools;
use serde::Serialize;

/// Two rules that contradict, and can both be for the same flight.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Disagreement {
    pub kind: DisagreementKind,
    /// The rules' ids; for [`DisagreementKind::LoaOverSop`] the LOA's first.
    pub rules: [String; 2],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DisagreementKind {
    /// The LOA's rule judges alone.
    LoaOverSop,
    /// Neither judges.
    Conflict,
}

/// Whether no flight plan can meet both.
pub fn contradict(a: &Requirement, b: &Requirement) -> bool {
    use Requirement::{Altitude, Route};
    match (a, b) {
        (
            Route { at, one_of },
            Route {
                at: b_at,
                one_of: b_one_of,
            },
        ) if at == b_at => {
            let fit = |a: &[Name], b: &[Name]| match at {
                At::Start => a.starts_with(b) || b.starts_with(a),
                At::End => {
                    let (a, b) = (without_own_fix(a), without_own_fix(b));
                    a.ends_with(&b) || b.ends_with(&a)
                }
                At::Whole => a == b,
                At::Anywhere => true,
            };
            !one_of.iter().any(|a| b_one_of.iter().any(|b| fit(a, b)))
        }
        (
            Altitude { min_ft, max_ft },
            Altitude {
                min_ft: b_min,
                max_ft: b_max,
            },
        ) => {
            let highest_min = [*min_ft, *b_min].into_iter().flatten().max().unwrap_or(0);
            let lowest_max = [*max_ft, *b_max].into_iter().flatten().min();
            lowest_max.is_some_and(|max| highest_min > max)
        }
        _ => false,
    }
}

/// Whether the sequence is at this place of a route with these names.
pub(super) fn is_there(names: &[&Name], at: At, sequence: &[Name]) -> bool {
    let sequence: Vec<&Name> = sequence.iter().collect();
    match at {
        At::Start => names.starts_with(&sequence),
        At::End => names.ends_with(&sequence),
        At::Anywhere => names
            .windows(sequence.len().max(1))
            .any(|names| names == sequence),
        At::Whole => names == sequence,
    }
}

/// Whether a route of these names meets the requirement. None meets one on the
/// altitude.
pub(super) fn is_met_by(requirement: &Requirement, route: &[Name]) -> bool {
    let Requirement::Route { at, one_of } = requirement else {
        return false;
    };
    let mut readings = vec![route.iter().collect::<Vec<_>>()];
    if matches!(at, At::End | At::Anywhere) {
        readings.push(without_own_fix(route));
    }
    let mut meets = one_of.iter().cartesian_product(readings);
    meets.any(|(sequence, names)| is_there(&names, *at, sequence))
}

/// The sequence without a STAR's own fix right before the STAR: a route with the
/// fix can meet both `HANKI ENCEE ENCEE#` and `HANKI ENCEE#`.
fn without_own_fix(sequence: &[Name]) -> Vec<&Name> {
    let fix = own_fix(sequence.iter());
    let names = sequence.iter().enumerate();
    let names = names.filter(|(index, _)| Some(*index) != fix);
    names.map(|(_, name)| name).collect()
}

/// Whether an LOA's rule sets an SOP's requirement aside, both being for the
/// flight: it contradicts it, or allows what is filed at the same place.
pub(super) fn sets_aside(loa: &Effect, sop: &Requirement) -> bool {
    match loa {
        Effect::Requires(requirement) => contradict(requirement, sop),
        Effect::AllowsRoute(allowed) => {
            matches!(sop, Requirement::Route { at, .. } if at == allowed)
        }
        Effect::Expects(_) | Effect::Cruise(_) => false,
    }
}

/// Whether two rules, neither of them above the other, conflict: they contradict,
/// can be for the same flight, and both are preferences or neither is.
pub(super) fn conflict(a: (&Rule, &Requirement), b: (&Rule, &Requirement)) -> bool {
    let is_preference = |rule: &Rule| rule.level == Level::Preferred;
    contradict(a.1, b.1) && is_preference(a.0) == is_preference(b.0) && can_share_a_flight(a.0, b.0)
}

/// Every two confirmed rules that contradict and can be for the same flight, as
/// far as their airports, engines, RNAV, types, speeds, altitudes, and the route's
/// SID and first names tell. Two that only differ in its last names or in the flow
/// are listed.
pub fn disagreements(rules: &RouteRules) -> Vec<Disagreement> {
    let requirements: Vec<(&Rule, &Requirement)> = rules
        .rules
        .iter()
        .filter(|rule| rule.status != Status::Draft)
        .filter_map(|rule| match &rule.effect {
            Effect::Requires(requirement) => Some((rule, requirement)),
            _ => None,
        })
        .collect();
    let is_from = |rule: &Rule, kind| rules.file(&rule.file).is_some_and(|f| f.kind == kind);
    let mut found = Vec::new();
    for (index, (a, a_requires)) in requirements.iter().enumerate() {
        for (b, b_requires) in &requirements[index + 1..] {
            use DocumentKind::{Loa, Sop};
            let is_above = |loa: &Rule, sop: &Rule| is_from(loa, Loa) && is_from(sop, Sop);
            let (kind, first, second) = if is_above(a, b) {
                (DisagreementKind::LoaOverSop, a, b)
            } else if is_above(b, a) {
                (DisagreementKind::LoaOverSop, b, a)
            } else {
                (DisagreementKind::Conflict, a, b)
            };
            let disagree = match kind {
                DisagreementKind::LoaOverSop => {
                    contradict(a_requires, b_requires) && can_share_a_flight(a, b)
                }
                DisagreementKind::Conflict => conflict((a, a_requires), (b, b_requires)),
            };
            if !disagree {
                continue;
            }
            found.push(Disagreement {
                kind,
                rules: [first.id.clone(), second.id.clone()],
            });
        }
    }
    found
}

/// Whether the conditions of both can hold together.
fn can_share_a_flight(a: &Rule, b: &Rule) -> bool {
    let b_sets = condition_sets(b);
    condition_sets(a).iter().any(|a| {
        b_sets
            .iter()
            .any(|b| can_hold(&[a.as_slice(), b.as_slice()].concat()))
    })
}

/// The rule's conditions without groups: every way to take one set of each of
/// its groups.
fn condition_sets(rule: &Rule) -> Vec<Vec<&Condition>> {
    let mut sets: Vec<Vec<&Condition>> = vec![Vec::new()];
    for condition in &rule.applies {
        if let Condition::Group(group) = condition {
            sets = sets
                .iter()
                .flat_map(|set| {
                    let with = |more| set.iter().copied().chain(more).collect();
                    group.any.iter().map(with)
                })
                .collect();
        } else {
            sets.iter_mut().for_each(|set| set.push(condition));
        }
    }
    sets
}

/// Whether one flight can have all of these. Yes when that isn't sure.
fn can_hold(conditions: &[&Condition]) -> bool {
    let mut departures = Choice::default();
    let mut arrivals = Choice::default();
    let mut types = Choice::default();
    let mut engines: Choice<Engine> = Choice::default();
    let (mut first_names, mut not_first_fixes) = (Vec::new(), Vec::new());
    let (mut rnav, mut not_rnav) = (false, false);
    let (mut sid, mut no_sid) = (false, false);
    let (mut tas_over, mut tas_max) = (0, u32::MAX);
    let (mut lowest_ft, mut highest_ft) = (0, u32::MAX);
    for condition in conditions {
        match condition {
            Condition::Departure(list) => departures.within.push(list),
            Condition::DepartureNot(list) => departures.without.push(list),
            Condition::Arrival(list) => arrivals.within.push(list),
            Condition::ArrivalNot(list) => arrivals.without.push(list),
            Condition::Type(list) => types.within.push(list),
            Condition::TypeNot(list) => types.without.push(list),
            Condition::Engine(list) => engines.within.push(list),
            Condition::Rnav(true) => rnav = true,
            Condition::Rnav(false) => not_rnav = true,
            Condition::Sid(true) => sid = true,
            Condition::Sid(false) => no_sid = true,
            Condition::TasOver(knots) => tas_over = tas_over.max(*knots),
            Condition::TasMax(knots) => tas_max = tas_max.min(*knots),
            Condition::FiledAtOrAboveFt(feet) => lowest_ft = lowest_ft.max(*feet),
            Condition::FiledAtOrBelowFt(feet) => highest_ft = highest_ft.min(*feet),
            Condition::FirstNamesIn(list) => first_names.push(list),
            Condition::FirstFixesNotIn(list) => not_first_fixes.extend(list),
            Condition::LastNamesIn(_)
            | Condition::DepRunway(_)
            | Condition::ArrRunway(_)
            | Condition::Group(_) => {}
        }
    }
    // a route may have two first names, so each list only needs one of its own;
    // the SID of a corridor doesn't count here, though a route could file two
    let some_first_name =
        |list: &Vec<Name>| list.iter().any(|name| !not_first_fixes.contains(&name));
    departures.is_open()
        && arrivals.is_open()
        && types.is_open()
        && engines.is_open()
        && first_names.into_iter().all(some_first_name)
        && !(rnav && not_rnav)
        && !(sid && no_sid)
        && tas_over < tas_max
        && lowest_ft <= highest_ft
}

/// A value that must be in every list of the one kind and in none of the other.
struct Choice<'a, T> {
    within: Vec<&'a Vec<T>>,
    without: Vec<&'a Vec<T>>,
}

impl<T> Default for Choice<'_, T> {
    fn default() -> Self {
        Self {
            within: Vec::new(),
            without: Vec::new(),
        }
    }
}

impl<T: PartialEq> Choice<'_, T> {
    /// Whether any value is left.
    fn is_open(&self) -> bool {
        let Some(first) = self.within.first() else {
            return true;
        };
        first.iter().any(|value| {
            self.within.iter().all(|list| list.contains(value))
                && !self.without.iter().any(|list| list.contains(value))
        })
    }
}
