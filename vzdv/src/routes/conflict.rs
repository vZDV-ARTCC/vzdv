//! When two rules ask for things that no flight plan can both do.
//!
//! Two route requirements for the same place contradict when no sequence of the
//! one begins with a sequence of the other (`end`: ends with it; `whole`: is it).
//! `BAYLR# or CYS first` and `BAYLR# first` don't contradict: BAYLR6 meets both.
//! Two altitude requirements contradict when their ranges don't overlap. Two
//! `anywhere` never do, and neither do requirements for different places.
//!
//! An LOA is above an SOP: where they contradict, the LOA's rule judges alone.
//! Any other two rules that contradict are a [`DisagreementKind::Conflict`],
//! which someone has to settle in the rules.

use super::rules::{
    At, Condition, DocumentKind, Effect, Engine, Name, Requirement, RouteRules, Rule, Status,
};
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
                At::End => a.ends_with(b) || b.ends_with(a),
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

/// Whether an LOA's rule sets an SOP's requirement aside, both being for the
/// flight: it contradicts it, or allows what is filed at the same place.
pub(super) fn sets_aside(loa: &Effect, sop: &Requirement) -> bool {
    match loa {
        Effect::Requires(requirement) => contradict(requirement, sop),
        Effect::AllowsRoute(allowed) => {
            matches!(sop, Requirement::Route { at, .. } if at == allowed)
        }
        Effect::Expects(_) => false,
    }
}

/// Every two confirmed rules that contradict and can be for the same flight, as
/// far as their airports, engines, RNAV, types and speeds tell. Two that only
/// differ in the names of the route or in the flow are listed.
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
            if !contradict(a_requires, b_requires) || !can_share_a_flight(a, b) {
                continue;
            }
            use DocumentKind::{Loa, Sop};
            let (kind, first, second) = if is_from(a, Loa) && is_from(b, Sop) {
                (DisagreementKind::LoaOverSop, a, b)
            } else if is_from(a, Sop) && is_from(b, Loa) {
                (DisagreementKind::LoaOverSop, b, a)
            } else {
                (DisagreementKind::Conflict, a, b)
            };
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
    let (mut rnav, mut not_rnav) = (false, false);
    let (mut tas_over, mut tas_max) = (0, u32::MAX);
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
            Condition::TasOver(knots) => tas_over = tas_over.max(*knots),
            Condition::TasMax(knots) => tas_max = tas_max.min(*knots),
            Condition::FirstNamesIn(_)
            | Condition::FirstFixesNotIn(_)
            | Condition::LastNamesIn(_)
            | Condition::FiledAtOrAboveFt(_)
            | Condition::DepRunway(_)
            | Condition::ArrRunway(_)
            | Condition::Group(_) => {}
        }
    }
    departures.is_open()
        && arrivals.is_open()
        && types.is_open()
        && engines.is_open()
        && !(rnav && not_rnav)
        && tas_over < tas_max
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
