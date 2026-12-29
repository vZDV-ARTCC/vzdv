//! The route validation page, `/ids/routes`: every flight plan of the IDS lists
//! in one line, with what the rules in `ids_routes/` say about its route and what
//! to file instead, and a form that checks a route someone types.
//!
//! The verdicts are part of the IDS snapshot ([`check_plans`]): the page and its
//! refresh only show them. A typed route is checked when the page is asked for,
//! and is written nowhere: not to the database, the session or the log.

use super::{
    ids::{
        AirportPage, IdsSnapshot, access_denied, filter_presets, get_snapshot, resources,
        roster_access,
    },
    ids_traffic::{AirportMatcher, ListedPlan, cruise_altitude},
};
use crate::{
    flashed_messages,
    shared::{AppError, AppState, SESSION_USER_INFO_KEY, UserInfo},
};
use axum::{
    extract::{Query, State, rejection::QueryRejection},
    http::StatusCode,
    response::{Html, IntoResponse, Redirect, Response},
};
use chrono::{NaiveDate, Utc};
use itertools::Itertools;
use log::warn;
use minijinja::{Value, context};
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};
use tower_sessions::Session;
use vzdv::{
    ids::{FlowSide, ResolvedFlow, ids_ident},
    ids_documents::resources_titled,
    routes::{
        altitude,
        check::{Checker, Finding, Plan, Verdict, VerdictLevel},
        excerpt::{LEFT_OUT, excerpt},
        rules::{DocumentKind, RouteRules, RuleFile, Status},
        suggest::Suggestion,
    },
    sql::Resource,
};

/// The longest route the form takes, in characters.
const MAX_ROUTE_CHARS: usize = 1_000;
/// The longest text any other field of the form takes.
const MAX_FIELD_CHARS: usize = 40;

/// What the snapshot has for the page.
#[derive(Debug, Default)]
pub(super) struct RouteChecks {
    /// The flight plans of the IDS lists, the worst first, then by callsign.
    /// `None` while the feed can't be read.
    flights: Option<Vec<CheckedFlight>>,
    /// The same verdicts for the IDS lists and their card, by the plan's key.
    plan_checks: BTreeMap<String, PlanCheck>,
    /// The rules' documents, by the title the rules files give them.
    documents: HashMap<String, Document>,
}

/// A flight plan, or a typed route, with its verdict as the page shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
struct CheckedFlight {
    /// Typed into the form: no flight.
    typed: bool,
    key: String,
    callsign: String,
    /// As filed, empty where there is none: "B738" and "L".
    aircraft_type: String,
    equipment_suffix: String,
    departure: String,
    arrival: String,
    /// The IDS identifiers of its ends, `None` where that isn't an IDS airport.
    dep_airport: Option<String>,
    arr_airport: Option<String>,
    /// In hundreds of feet, as the IDS lists write it.
    altitude: String,
    route: Vec<RoutePart>,
    /// What the page shows of it: of a long route the marks and the names around them.
    shown_route: Vec<RoutePart>,
    level: VerdictLevel,
    /// How many rules judged it.
    checked: usize,
    /// What each broken rule wants, in a few words.
    wants: String,
    /// Where a rule is broken: the route to file, or else what fits.
    suggestion: Option<Suggestion>,
    no_suggestion: Option<String>,
    wrong_altitude: Option<WrongAltitude>,
    /// Without any of them: why it could not be validated, and what the flight will get.
    note: String,
    /// With a wrong altitude: why the route could not be validated.
    route_reason: Option<String>,
    /// Where the broken rules are, or those the note is from.
    sources: Vec<Source>,
}

/// What the IDS lists and their card show of a verdict (vzdv-work#100). A list
/// marks a route that is Invalid or not the preferred one, and the names that is
/// about; the card has the rest. What is empty is left out, so that a flight
/// without a finding costs the lists' refresh little.
#[derive(Debug, PartialEq, Serialize)]
pub(super) struct PlanCheck {
    level: VerdictLevel,
    /// How many rules judged it.
    #[serde(skip_serializing_if = "is_zero")]
    checked: usize,
    /// The route in pieces, if a finding is about one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    route: Vec<RoutePart>,
    /// What each broken rule wants, the worst first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    findings: Vec<Broken>,
    #[serde(skip_serializing_if = "Option::is_none")]
    suggestion: Option<Suggestion>,
    #[serde(skip_serializing_if = "Option::is_none")]
    no_suggestion: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wrong_altitude: Option<WrongAltitude>,
    /// Why it could not be validated, or that two rules disagree.
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    /// Where the broken rules are, or those that disagree.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    sources: Vec<Source>,
    /// With a suggestion: the last day of the navigation data, once it is over.
    #[serde(skip_serializing_if = "Option::is_none")]
    ended_cycle: Option<String>,
}

/// A broken rule.
#[derive(Debug, PartialEq, Serialize)]
struct Broken {
    level: VerdictLevel,
    /// What it wants, in the few words the page has too.
    wants: String,
}

/// A filed cruise altitude that a finding is about (vzdv-work#119).
#[derive(Debug, Clone, PartialEq, Serialize)]
struct WrongAltitude {
    level: VerdictLevel,
    /// Those to file instead, the lower one first, as a pilot files them: `FL340`, `13000`.
    instead: Vec<String>,
}

impl WrongAltitude {
    /// By the worst finding about it.
    fn of(verdict: &Verdict) -> Option<Self> {
        let mut findings = verdict.findings.iter();
        let finding = findings.find(|finding| !finding.instead_ft.is_empty())?;
        let to_file = |feet: &u32| match feet {
            18_000.. => format!("FL{}", feet / 100),
            _ => feet.to_string(),
        };
        Some(Self {
            level: finding.level,
            instead: finding.instead_ft.iter().map(to_file).collect(),
        })
    }
}

/// A piece of a filed route. All of them, in order, are the whole route.
#[derive(Debug, Clone, PartialEq, Serialize)]
struct RoutePart {
    text: String,
    /// The level of the finding it is about.
    #[serde(skip_serializing_if = "Option::is_none")]
    mark: Option<VerdictLevel>,
    /// The finding is one of two rules that disagree.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    conflict: bool,
}

/// Where a rule is.
#[derive(Debug, Clone, PartialEq, Serialize)]
struct Source {
    /// In short: `DEN ATCT 2-1-2.a.(1)`.
    cite: String,
    page: Option<u32>,
    /// The document's name on the resources page, the whole section and the page.
    name: String,
    /// The document, at that page.
    link: Option<String>,
}

/// A document the rules are from.
#[derive(Debug, Clone, PartialEq)]
struct Document {
    /// The resource's name; without a resource, its title and revision.
    name: String,
    is_loa: bool,
    target: Option<Target>,
}

#[derive(Debug, Clone, PartialEq)]
enum Target {
    /// A file of the resources page, which opens at a page.
    File(String),
    Link(String),
}

/// How many flights have each level, for the page before its script counts what
/// the chosen airports have.
#[derive(Debug, Default, PartialEq, Serialize)]
struct Counts {
    all: usize,
    /// Invalid, Warning and Preferred route.
    findings: usize,
    invalid: usize,
    warning: usize,
    preferred_route: usize,
    checked: usize,
    could_not_validate: usize,
    vfr: usize,
}

/// What the page says about the rules.
#[derive(Debug, PartialEq, Serialize)]
struct RulesLoaded {
    any: bool,
    confirmed: usize,
    /// How many documents the confirmed rules are from.
    documents: usize,
    /// How many files could not be loaded.
    failed: usize,
}

/// What was typed into the form, as typed.
#[derive(Default, Serialize)]
struct Form {
    departure: String,
    arrival: String,
    #[serde(rename = "type")]
    aircraft_type: String,
    equipment: String,
    altitude: String,
    route: String,
}

/// Check every flight plan of a new snapshot. A plan that didn't change since
/// the last one isn't evaluated again.
pub(super) async fn check_plans(state: &AppState, snapshot: &IdsSnapshot) -> RouteChecks {
    let resources = resources(state).await.unwrap_or_else(|e| {
        warn!("Could not read the resources, so route findings link to no document: {e}");
        Vec::new()
    });
    let rules = state.route_checker.rules();
    let documents = documents(rules, &resources);
    let ended_cycle = ended_cycle(&state.route_checker, Utc::now().date_naive());
    let mut plan_checks = BTreeMap::new();
    let flights = snapshot.plans.as_ref().map(|listed| {
        let plans: Vec<Plan> = listed
            .iter()
            .map(|listed| filed_plan(listed, &snapshot.flows))
            .collect();
        let verdicts = state.route_checker.check_all(&plans);
        let mut flights: Vec<CheckedFlight> = listed
            .iter()
            .zip(&verdicts)
            .map(|(listed, verdict)| {
                let flight = checked(verdict, &listed.route, &documents);
                let check = PlanCheck::of(verdict, &flight, ended_cycle);
                plan_checks.insert(listed.key.clone(), check);
                CheckedFlight {
                    typed: false,
                    key: listed.key.clone(),
                    callsign: listed.callsign.clone(),
                    aircraft_type: listed.details.aircraft_type.clone(),
                    equipment_suffix: listed.details.equipment_suffix.clone(),
                    departure: listed.departure.clone(),
                    arrival: listed.arrival.clone(),
                    dep_airport: listed.dep_airport.clone(),
                    arr_airport: listed.arr_airport.clone(),
                    altitude: listed.altitude.clone(),
                    ..flight
                }
            })
            .collect();
        flights.sort_by(|a, b| (a.level, &a.callsign, &a.key).cmp(&(b.level, &b.callsign, &b.key)));
        flights
    });
    RouteChecks {
        flights,
        plan_checks,
        documents,
    }
}

impl RouteChecks {
    /// What the checks say about the plans of a list, by key.
    pub(super) fn of<'a>(
        &'a self,
        keys: impl IntoIterator<Item = &'a String>,
    ) -> BTreeMap<&'a str, &'a PlanCheck> {
        keys.into_iter()
            .filter_map(|key| self.plan_checks.get_key_value(key))
            .map(|(key, check)| (key.as_str(), check))
            .collect()
    }
}

/// What the check looks at in a flight plan of the lists.
fn filed_plan(listed: &ListedPlan, flows: &HashMap<String, ResolvedFlow>) -> Plan {
    let (departure_flow, arrival_flow) = active_flows(
        listed.dep_airport.as_deref(),
        listed.arr_airport.as_deref(),
        flows,
    );
    Plan {
        departure: listed.departure.clone(),
        arrival: listed.arrival.clone(),
        route: listed.route.clone(),
        altitude: listed.altitude.clone(),
        flight_rules: listed.details.flight_rules.clone(),
        aircraft_type: listed.details.aircraft_type.clone(),
        equipment_suffix: listed.details.equipment_suffix.clone(),
        equipment_codes: listed.details.equipment_codes.clone(),
        true_airspeed: listed.details.cruise_tas.clone(),
        departure_flow,
        arrival_flow,
    }
}

/// The departure airport's departure flow and the arrival airport's arrival
/// flow, as `ids.json` names the ones whose runways are in use. Empty where the
/// IDS knows none.
fn active_flows(
    departure: Option<&str>,
    arrival: Option<&str>,
    flows: &HashMap<String, ResolvedFlow>,
) -> (String, String) {
    let shown = |side: Option<&FlowSide>| side.map_or("", FlowSide::shown_flow).to_string();
    let flow = |airport: Option<&str>| airport.and_then(|icao| flows.get(icao));
    (
        shown(flow(departure).and_then(|flow| flow.dep.as_ref())),
        shown(flow(arrival).and_then(|flow| flow.arr.as_ref())),
    )
}

/// Each rules file's document as the resources page has it, and the FAA's order on the
/// cruise altitude.
fn documents(rules: &RouteRules, resources: &[Resource]) -> HashMap<String, Document> {
    let order = Document {
        name: altitude::DOCUMENT.to_string(),
        is_loa: false,
        target: Some(Target::Link(altitude::URL.to_string())),
    };
    let files = rules.files.iter();
    files
        .map(|file| (file.document.clone(), Document::of(file, resources)))
        .chain([(altitude::DOCUMENT.to_string(), order)])
        .collect()
}

impl Document {
    fn of(file: &RuleFile, resources: &[Resource]) -> Self {
        let titled = resources_titled(&file.document, resources);
        let is_loa = file.kind == DocumentKind::Loa;
        let Some(resource) = titled.first() else {
            let name = [Some(&file.document), file.revision.as_ref()];
            return Self {
                name: name.into_iter().flatten().join(" - "),
                is_loa,
                target: None,
            };
        };
        let file = resource.file_name.as_ref();
        let link = resource.link.clone().map(Target::Link);
        Self {
            name: resource.name.clone(),
            is_loa,
            target: file
                .map(|file| Target::File(format!("/assets/{file}")))
                .or(link),
        }
    }
}

impl Source {
    fn of(finding: &Finding, documents: &HashMap<String, Document>) -> Self {
        let document = documents.get(&finding.document);
        let link = document.and_then(|document| match document.target.as_ref()? {
            Target::File(path) => Some(match finding.page {
                Some(page) => format!("{path}#page={page}"),
                None => path.clone(),
            }),
            Target::Link(link) => Some(link.clone()),
        });
        let section = finding.section.as_deref();
        let page = finding.page.map(|page| format!("page {page}"));
        let name = document.map_or(&finding.document, |document| &document.name);
        let name = [Some(name.as_str()), section, page.as_deref()];
        Self {
            cite: match section {
                Some(section) => format!("{} {}", finding.document, in_short(section)),
                None => finding.document.clone(),
            },
            page: finding.page,
            name: name.into_iter().flatten().join(", "),
            link,
        }
    }
}

/// The place a section starts with, without what a rules file says after it: `6.c.(1)` of `6.c.(1), with (b) to (d)`.
/// A table's number is part of the place: `Attachment 1, Table 2`.
fn in_short(section: &str) -> String {
    let mut parts = section.split(';').next().unwrap_or_default().split(", ");
    let place = parts.next();
    let tables = parts.take_while(|part| part.starts_with("Table"));
    place.into_iter().chain(tables).join(", ")
}

/// The findings of the rules it breaks, the worst first.
fn broken(verdict: &Verdict) -> Vec<&Finding> {
    let is_broken = |finding: &&Finding| !finding.conflict && finding.level < VerdictLevel::Info;
    verdict.findings.iter().filter(is_broken).collect()
}

/// What a broken rule wants, in a few words.
fn wants(finding: &Finding) -> &String {
    finding.short.as_ref().unwrap_or(&finding.reason)
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

impl PlanCheck {
    /// Of a verdict, with what the page made of it.
    fn of(verdict: &Verdict, flight: &CheckedFlight, ended_cycle: Option<NaiveDate>) -> Self {
        let in_conflict = verdict.findings.iter().any(|finding| finding.conflict);
        let broken = broken(verdict);
        // what the flight will get is for the page: the card says what is wrong
        let has_sources = in_conflict || !broken.is_empty();
        let findings = broken.into_iter().unique_by(|finding| wants(finding));
        let findings = findings.map(|finding| Broken {
            level: finding.level,
            wants: wants(finding).clone(),
        });
        let is_marked = flight.route.iter().any(|part| part.mark.is_some());
        Self {
            level: verdict.level,
            checked: verdict.checked,
            route: if is_marked {
                flight.route.clone()
            } else {
                Vec::new()
            },
            findings: findings.collect(),
            suggestion: verdict.suggestion.clone(),
            no_suggestion: verdict.no_suggestion.clone(),
            wrong_altitude: flight.wrong_altitude.clone(),
            reason: if in_conflict {
                Some(flight.note.clone())
            } else {
                verdict.reason.clone()
            },
            sources: if has_sources {
                flight.sources.clone()
            } else {
                Vec::new()
            },
            ended_cycle: verdict
                .suggestion
                .as_ref()
                .and(ended_cycle)
                .map(|day| day.to_string()),
        }
    }
}

/// A verdict as the page shows it; the caller fills in the flight.
fn checked(verdict: &Verdict, route: &str, documents: &HashMap<String, Document>) -> CheckedFlight {
    let broken = broken(verdict);
    let in_conflict = verdict.findings.iter().any(|finding| finding.conflict);
    // what the flight will get has no room in the line of one that breaks a rule
    let expected = || {
        let info = |finding: &&Finding| finding.level == VerdictLevel::Info;
        verdict.findings.iter().filter(info)
    };
    let (note, named) = if in_conflict {
        let conflicts = verdict.findings.iter().filter(|finding| finding.conflict);
        let named = broken.iter().copied().chain(conflicts).collect();
        ("Two rules disagree.".to_string(), named)
    } else if verdict.level == VerdictLevel::Vfr {
        ("Not checked.".to_string(), Vec::new())
    } else if broken.is_empty() {
        let sentences = expected().map(|finding| &finding.reason);
        let sentences = verdict.reason.iter().chain(sentences);
        (sentences.unique().join(" "), expected().collect())
    } else {
        (String::new(), broken.clone())
    };
    // an LOA is above an SOP, so where both want the same the LOA is the source
    let is_of_loa = |finding: &Finding| {
        let document = documents.get(&finding.document);
        document.is_some_and(|document| document.is_loa)
    };
    let of_loas = named.iter().filter(|finding| is_of_loa(finding));
    let of_loas: Vec<_> = of_loas.map(|finding| wants(finding)).collect();
    let cited =
        { named.iter() }.filter(|finding| is_of_loa(finding) || !of_loas.contains(&wants(finding)));
    let sources = cited.map(|finding| Source::of(finding, documents));
    let wants = broken.iter().map(|finding| wants(finding));
    let whole_route = route_parts(route, &verdict.findings);
    CheckedFlight {
        typed: false,
        key: String::new(),
        callsign: String::new(),
        aircraft_type: String::new(),
        equipment_suffix: String::new(),
        departure: String::new(),
        arrival: String::new(),
        dep_airport: None,
        arr_airport: None,
        altitude: String::new(),
        shown_route: shown_parts(&whole_route),
        route: whole_route,
        level: verdict.level,
        checked: verdict.checked,
        wants: wants.unique().join("; "),
        suggestion: verdict.suggestion.clone(),
        no_suggestion: verdict.no_suggestion.clone(),
        wrong_altitude: WrongAltitude::of(verdict),
        route_reason: if note.is_empty() {
            verdict.reason.clone()
        } else {
            None
        },
        note,
        sources: { sources }
            .unique_by(|source| source.name.clone())
            .collect(),
    }
}

/// The last day of the navigation data, once it is over.
fn ended_cycle(checker: &Checker, today: NaiveDate) -> Option<NaiveDate> {
    let cycle = checker.procedures()?.cycle;
    cycle.has_ended(today).then_some(cycle.to)
}

/// The route in pieces, those that a finding is about marked. A name that two
/// findings are about has the mark of the worse one.
fn route_parts(route: &str, findings: &[Finding]) -> Vec<RoutePart> {
    let marks = findings
        .iter()
        .flat_map(|finding| finding.marks.iter().map(move |place| (place, finding)))
        .sorted_by_key(|(place, finding)| (place.start, finding.conflict, finding.level));
    let mut parts = Vec::new();
    let mut add = |text: &str, finding: Option<&Finding>| {
        if !text.is_empty() {
            parts.push(RoutePart {
                text: text.to_string(),
                mark: finding.map(|finding| finding.level),
                conflict: finding.is_some_and(|finding| finding.conflict),
            });
        }
    };
    let mut at = 0;
    for (place, finding) in marks {
        if let (Some(before), Some(name)) = (route.get(at..place.start), route.get(place.clone())) {
            add(before, None);
            add(name, Some(finding));
            at = place.end;
        }
    }
    add(route.get(at..).unwrap_or_default(), None);
    parts
}

/// The pieces of a route to show: all of a short one or of one without a mark,
/// else the marks and the names around them, with [`LEFT_OUT`] for the rest.
fn shown_parts(parts: &[RoutePart]) -> Vec<RoutePart> {
    // a dot too is between two names: `BAYLR6.TEHRU`
    let is_between = |c: char| c.is_whitespace() || c == '.';
    // the words, each with what follows it
    let words: Vec<RoutePart> = { parts.iter() }
        .flat_map(|part| {
            let words = part.text.split_inclusive(is_between);
            words.map(|word| RoutePart {
                text: word.to_string(),
                ..*part
            })
        })
        .collect();
    // the group after a marked name, `/N0450F350`, is a word of its own here, and no name
    let is_name = |word: &RoutePart| {
        let text = word.text.trim_end_matches(is_between);
        text.contains(char::is_alphanumeric)
            && !text.starts_with('/')
            && !text.eq_ignore_ascii_case("DCT")
    };
    let is_name: Vec<bool> = words.iter().map(is_name).collect();
    let marked = words.iter().positions(|word| word.mark.is_some());
    let shown = excerpt(&is_name, marked.map(|word| word..word + 1));
    if shown.iter().map(ExactSizeIterator::len).sum::<usize>() == words.len() {
        return parts.to_vec();
    }
    let left_out = || RoutePart {
        text: format!("{LEFT_OUT} "),
        mark: None,
        conflict: false,
    };
    let mut pieces = Vec::new();
    let mut at = 0;
    for range in shown {
        pieces.extend((range.start > at).then(left_out));
        pieces.extend_from_slice(&words[range.clone()]);
        at = range.end;
    }
    pieces.extend((at < words.len()).then(left_out));
    pieces
}

impl Counts {
    fn of(flights: &[CheckedFlight]) -> Self {
        let count = |level| {
            flights
                .iter()
                .filter(|flight| flight.level == level)
                .count()
        };
        let invalid = count(VerdictLevel::Invalid);
        let warning = count(VerdictLevel::Warning);
        let preferred_route = count(VerdictLevel::PreferredRoute);
        Self {
            all: flights.len(),
            findings: invalid + warning + preferred_route,
            invalid,
            warning,
            preferred_route,
            checked: count(VerdictLevel::Checked),
            could_not_validate: count(VerdictLevel::CouldNotValidate),
            vfr: count(VerdictLevel::Vfr),
        }
    }
}

impl RulesLoaded {
    fn of(rules: &RouteRules) -> Self {
        let confirmed = || rules.rules.iter().filter(|r| r.status != Status::Draft);
        let problems = rules.problems.iter().map(|problem| problem.file.as_str());
        Self {
            any: !rules.rules.is_empty(),
            confirmed: confirmed().count(),
            documents: confirmed().map(|rule| &rule.file).unique().count(),
            failed: problems
                .unique()
                .filter(|file| rules.file(file).is_none())
                .count(),
        }
    }
}

impl Form {
    /// What the address has of the form; `None` if it has none of its fields.
    /// Of a field that is there twice, the last one counts.
    fn of(fields: &[(String, String)]) -> Option<Self> {
        let mut form = Self::default();
        let mut any = false;
        for (name, value) in fields {
            let field = match name.as_str() {
                "departure" => &mut form.departure,
                "arrival" => &mut form.arrival,
                "type" => &mut form.aircraft_type,
                "equipment" => &mut form.equipment,
                "altitude" => &mut form.altitude,
                "route" => &mut form.route,
                _ => continue,
            };
            any = true;
            *field = value.trim().to_string();
        }
        any.then_some(form)
    }

    /// What is wrong with it, by field.
    fn problems(&self) -> BTreeMap<&'static str, &'static str> {
        let mut problems = BTreeMap::new();
        for (name, value) in [
            ("departure", &self.departure),
            ("arrival", &self.arrival),
            ("type", &self.aircraft_type),
            ("equipment", &self.equipment),
            ("altitude", &self.altitude),
        ] {
            if value.chars().count() > MAX_FIELD_CHARS {
                problems.insert(name, "At most 40 characters.");
            }
        }
        if self.departure.is_empty() {
            problems.insert("departure", "Type a departure airport.");
        }
        if self.arrival.is_empty() {
            problems.insert("arrival", "Type an arrival airport.");
        }
        if self.route.is_empty() {
            let problem =
                "Type a route to check: fixes, airways and procedures, separated by spaces.";
            problems.insert("route", problem);
        } else if self.route.chars().count() > MAX_ROUTE_CHARS {
            problems.insert(
                "route",
                "A route of more than 1,000 characters can't be checked.",
            );
        }
        problems
    }

    /// Check it, its values read as the feed's are: an IFR plan, with the flows
    /// of the snapshot.
    fn check(&self, state: &AppState, snapshot: &IdsSnapshot) -> CheckedFlight {
        let matcher = AirportMatcher::new(&state.config.airports.all, &state.runways);
        let airport = |typed: &str| {
            let ident = matcher.find(typed).map(ids_ident);
            (ident.clone().unwrap_or_else(|| typed.to_uppercase()), ident)
        };
        let (departure, dep_airport) = airport(&self.departure);
        let (arrival, arr_airport) = airport(&self.arrival);
        let (departure_flow, arrival_flow) = active_flows(
            dep_airport.as_deref(),
            arr_airport.as_deref(),
            &snapshot.flows,
        );
        // one letter is an FAA suffix, more is item 10a of the ICAO form, which
        // the feed has after the wake category and a hyphen
        let equipment = self.equipment.to_uppercase();
        let (equipment_suffix, equipment_codes) = match equipment.chars().count() {
            0 | 1 => (equipment, String::new()),
            _ if equipment.contains('-') => (String::new(), equipment),
            _ => (String::new(), format!("-{equipment}")),
        };
        let plan = Plan {
            departure,
            arrival,
            route: self.route.to_uppercase().split_whitespace().join(" "),
            altitude: cruise_altitude(&self.altitude),
            flight_rules: "IFR".to_string(),
            aircraft_type: self.aircraft_type.to_uppercase(),
            equipment_suffix,
            equipment_codes,
            true_airspeed: String::new(),
            departure_flow,
            arrival_flow,
        };
        let checker = &state.route_checker;
        let verdict = checker.check_once(&plan);
        let documents = &snapshot.routes.documents;
        CheckedFlight {
            typed: true,
            aircraft_type: plan.aircraft_type,
            equipment_suffix: plan.equipment_suffix,
            departure: plan.departure,
            arrival: plan.arrival,
            dep_airport,
            arr_airport,
            altitude: plan.altitude,
            ..checked(&verdict, &plan.route, documents)
        }
    }
}

/// What the page's list shows, for the page and its refresh.
fn list(snapshot: &IdsSnapshot, checker: &Checker) -> Value {
    let flights = &snapshot.routes.flights;
    let ended_cycle = ended_cycle(checker, Utc::now().date_naive());
    context! {
        flights,
        counts => flights.as_deref().map(Counts::of),
        ended_cycle => ended_cycle.map(|day| day.to_string()),
        updated_at => snapshot.updated_at.to_rfc3339(),
        updated_z => snapshot.updated_at.format("%H:%M:%SZ").to_string(),
        warning => snapshot.warning,
    }
}

/// Show the page, with the check of a typed route if the address has one.
pub(super) async fn page_routes(
    State(state): State<Arc<AppState>>,
    session: Session,
    query: Result<Query<Vec<(String, String)>>, QueryRejection>,
) -> Result<Response, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if roster_access(&user_info).is_err() {
        return Ok(Redirect::to("/").into_response());
    }
    let fields = query.map(|Query(fields)| fields).unwrap_or_default();
    // the airport whose list the page was opened from; one the IDS doesn't have is ignored
    let airport = fields
        .iter()
        .find(|(name, _)| name == "airport")
        .map(|(_, icao)| ids_ident(&icao.trim().to_uppercase()))
        .filter(|icao| AirportPage::of(&state, icao).is_some());
    // the flight whose card the page was opened from
    let flight = fields.iter().find(|(name, _)| name == "flight");
    let flight = flight.map(|(_, key)| key.trim());
    let snapshot = get_snapshot(&state).await?;
    let form = Form::of(&fields);
    let problems = form.as_ref().map(Form::problems).unwrap_or_default();
    let typed = form
        .as_ref()
        .filter(|_| problems.is_empty())
        .map(|form| form.check(&state, &snapshot));
    let status = if problems.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    let (presets, presets_json) = filter_presets();
    let airports = state.config.airports.all.iter();
    let towered: Vec<String> = airports
        .filter(|airport| airport.towered)
        .map(|airport| ids_ident(&airport.code))
        .collect();
    let template = state.templates.get_template("ids/routes.jinja")?;
    let flashed_messages = flashed_messages::drain_flashed_messages(session).await?;
    let rendered = template.render(context! {
        user_info, flashed_messages, airport, flight, form, problems, typed, presets, presets_json,
        towered_json => serde_json::to_string(&towered).unwrap_or_default(),
        rules => RulesLoaded::of(state.route_checker.rules()),
        list => list(&snapshot, &state.route_checker),
    })?;
    Ok((status, Html(rendered)).into_response())
}

/// What the page asks for every minute: its counts and its table, and when the
/// snapshot was made.
pub(super) async fn page_routes_flights(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Response, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Err(status) = roster_access(&user_info) {
        return Ok(access_denied(status));
    }
    let snapshot = get_snapshot(&state).await?;
    let template = state.templates.get_template("ids/_routes.jinja")?;
    let rendered = template
        .eval_to_state(context! {})?
        .call_macro("refresh", &[list(&snapshot, &state.route_checker)])?;
    Ok(Html(rendered).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        endpoints::ids::{
            FEED_CACHE_KEY,
            tests::{
                body_text, expire, feed_read, insert_facility_documents, register_user, request,
                response_json, roster_session, session, set_feed, squeezed, state, state_where,
                user,
            },
        },
        shared::CacheEntry,
    };
    use serde_json::json;
    use vzdv::routes::{
        aircraft::AircraftTypes,
        rules::{At, Condition, Effect, Level, Requirement, Rule},
        suggest::SuggestedPart,
    };

    /// `(callsign, from, to, route, altitude, rules, type and suffix)`
    type Filed = [&'static str; 7];

    const BREAKS_A_RULE: Filed = [
        "TST101",
        "KDEN",
        "KLAS",
        "DVC J60 HEC",
        "34000",
        "I",
        "B738/L",
    ];
    const MEETS_ITS_RULES: Filed = [
        "TST102",
        "KDEN",
        "KLAS",
        "CONNR8 WERNR ZAKRY CHESZ TYEGR CHOWW4",
        "34000",
        "I",
        "B738/L",
    ];
    const NO_RULE: Filed = [
        "TST103",
        "KLAS",
        "KCOS",
        "ALS J60 HEC",
        "14000",
        "I",
        "B738/L",
    ];
    const VFR: Filed = ["TST104", "KDEN", "KCOS", "DCT", "9500", "V", "C172/G"];
    const NO_ROUTE: Filed = ["TST105", "KDEN", "KORD", "", "35000", "I", "B738/L"];

    fn set_plans(state: &AppState, plans: &[Filed]) {
        let pilots = plans.iter().map(
            |[
                callsign,
                departure,
                arrival,
                route,
                altitude,
                rules,
                aircraft,
            ]| {
                json!({ "cid": 1, "name": "A PILOT", "callsign": callsign, "flight_plan": {
                    "departure": departure, "arrival": arrival, "route": route,
                    "altitude": altitude, "flight_rules": rules, "aircraft_faa": aircraft,
                    "aircraft_short": aircraft.split('/').next().unwrap(), "deptime": "0100",
                } })
            },
        );
        let feed = json!({ "pilots": pilots.collect::<Vec<_>>(), "prefiles": [] });
        set_feed(state, &feed_read(state, feed, Utc::now()));
    }

    /// The page at this address, whitespace squeezed, and its status.
    async fn page(state: &Arc<AppState>, session: &Session, path: &str) -> (StatusCode, String) {
        let response = request(state, session, path).await;
        (response.status(), squeezed(&body_text(response).await))
    }

    /// The address of the form sent with these values, in the order of [`Form`].
    fn sent(values: [&str; 6]) -> String {
        let names = [
            "departure",
            "arrival",
            "type",
            "equipment",
            "altitude",
            "route",
        ];
        let fields = names.into_iter().zip(values);
        let fields = fields.map(|(name, value)| format!("{name}={}", urlencoding::encode(value)));
        format!("/ids/routes?{}", fields.collect::<Vec<_>>().join("&"))
    }

    /// The table's blocks: the typed route's, empty without one, then one for each flight.
    fn blocks(html: &str) -> Vec<&str> {
        html.split("<tbody")
            .skip(1)
            .map(|block| block.split("</tbody>").next().unwrap())
            .collect()
    }

    /// The cells after the route: what the check says.
    fn verdict_cells(block: &str) -> &str {
        let route = block.find("data-field=\"route\"").unwrap();
        let route = &block[route..];
        &route[route.find("</td>").unwrap()..]
    }

    /// "valid" as a word of its own, in any case, which the page never says.
    fn says_valid(html: &str) -> bool {
        html.split(|c: char| !c.is_alphanumeric())
            .any(|word| word.eq_ignore_ascii_case("valid"))
    }

    #[tokio::test]
    async fn the_snapshot_has_a_verdict_for_each_flight_plan_and_checks_only_what_changed() {
        let state = state().await;
        insert_facility_documents(&state).await;
        set_plans(&state, &[NO_ROUTE, MEETS_ITS_RULES, BREAKS_A_RULE]);
        let levels = async || {
            let snapshot = get_snapshot(&state).await.unwrap();
            let flights = snapshot.routes.flights.as_deref().unwrap();
            let of = |flight: &CheckedFlight| (flight.callsign.clone(), flight.level);
            flights.iter().map(of).collect::<Vec<_>>()
        };
        assert_eq!(
            levels().await,
            [
                ("TST101".to_string(), VerdictLevel::Invalid),
                ("TST102".to_string(), VerdictLevel::Checked),
                ("TST105".to_string(), VerdictLevel::CouldNotValidate),
            ]
        );
        assert_eq!(state.route_checker.evaluations(), 3);
        // the next snapshot: one plan is new, one is gone
        set_plans(&state, &[VFR, MEETS_ITS_RULES, BREAKS_A_RULE]);
        expire(&state).await;
        assert_eq!(levels().await[2].0, "TST104");
        assert_eq!(state.route_checker.evaluations(), 4);
    }

    #[tokio::test]
    async fn the_verdicts_add_only_the_checks_to_the_json_of_the_ids_pages() {
        let with_rules = state().await;
        let without = state_where(|state| state.route_checker = Default::default()).await;
        let mut answers = Vec::new();
        for state in [&with_rules, &without] {
            set_plans(state, &[BREAKS_A_RULE, NO_RULE]);
            let session = roster_session(state).await;
            for path in ["/ids/data", "/ids/KDEN/data"] {
                let mut data = response_json(request(state, &session, path).await).await;
                assert!(data.to_string().contains("TST101"));
                data["updated_at"].take();
                let checks = data.as_object_mut().unwrap().remove("checks").unwrap();
                assert_eq!(
                    checks["TST101"]["level"] == "invalid",
                    Arc::ptr_eq(state, &with_rules)
                );
                answers.push(data);
            }
        }
        assert_eq!(answers[..2], answers[2..]);
        let keys = |value: &serde_json::Value| {
            let keys = value.as_object().unwrap().keys();
            keys.cloned().collect::<Vec<_>>()
        };
        for added in ["flows", "routes"] {
            assert!(!keys(&answers[0]).contains(&added.to_string()), "{added}");
        }
    }

    #[tokio::test]
    async fn each_flight_plan_is_listed_with_its_verdict_the_worst_first() {
        let state = state().await;
        insert_facility_documents(&state).await;
        let plans = [NO_ROUTE, VFR, NO_RULE, MEETS_ITS_RULES, BREAKS_A_RULE];
        set_plans(&state, &plans);
        let session = roster_session(&state).await;
        let (status, html) = page(&state, &session, "/ids/routes").await;
        assert_eq!(status, StatusCode::OK);

        let blocks = blocks(&html);
        assert_eq!(blocks[0], " id=\"ids-rv-typed\" hx-preserve>");
        let row = blocks[1];
        for part in [
            " data-key=\"TST101\" data-dep=\"KDEN\" data-arr=\"\" data-level=\"invalid\">",
            "class=\"fw-semibold text-nowrap\">TST101</td>",
            "data-field=\"aircraft\" class=\"text-nowrap\">B738/L</td>",
            "data-field=\"departure\" class=\"text-nowrap\">KDEN</td>",
            "data-field=\"arrival\" class=\"text-nowrap\">KLAS</td>",
            "data-field=\"altitude\" class=\"text-nowrap\">340</td>",
            "data-field=\"route\"><mark class=\"ids-rv-mark\" data-level=\"invalid\">DVC</mark> <mark class=\"ids-rv-mark\" data-level=\"invalid\">J60</mark> <mark class=\"ids-rv-mark\" data-level=\"invalid\">HEC</mark></td>",
            // what each broken rule wants, in a few words
            "<td class=\"ids-rv-result\" title=\"SID required; West RNAV SID required; TYEGR CHOWW or SQIRE RKSTR; CONNR preferred\"><span class=\"badge text-bg-danger ids-rv-level\"><i class=\"bi bi-x-octagon-fill\" aria-hidden=\"true\"></i> Invalid</span></td>",
            // the route to file, with a button that copies it
            "id=\"ids-rv-copy-TST101\" data-copy=\"CONNR8 WERNR ZAKRY CHESZ TYEGR CHOWW4\" title=\"Copy the suggested route\" aria-label=\"Copy the suggested route\">",
            "</button><span class=\"ids-rv-suggested\"><ins class=\"ids-rv-fix\">CONNR8 WERNR ZAKRY CHESZ TYEGR CHOWW4</ins></span></td>",
        ] {
            assert!(row.contains(part), "{part}\n{row}");
        }
        // each document in short, open at the page, with its name on the resources page
        let sources = &row[row.find("<td class=\"ids-rv-doc\">").unwrap()..];
        let sources = sources.replace("&#x2f;", "/");
        let link = "<a href=\"/assets/865e1fee-21b2-4fc4-855b-455056bcae93_ZDV-D01 LOA (1).pdf#page=3\" title=\"D01-ZDV, 6.c.(1), with (b) to (d), page 3\" target=\"_blank\" rel=\"noopener\">D01-ZDV 6.c.(1)</a>";
        assert!(sources.contains(link), "{sources}");
        assert!(
            sources.contains("Appendix 2, Tables 1 to 5, page 23\""),
            "{sources}"
        );
        assert!(sources.contains(">DEN ATCT 2-1-2.a.(1)<"), "{sources}");
        assert_eq!(
            sources.matches("class=\"text-nowrap\"").count(),
            4,
            "{sources}"
        );
        // one line, and none of the check's sentences
        assert_eq!(row.matches("<tr").count(), 1);
        for word in ["Expected", "Filed:", "published SID", "Level", "Why"] {
            assert!(!blocks.concat().contains(word), "{word}");
        }

        let of = |callsign: &str| {
            let at = |block: &&str| block.contains(&format!("data-key=\"{callsign}\""));
            verdict_cells(blocks.iter().copied().find(at).unwrap())
        };
        let checked = of("TST102");
        assert!(
            checked.contains("Checked against 4 rules</span>"),
            "{checked}"
        );
        let nothing = "<td class=\"ids-rv-what\"></td> <td class=\"ids-rv-doc\"></td>";
        assert!(checked.contains(nothing), "{checked}");
        let unknown = "</i> Could not validate</span>";
        for (callsign, badge, reason) in [
            ("TST103", unknown, "No confirmed rule covers KLAS to KCOS."),
            ("TST105", unknown, "The filed route is empty."),
            ("TST104", "ids-rv-vfr\">VFR</span>", "Not checked."),
        ] {
            let cells = of(callsign);
            assert!(cells.contains(badge), "{cells}");
            assert!(
                cells.contains(&format!("colspan=\"2\">{reason}</td>")),
                "{cells}"
            );
        }
        let order: Vec<&str> = blocks[1..].iter().map(|block| &block[11..17]).collect();
        assert_eq!(order, ["TST101", "TST102", "TST103", "TST105", "TST104"]);

        // a Warning is not named without one
        assert!(html.contains("<span data-count=\"all\">5</span> <span data-count-noun>flight plans</span> <span data-count-where>on the IDS lists</span>:<span> <strong><span data-count=\"invalid\">1</span></strong> Invalid</span><span data-count-part=\"warning\" hidden>, <strong><span data-count=\"warning\">0</span></strong> Warning</span><span>, <strong><span data-count=\"preferred_route\">0</span></strong> Preferred route</span><span>, <strong><span data-count=\"checked\">1</span></strong> Checked</span><span>, <strong><span data-count=\"could_not_validate\">2</span></strong> Could not validate</span><span data-count-part=\"vfr\">, <strong><span data-count=\"vfr\">1</span></strong> VFR (not checked)</span>.</span>"), "{html}");
        assert!(html.contains("Checked against 134 confirmed rules from 25 documents. A flight plan without a finding has broken none of these rules; other rules may still apply to it."), "{html}");
        assert!(!says_valid(&html), "{html}");
        // nothing about the pilot beyond the callsign
        assert!(!html.contains("A PILOT"));
    }

    /// A preference is in no document, so the page has no section, page or link for it, and
    /// nothing of where the rules file says it comes from.
    #[tokio::test]
    async fn a_preferred_route_names_only_its_list() {
        let state = state().await;
        insert_facility_documents(&state).await;
        let mut preferred = MEETS_ITS_RULES;
        preferred[3] = "BAYLR6 TEHRU SQIRE RKSTR4";
        set_plans(&state, &[preferred]);
        let session = roster_session(&state).await;
        let (_, html) = page(&state, &session, "/ids/routes").await;
        let cells = verdict_cells(blocks(&html)[1]);
        assert!(cells.contains("</i> Preferred route</span>"), "{cells}");
        assert!(
            cells.contains("<td class=\"ids-rv-doc\"><span class=\"text-nowrap\"><span title=\"ZDV preferred routes\">ZDV preferred routes</span></span></td>"),
            "{cells}"
        );
        assert!(!cells.contains("<a "), "{cells}");
        let rules = state.route_checker.rules();
        let file = rules.file("zdv-preferred-routes").unwrap();
        let source = file.source.as_ref().unwrap();
        for part in [&source.statement, &source.by, &source.place] {
            assert!(!html.contains(part), "{part}");
        }
        let list = &html[html.find("<table").unwrap()..];
        assert!(!list.contains("vzdv-work"), "{list}");
    }

    /// A document that allows what is filed is one the route was checked against.
    #[tokio::test]
    async fn a_route_a_document_allows_is_checked() {
        let state = state().await;
        insert_facility_documents(&state).await;
        let filed = |callsign, arrival, route| -> Filed {
            [callsign, "KDEN", arrival, route, "11000", "I", "B738/L"]
        };
        let plans = [
            filed("TST111", "KAPA", "FQF"),
            filed("TST112", "KFMM", "AKO"),
        ];
        set_plans(&state, &plans);
        let session = roster_session(&state).await;
        let (_, html) = page(&state, &session, "/ids/routes").await;
        // what the flight will get, in one line that says it whole when it is pointed at
        let [_, inside, allowed] = blocks(&html)[..] else {
            panic!("{html}");
        };
        for block in [inside, allowed] {
            assert!(block.contains("Checked against 1 rule</span>"), "{block}");
        }
        let cells = verdict_cells(inside);
        let sentence = cells
            .split("class=\"ids-rv-info\" title=\"")
            .nth(1)
            .unwrap();
        let sentence = sentence.split('"').next().unwrap();
        assert!(sentence.contains("9,000 ft"), "{sentence}");
        assert!(
            cells.contains(&format!("\">{sentence}</span></td>")),
            "{cells}"
        );
        assert!(cells.contains(">DEN ATCT 2-1-3.b.(1)<"), "{cells}");
    }

    /// A long route is shown as what is wrong with it and the names around that
    /// (vzdv-work#141). The button copies all of the suggestion, and the card's box
    /// has all of the filed route.
    #[tokio::test]
    async fn a_long_route_is_shown_in_part_and_copied_whole() {
        const REST: &str =
            "DVC J60 HEC J9 AAAAA/N0450F360 DCT BBBBB DCT CCCCC DCT DDDDD DCT EEEEE DCT FFFFF";
        let long = "ROCKI7 DVC J60 HEC J9 AAAAA/N0450F360 DCT BBBBB DCT CCCCC DCT DDDDD DCT EEEEE DCT FFFFF";
        let plan = ["TST107", "KDEN", "RJTT", long, "34000", "I", "B738/L"];
        let state = state().await;
        insert_facility_documents(&state).await;
        set_plans(&state, &[plan]);
        let session = roster_session(&state).await;
        let (_, html) = page(&state, &session, "/ids/routes").await;
        let mark = "<mark class=\"ids-rv-mark\" data-level=\"invalid\">ROCKI7</mark>";
        let new = "<ins class=\"ids-rv-fix\">BAYLR6 TEHRU</ins>";
        let row = blocks(&html)[1].replace("&#x2f;", "/");
        for shown in [
            format!(
                "<td data-field=\"route\" title=\"{long}\">{mark} DVC J60 HEC J9 AAAAA/N0450F360 … </td>"
            ),
            format!("data-copy=\"BAYLR6 TEHRU {REST}\""),
            format!(
                "<span class=\"ids-rv-suggested\">{new} DVC J60 HEC J9 AAAAA/N0450F360 …</span>"
            ),
        ] {
            assert!(row.contains(&shown), "{shown} in {row}");
        }
        for path in ["/ids/data", "/ids/KDEN/data"] {
            let data = response_json(request(&state, &session, path).await).await;
            let check = &data["checks"]["TST107"];
            let of_a_route = |parts: &serde_json::Value, between: &str| {
                let parts = parts.as_array().unwrap().iter();
                parts
                    .map(|part| part["text"].as_str().unwrap())
                    .join(between)
            };
            assert_eq!(of_a_route(&check["route"], ""), long, "{path}");
            let suggestion = &check["suggestion"];
            assert_eq!(suggestion["route"], format!("BAYLR6 TEHRU {REST}"));
            assert_eq!(
                of_a_route(&suggestion["parts"], " "),
                "BAYLR6 TEHRU DVC J60 HEC J9 AAAAA/N0450F360 …"
            );
        }
    }

    #[test]
    fn a_filed_route_is_cut_around_its_marks() {
        // the marked names between stars
        let shown = |route: &str| {
            let parts: Vec<RoutePart> = { route.split('*').enumerate() }
                .filter(|(_, text)| !text.is_empty())
                .map(|(index, text)| RoutePart {
                    text: text.to_string(),
                    mark: (index % 2 == 1).then_some(VerdictLevel::Invalid),
                    conflict: false,
                })
                .collect();
            let shown = shown_parts(&parts);
            let is_whole = shown == parts;
            let texts = shown.iter().map(|part| match part.mark {
                Some(_) => format!("*{}*", part.text),
                None => part.text.clone(),
            });
            (texts.collect::<String>(), is_whole)
        };
        for (route, expected) in [
            ("A B C D E F *G* H I J K L", "… E F *G* H I J … "),
            // the group after a marked name stays with it and is no name
            (
                "A B C D E F *G*/N0450F350 DCT H I J K L",
                "… E F *G*/N0450F350 DCT H I J … ",
            ),
            // two far apart
            (
                "*A* B C D E F G H I J K L M *N*",
                "*A* B C D E F … I J K L M *N*",
            ),
            // names with dots between them, and small letters
            (
                "*BAYLR6*.TEHRU..DVC..dct..A..B..C D E F G H I",
                "*BAYLR6*.TEHRU..DVC..dct..A..B..C … ",
            ),
        ] {
            assert_eq!(shown(route), (expected.to_string(), false), "{route}");
        }
        for whole in ["*A* B  C D E F G H I J", "A B C D E F G H I J K L M", ""] {
            assert_eq!(shown(whole), (whole.to_string(), true));
        }
    }

    #[tokio::test]
    async fn a_typed_route_has_the_verdict_of_the_same_flight_plan() {
        let state = state().await;
        insert_facility_documents(&state).await;
        set_plans(&state, &[BREAKS_A_RULE]);
        let session = roster_session(&state).await;
        // as someone may type it: small letters, KDEN by its FAA code, a flight level
        let address = sent(["den", " klas ", "b738", "l", "fl340", "dvc  j60 hec"]);
        let (status, html) = page(&state, &session, &address).await;
        assert_eq!(status, StatusCode::OK);
        let [typed, flight] = blocks(&html)[..] else {
            panic!("{html}");
        };
        assert!(typed.contains("Typed route</span>"), "{typed}");
        assert!(typed.contains("class=\"text-nowrap\">KDEN</td>"), "{typed}");
        assert!(
            verdict_cells(typed).contains("</i> Invalid</span>"),
            "{typed}"
        );
        // the same line; a flight's button has an id, so that a refresh finds it again
        let flight = verdict_cells(flight).replace(" id=\"ids-rv-copy-TST101\"", "");
        assert_eq!(verdict_cells(typed).trim(), flight.trim());
        // it is in the form as it was typed, and counts as no flight
        assert!(
            html.contains("name=\"route\" value=\"dvc j60 hec\""),
            "{html}"
        );
        assert!(html.contains("<span data-count=\"all\">1</span>"), "{html}");
        assert!(html.contains("id=\"ids-rv-check\" open>"), "{html}");
        assert!(html.contains("href=\"/ids/routes\">Clear</a>"), "{html}");
        assert!(!says_valid(&html), "{html}");
        // the address opened again
        assert_eq!(blocks(&page(&state, &session, &address).await.1)[0], typed);

        // ICAO item 10a tells RNAV as the suffix does; without either the rules that need it say so
        let item_10a = sent(["KDEN", "KLAS", "B738", "SDE2FGRWXY", "340", "DVC J60 HEC"]);
        let (_, html) = page(&state, &session, &item_10a).await;
        assert_eq!(verdict_cells(blocks(&html)[0]), verdict_cells(typed));
        let bare = sent(["KDEN", "KSEA", "", "", "", "DVC J60 HEC"]);
        let (_, html) = page(&state, &session, &bare).await;
        let cells = verdict_cells(blocks(&html)[0]);
        assert!(cells.contains("Could not validate"), "{cells}");
        assert!(cells.contains("not applied: "), "{cells}");
    }

    #[tokio::test]
    async fn the_form_refuses_what_is_too_long_or_missing_and_keeps_what_was_typed() {
        let state = state().await;
        let session = roster_session(&state).await;
        // characters, not bytes
        let route = |length: usize| "é".repeat(length);
        let typed = |route: &str| sent(["KDEN", "KLAS", "B738", "L", "340", route]);
        let too_long = "A route of more than 1,000 characters can&#x27;t be checked.";
        let (status, html) = page(&state, &session, &typed(&route(1_001))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let message = format!("id=\"ids-rv-problem-route\" class=\"invalid-feedback\">{too_long}<");
        assert!(html.contains(&message), "{html}");
        assert!(html.contains("aria-describedby=\"ids-rv-problem-route\""));
        assert!(html.contains(&format!("name=\"route\" value=\"{}\"", route(1_001))));
        assert!(html.contains("name=\"departure\" value=\"KDEN\""));
        // nothing was checked
        assert!(!html.contains("Typed route"));
        let (status, html) = page(&state, &session, &typed(&route(1_000))).await;
        assert_eq!(status, StatusCode::OK);
        assert!(!html.contains(too_long));
        assert!(html.contains("Typed route"));

        for (values, field, message) in [
            (
                ["", "KLAS", "", "", "", "DVC"],
                "departure",
                "Type a departure airport.",
            ),
            (
                ["KDEN", " ", "", "", "", "DVC"],
                "arrival",
                "Type an arrival airport.",
            ),
            (
                ["KDEN", "KLAS", "", "", "", ""],
                "route",
                "Type a route to check: fixes, airways and procedures, separated by spaces.",
            ),
            (
                ["KDEN", "KLAS", "", &"L".repeat(41), "", "DVC"],
                "equipment",
                "At most 40 characters.",
            ),
        ] {
            let (status, html) = page(&state, &session, &sent(values)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{values:?}");
            let message =
                format!("id=\"ids-rv-problem-{field}\" class=\"invalid-feedback\">{message}<");
            assert!(html.contains(&message), "{message}\n{html}");
            assert_eq!(html.matches("class=\"invalid-feedback\"").count(), 1);
        }
        // the route alone in the address: the other two are missing
        let (status, html) = page(&state, &session, "/ids/routes?route=DVC").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(html.matches("class=\"invalid-feedback\"").count(), 2);
    }

    #[tokio::test]
    async fn typed_and_filed_text_is_escaped() {
        const SCRIPT: &str = "<script>alert(1)</script>";
        let state = state().await;
        let mut filed = BREAKS_A_RULE;
        filed[3] = SCRIPT;
        set_plans(&state, &[filed]);
        let session = roster_session(&state).await;
        let mut addresses = vec!["/ids/routes".to_string(), "/ids/routes/flights".to_string()];
        for field in 0..6 {
            let mut values = ["KDEN", "KLAS", "B738", "L", "340", "DVC J60 HEC"];
            values[field] = SCRIPT;
            addresses.push(sent(values));
        }
        // and in a route it is part of a suggestion, whose button has it too
        let values = ["KDEN", "KDRO", "B738", "L", "340", &format!("DVC {SCRIPT}")];
        addresses.push(sent(values));
        let (_, html) = page(&state, &session, &sent(values)).await;
        let copied = "data-copy=\"BAYLR6 TEHRU DVC &lt;SCRIPT&gt;";
        assert!(html.contains(copied), "{html}");
        for address in addresses {
            let (status, html) = page(&state, &session, &address).await;
            assert_eq!(status, StatusCode::OK, "{address}");
            let html = html.to_lowercase();
            assert!(!html.contains("<script>alert"), "{address}\n{html}");
            assert!(
                html.contains("&lt;script&gt;alert(1)&lt;"),
                "{address}\n{html}"
            );
        }
    }

    #[tokio::test]
    async fn only_controllers_on_the_roster_see_the_page() {
        let state = state().await;
        set_plans(&state, &[BREAKS_A_RULE]);
        let signed_in = session();
        signed_in
            .insert(SESSION_USER_INFO_KEY, user(true, true))
            .await
            .unwrap();
        register_user(&state, false, "ZDV").await;
        for (session, status) in [
            (session(), StatusCode::UNAUTHORIZED),
            (signed_in.clone(), StatusCode::FORBIDDEN),
        ] {
            for path in ["/ids/routes", "/ids/routes?route=DVC"] {
                let response = request(&state, &session, path).await;
                assert_eq!(response.status(), StatusCode::SEE_OTHER);
                assert_eq!(response.headers()["location"], "/");
            }
            let response = request(&state, &session, "/ids/routes/flights").await;
            assert_eq!(response.status(), status);
            assert!(response_json(response).await.get("error").is_some());
        }
        sqlx::query(vzdv::sql::SET_CONTROLLER_ON_ROSTER)
            .bind(123)
            .bind(true)
            .execute(&state.db)
            .await
            .unwrap();
        let session = signed_in;
        for path in ["/ids/routes", "/ids/routes/flights"] {
            let response = request(&state, &session, path).await;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()["cache-control"], "private, no-store");
            assert!(body_text(response).await.contains("TST101"));
        }
        // reached from the end of the filter bar of /ids, and from an airport's flight plans
        // with that airport; the script sets the number of Invalid routes (vzdv-work#100)
        let button = "SOPs and LOAs</span></button> <a id=\"ids-routes-button\" class=\"btn btn-sm btn-outline-secondary\" href=\"/ids/routes\">Route validation <span id=\"ids-routes-invalid\" class=\"badge text-bg-danger\" hidden></span></a> </div>";
        let (_, html) = page(&state, &session, "/ids").await;
        assert_eq!(html.matches(button).count(), 1, "{html}");
        assert_eq!(html.matches("href=\"/ids/routes").count(), 1);
        for airport in ["KDEN", "KGXY"] {
            let link = format!(
                "<a class=\"ids-plans-routes small ms-auto mb-1\" href=\"/ids/routes?airport={airport}\">Route validation <span id=\"ids-routes-invalid\" class=\"badge text-bg-danger\" hidden></span></a> <div class=\"ids-plans-legend"
            );
            let (_, html) = page(&state, &session, &format!("/ids/{airport}")).await;
            assert_eq!(html.matches(&link).count(), 1, "{airport}");
            assert_eq!(html.matches("href=\"/ids/routes").count(), 1);
        }
    }

    /// Off ZDV's preferred route, and nothing else.
    const NOT_PREFERRED: Filed = [
        "TST106",
        "KDEN",
        "KASE",
        "CONNR8 DBL",
        "24000",
        "I",
        "B738/L",
    ];
    const WARNED: Filed = [
        "TST107",
        "KDEN",
        "KBOI",
        "ZIMMR4 ZIMMR EKR",
        "34000",
        "I",
        "B738/L",
    ];

    /// The shipped rules, and one made up from ZDV's preference for CONNR to
    /// Las Vegas.
    async fn state_with_rule(change: impl FnOnce(&mut Rule)) -> Arc<AppState> {
        state_where(|state| {
            let mut rules = state.route_checker.rules().clone();
            let mut rule = rules
                .rule("zdv-preferred-routes/kden-klas")
                .unwrap()
                .clone();
            rule.id = "made-up/rule".to_string();
            change(&mut rule);
            rules.rules.push(rule);
            let aircraft = include_str!("../../../aircraft_types.json");
            let aircraft = AircraftTypes::from_json(aircraft).unwrap();
            let procedures = state.route_checker.procedures().cloned();
            state.route_checker =
                Checker::new(rules, Some(aircraft), procedures, &state.ids_config);
        })
        .await
    }

    /// The route cell of each row of the page's flight-plan list, by its key.
    fn listed_routes(html: &str) -> HashMap<&str, &str> {
        let list = &html[html.find("<tbody id=\"ids-plans-rows\">").unwrap()..];
        let list = list.split("</tbody>").next().unwrap();
        let rows = list.split("<tr data-key=\"").skip(1).map(|row| {
            let cell = &row[row.find("<td data-field=\"route\"").unwrap()..];
            let cell = cell.split("</td>").next().unwrap();
            (row.split('"').next().unwrap(), cell)
        });
        rows.collect()
    }

    /// The flight-plan lists of `/ids` and of an airport's page mark an Invalid
    /// route and one that isn't the preferred one; a Warning, "Could not
    /// validate" and VFR are for the card, whose data has them all
    /// (vzdv-work#100).
    #[tokio::test]
    async fn the_flight_plan_lists_mark_an_invalid_and_a_not_preferred_route_only() {
        let state = state_with_rule(|rule| {
            rule.applies = vec![
                Condition::Departure(vec!["KDEN".to_string()]),
                Condition::Arrival(vec!["KBOI".to_string()]),
            ];
            rule.level = Level::Advised;
            rule.short = Some("Should start with CONNR".to_string());
            rule.suggest = None;
        })
        .await;
        insert_facility_documents(&state).await;
        let no_rule = [
            "TST103",
            "KSEA",
            "KDEN",
            "SUMMA J15 HEC",
            "35000",
            "I",
            "B738/L",
        ];
        let plans = [
            BREAKS_A_RULE,
            NOT_PREFERRED,
            WARNED,
            MEETS_ITS_RULES,
            no_rule,
            VFR,
        ];
        set_plans(&state, &plans);
        let session = roster_session(&state).await;
        for (path, data) in [("/ids", "/ids/data"), ("/ids/KDEN", "/ids/KDEN/data")] {
            let (status, html) = page(&state, &session, path).await;
            assert_eq!(status, StatusCode::OK);
            let routes = listed_routes(&html);
            assert_eq!(routes.len(), 6, "{path}");
            let marked = |name: &str, level: &str| {
                format!("<mark class=\"ids-rv-mark\" data-level=\"{level}\">{name}</mark>")
            };
            let flag = |level: &str, badge: &str, icon: &str, word: &str| {
                format!(
                    "<td data-field=\"route\" class=\"font-monospace\"><button type=\"button\" data-field=\"flag\" data-level=\"{level}\" class=\"ids-rv-flag badge {badge}\" aria-haspopup=\"dialog\"><i class=\"bi {icon}\" aria-hidden=\"true\"></i> {word}</button> "
                )
            };
            let invalid = flag("invalid", "text-bg-danger", "bi-x-octagon-fill", "Invalid");
            let names = ["DVC", "J60", "HEC"].map(|name| marked(name, "invalid"));
            assert_eq!(routes["TST101"], invalid + &names.join(" "), "{path}");
            let word = "Preferred route";
            let other = flag(
                "preferred_route",
                "text-bg-info",
                "bi-signpost-2-fill",
                word,
            );
            assert!(routes["TST106"].starts_with(&other), "{}", routes["TST106"]);
            assert!(routes["TST106"].contains(&marked("DBL", "preferred_route")));
            for [key, _, _, route, ..] in &plans[2..] {
                let plain = format!("<td data-field=\"route\" class=\"font-monospace\">{route}");
                assert_eq!(routes[key], plain, "{path}");
            }
            assert_eq!(html.matches("data-field=\"flag\"").count(), 2, "{path}");
            // one tooltip for all of them, which the script fills (vzdv-work#140)
            assert_eq!(html.matches("id=\"ids-plan-tip\"").count(), 1, "{path}");

            // the card's data, on the page and in each refresh
            let checks = response_json(request(&state, &session, data).await).await;
            let checks = &checks["checks"];
            let own = "<script type=\"application/json\" id=\"ids-checks-data\">";
            let own = html.split(own).nth(1).unwrap().split("</script>").next();
            let own: serde_json::Value = serde_json::from_str(own.unwrap()).unwrap();
            assert_eq!(own, *checks);
            assert_eq!(checks.as_object().unwrap().len(), 6);

            let broken = &checks["TST101"];
            assert_eq!(broken["level"], "invalid");
            let wants = broken["findings"].as_array().unwrap().iter();
            let wants: Vec<_> = wants.map(|finding| &finding["wants"]).collect();
            assert_eq!(
                wants,
                [
                    "SID required",
                    "West RNAV SID required",
                    "TYEGR CHOWW or SQIRE RKSTR",
                    "CONNR preferred"
                ]
            );
            assert_eq!(broken["findings"][3]["level"], "preferred_route");
            assert_eq!(
                broken["suggestion"]["route"],
                "CONNR8 WERNR ZAKRY CHESZ TYEGR CHOWW4"
            );
            let sources = broken["sources"].as_array().unwrap();
            let cited = |cite: &str| sources.iter().find(|source| source["cite"] == cite);
            let loa = cited("D01-ZDV 6.c.(1)").unwrap();
            assert_eq!(loa["page"], 3);
            assert!(loa["link"].as_str().unwrap().ends_with("#page=3"));

            let other = &checks["TST106"];
            assert_eq!(other["level"], "preferred_route");
            assert_eq!(other["suggestion"]["route"], "CONNR8 CONNR MMARY MMARY1");
            assert_eq!(other["sources"][0]["cite"], "ZDV preferred routes");
            assert_eq!(other["sources"].as_array().unwrap().len(), 1);
            assert_eq!(other["sources"][0]["page"], json!(null));

            let warned = &checks["TST107"];
            assert_eq!(warned["level"], "warning");
            assert_eq!(warned["findings"][0]["wants"], "Should start with CONNR");
            assert_eq!(checks["TST102"]["level"], "checked");
            // what is empty is left out
            assert_eq!(checks["TST102"].as_object().unwrap().len(), 2);
            assert_eq!(
                checks["TST103"],
                json!({ "level": "could_not_validate", "reason": "No confirmed rule covers KSEA to KDEN." })
            );
            assert_eq!(checks["TST104"], json!({ "level": "vfr" }));
        }
        // an airport's data has only its own plans
        let data = response_json(request(&state, &session, "/ids/KCOS/data").await).await;
        let checks = data["checks"].as_object().unwrap();
        assert_eq!(checks.keys().collect::<Vec<_>>(), ["TST104"]);
    }

    /// The route validation page, `/ids` and an airport's page show it, with
    /// nothing in place of what wasn't filed (vzdv-work#122).
    #[tokio::test]
    async fn each_table_shows_the_aircraft_and_its_equipment_suffix_as_filed() {
        let state = state().await;
        let filed = [
            ("TST201", "B738/L", "B738/L"),
            ("TST202", "C172", "C172"),
            ("TST203", "/G", "/G"),
            ("TST204", "", "—"),
        ];
        let plans = filed.map(|(callsign, aircraft, _)| {
            [callsign, "KDEN", "KLAS", "DVC", "34000", "I", aircraft]
        });
        set_plans(&state, &plans);
        let session = roster_session(&state).await;
        for path in ["/ids/routes", "/ids", "/ids/KDEN"] {
            let (_, html) = page(&state, &session, path).await;
            let heading = "Callsign</th> <th scope=\"col\" title=\"Aircraft type and equipment suffix\">Type</th> <th";
            assert_eq!(html.matches(heading).count(), 1, "{path}");
            for (callsign, _, shown) in filed {
                let row = html
                    .split(&format!("data-key=\"{callsign}\""))
                    .nth(1)
                    .unwrap();
                let cell = "<td data-field=\"aircraft\" class=\"text-nowrap\">";
                let cell = row.split(cell).nth(1).unwrap();
                assert_eq!(cell.split("</td>").next(), Some(shown), "{path} {callsign}");
            }
        }
        // and a route someone typed
        let path = "/ids/routes?departure=KDEN&arrival=KLAS&type=c172&equipment=g&route=DVC";
        let (_, html) = page(&state, &session, path).await;
        assert!(blocks(&html)[0].contains("class=\"text-nowrap\">C172/G</td>"));
    }

    /// The card links to its flight on the page, on an airport's page among that
    /// airport's.
    #[tokio::test]
    async fn the_page_opens_at_the_flight_of_a_card() {
        let state = state().await;
        set_plans(&state, &[BREAKS_A_RULE]);
        let session = roster_session(&state).await;
        for (path, airport) in [("/ids", ""), ("/ids/KDEN", "KDEN"), ("/ids/KGXY", "KGXY")] {
            let (_, html) = page(&state, &session, path).await;
            let link = format!(
                "<a data-field=\"check_link\" data-airport=\"{airport}\" class=\"small\">Open on the route validation page</a>"
            );
            assert_eq!(html.matches(&link).count(), 1, "{path}");
        }
        for (path, flight) in [
            ("/ids/routes", ""),
            ("/ids/routes?flight=TST101", "TST101"),
            ("/ids/routes?airport=KDEN&flight=TST101+(2)", "TST101 (2)"),
            ("/ids/routes?flight=%22%3E%3Cb%3E", "&quot;&gt;&lt;b&gt;"),
        ] {
            let (status, html) = page(&state, &session, path).await;
            assert_eq!(status, StatusCode::OK);
            let open =
                format!("<div id=\"ids-rv-page\" data-rules=\"true\" data-flight=\"{flight}\">");
            assert!(html.contains(&open), "{path}");
        }
    }

    /// A rule whose list of names is empty can't come from a file, and the search
    /// for a new start doesn't expect one: a stand-in for a fault in the check.
    /// No rule offers a whole route to Durango, so that search is reached.
    #[tokio::test]
    async fn a_plan_whose_check_fails_is_still_listed_as_could_not_validate() {
        let state = state_with_rule(|rule| {
            rule.applies = vec![
                Condition::Departure(vec!["KDEN".to_string()]),
                Condition::Arrival(vec!["KDRO".to_string()]),
            ];
            rule.suggest = None;
            rule.effect = Effect::Requires(Requirement::Route {
                at: At::Start,
                one_of: vec![vec![]],
            });
        })
        .await;
        let fails = ["TST101", "KDEN", "KDRO", "DVC", "34000", "I", "B738/L"];
        set_plans(&state, &[fails, NOT_PREFERRED]);
        let session = roster_session(&state).await;
        let data = response_json(request(&state, &session, "/ids/data").await).await;
        assert_eq!(
            data["checks"]["TST101"],
            json!({ "level": "could_not_validate", "reason": "The check itself failed." })
        );
        // the other one is checked
        assert_eq!(data["checks"]["TST106"]["level"], "preferred_route");
        let (_, html) = page(&state, &session, "/ids").await;
        let routes = listed_routes(&html);
        assert!(routes["TST101"].ends_with(">DVC"));
        let (_, html) = page(&state, &session, "/ids/routes").await;
        assert!(html.contains(
            "data-key=\"TST101\" data-dep=\"KDEN\" data-arr=\"KDRO\" data-level=\"could_not_validate\">"
        ));
        assert!(html.contains("The check itself failed."));
    }

    #[tokio::test]
    async fn the_refresh_has_the_new_flights_and_no_page_around_them() {
        let state = state().await;
        set_plans(&state, &[BREAKS_A_RULE]);
        let session = roster_session(&state).await;
        let (_, before) = page(&state, &session, "/ids/routes/flights").await;
        assert!(before.contains("data-key=\"TST101\""), "{before}");
        set_plans(&state, &[MEETS_ITS_RULES, NO_ROUTE]);
        expire(&state).await;
        let (_, html) = page(&state, &session, "/ids/routes/flights").await;
        assert_eq!(blocks(&html).len(), 3);
        // what stays on the page: the typed route by its id, the form, the tabs
        assert_eq!(blocks(&html)[0], " id=\"ids-rv-typed\" hx-preserve>");
        for part in ["<html", "<form", "role=\"tab\"", "<script"] {
            assert!(!html.contains(part), "{part}\n{html}");
        }
        // what htmx puts in its place by its id
        for (id, number) in [
            ("ids-rv-count-findings", 0),
            ("ids-rv-count-could_not_validate", 1),
            ("ids-rv-count-all", 2),
        ] {
            let badge = &html[html.find(&format!("<span id=\"{id}\"")).unwrap()..];
            let badge = &badge[..badge.find("</span></span>").unwrap()];
            assert!(badge.contains("hx-swap-oob=\"true\""), "{badge}");
            assert!(badge.ends_with(&format!(">{number}")), "{badge}");
        }
        for tag in [
            "<span id=\"ids-rv-counts\" hx-swap-oob=\"true\">",
            "<p id=\"ids-status\" class=\"text-muted\" hx-swap-oob=\"true\">Snapshot updated: <time",
            "<p id=\"ids-rv-cycle\" class=\"small text-warning mb-1\" hx-swap-oob=\"true\"",
            "<p id=\"ids-warning\" class=\"alert alert-warning\" role=\"status\" hidden hx-swap-oob=\"true\">",
        ] {
            assert!(html.contains(tag), "{tag}\n{html}");
        }
        // on the page itself nothing is out of band
        let (_, html) = page(&state, &session, "/ids/routes").await;
        assert!(!html.contains("hx-swap-oob"));
    }

    #[tokio::test]
    async fn without_the_feed_a_typed_route_is_still_checked() {
        let state = state().await;
        state.cache.insert(
            FEED_CACHE_KEY.into(),
            CacheEntry::new("invalid JSON".into()),
        );
        let session = roster_session(&state).await;
        let address = sent(["KDEN", "KLAS", "B738", "L", "340", "DVC J60 HEC"]);
        let (status, html) = page(&state, &session, &address).await;
        assert_eq!(status, StatusCode::OK);
        let [typed] = blocks(&html)[..] else {
            panic!("{html}");
        };
        assert!(
            verdict_cells(typed).contains("</i> Invalid</span>"),
            "{typed}"
        );
        assert!(
            html.contains("ids-rv-table\" data-known=\"false\">"),
            "{html}"
        );
        assert!(html.contains("data-empty> <p class=\"mb-0 fw-semibold\" data-empty-title>Unknown: the VATSIM data feed can't be read right now.</p>"), "{html}");
        for key in ["all", "invalid", "findings"] {
            assert!(
                html.contains(&format!("<span data-count=\"{key}\">?</span>")),
                "{key}"
            );
        }
    }

    #[tokio::test]
    async fn without_rules_the_page_says_so_and_nothing_is_validated() {
        let state = state_where(|state| state.route_checker = Default::default()).await;
        set_plans(&state, &[BREAKS_A_RULE, MEETS_ITS_RULES]);
        let session = roster_session(&state).await;
        let (status, html) = page(&state, &session, "/ids/routes").await;
        assert_eq!(status, StatusCode::OK);
        assert!(html.contains("<div class=\"alert alert-warning\" role=\"alert\"><strong>No rules loaded.</strong> No route can be checked, so every IFR flight plan reads “Could not validate”. The site's log names the file and the error.</div>"), "{html}");
        assert!(html.contains("<div id=\"ids-rv-page\" data-rules=\"false\" data-flight=\"\">"));
        for block in &blocks(&html)[1..] {
            assert!(block.contains("Could not validate</span>"), "{block}");
            assert!(block.contains(">No rules loaded.</td>"), "{block}");
        }
        assert!(!says_valid(&html));
    }

    #[test]
    fn a_rules_file_that_could_not_be_loaded_is_counted_once() {
        use vzdv::routes::rules::Problem;
        let mut rules = crate::route_checker::tests::loaded("../ids.json")
            .rules()
            .clone();
        assert_eq!(RulesLoaded::of(&rules).failed, 0);
        let problem = |file: &str| Problem {
            file: file.to_string(),
            rule: None,
            what: "a fault".to_string(),
        };
        // a loaded file with a faulty rule isn't one
        rules.problems = ["not-loaded", "not-loaded", "den-atct"]
            .map(problem)
            .to_vec();
        let loaded = RulesLoaded::of(&rules);
        assert_eq!(
            loaded,
            RulesLoaded {
                any: true,
                confirmed: 134,
                documents: 25,
                failed: 1
            }
        );
    }

    #[tokio::test]
    async fn an_airport_in_the_address_is_offered_first_and_an_unknown_one_is_ignored() {
        let state = state().await;
        let session = roster_session(&state).await;
        for airport in ["KDEN", "den", "%20kden%20"] {
            let (_, html) = page(&state, &session, &format!("/ids/routes?airport={airport}")).await;
            assert!(html.contains("data-airport=\"KDEN\""), "{html}");
            assert!(html.contains("hidden> <option value=\"airport\" selected>KDEN only</option> <option value=\"all\">All airports</option> <option value=\"towered\">Towered only</option> <option value=\"D01\">D01</option>"), "{html}");
            assert!(html.contains("name=\"airport\" value=\"KDEN\""), "{html}");
        }
        // with a typed route, which the link beside the form clears and no more
        let address = format!("{}&airport=KDEN", sent(["KDEN", "KLAS", "", "", "", "DVC"]));
        let (_, html) = page(&state, &session, &address).await;
        assert!(
            html.contains("href=\"/ids/routes?airport=KDEN\">Clear</a>"),
            "{html}"
        );
        for airport in ["KLAX", "", "%22%3E%3Cscript%3Ealert(1)%3C/script%3E", "%ff"] {
            let (status, html) =
                page(&state, &session, &format!("/ids/routes?airport={airport}")).await;
            assert_eq!(status, StatusCode::OK);
            assert!(html.contains("data-airport=\"\""), "{html}");
            assert!(
                !html.contains(" only</option> <option value=\"all\">"),
                "{html}"
            );
            assert!(!html.to_lowercase().contains("alert(1)"), "{html}");
            assert!(!html.contains("name=\"airport\""), "{html}");
        }
    }

    #[tokio::test]
    async fn a_typed_route_is_in_no_table_of_the_database() {
        let state = state().await;
        set_plans(&state, &[BREAKS_A_RULE]);
        let session = roster_session(&state).await;
        let address = sent(["KDEN", "KLAS", "B738", "L", "340", "ZZQXV J60 HEC"]);
        let (_, html) = page(&state, &session, &address).await;
        assert!(html.contains(">ZZQXV</mark>"), "{html}");
        let tables: Vec<String> =
            sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table'")
                .fetch_all(&state.db)
                .await
                .unwrap();
        assert!(tables.len() > 10);
        let mut rows = 0;
        for table in tables {
            let columns: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info(?)")
                .bind(&table)
                .fetch_all(&state.db)
                .await
                .unwrap();
            let text = columns
                .iter()
                .map(|column| format!("COALESCE(CAST(\"{column}\" AS TEXT), '')"))
                .join(" || ' ' || ");
            let held: Vec<String> = sqlx::query_scalar(&format!("SELECT {text} FROM \"{table}\""))
                .fetch_all(&state.db)
                .await
                .unwrap();
            rows += held.len();
            assert!(!held.iter().any(|row| row.contains("ZZQXV")), "{table}");
        }
        // the controller is in there
        assert!(rows > 0);
        // nor in the session
        for key in ["ZZQXV", "route", "routes"] {
            assert_eq!(session.get::<String>(key).await.unwrap(), None);
        }
    }

    #[test]
    fn a_section_in_short_is_the_place_it_starts_with() {
        for (section, short) in [
            ("2-1-2.a.(1); Appendix 2, Tables 1 to 5", "2-1-2.a.(1)"),
            ("6.c.(1), with (b) to (d)", "6.c.(1)"),
            ("6.c.(1)(b)", "6.c.(1)(b)"),
            ("Appendix 2, Table 5", "Appendix 2, Table 5"),
            (
                "Attachment 1, Table 2, with note 1",
                "Attachment 1, Table 2",
            ),
            ("Attachment 1, ZDV to ZLA 54/55 and 35/36", "Attachment 1"),
        ] {
            assert_eq!(in_short(section), short);
        }
    }

    /// One flight's line, from a verdict made up for it.
    fn line(state: &AppState, flight: &CheckedFlight) -> String {
        let template = state.templates.get_template("ids/_routes.jinja").unwrap();
        let macros = template.eval_to_state(context! {}).unwrap();
        let html = macros.call_macro("row", &[Value::from_serialize(flight)]);
        squeezed(&html.unwrap())
    }

    /// What no shipped rule gives: two rules that disagree, a document that is only a link, and
    /// what a flight will get beside a reason or a broken rule.
    #[tokio::test]
    async fn a_line_says_what_to_file_or_why_there_is_nothing_to_say() {
        let state = state().await;
        let rules = state.route_checker.rules();
        let (sop, loa) = ("den-atct/2-1-2-a-1/west", "d01-zdv/6-c-9");
        let finding = |rule: &str, level, marks: &[(usize, usize)], conflict| {
            let rule = rules.rule(rule).unwrap();
            Finding {
                level,
                reason: format!("The reason of {}.", rule.id),
                short: rule.short.clone(),
                expected: "CONNR# first".to_string(),
                filed: Some("DVC first".to_string()),
                marks: marks.iter().map(|&(from, to)| from..to).collect(),
                instead_ft: Vec::new(),
                rule: rule.id.clone(),
                document: rules.file(&rule.file).unwrap().document.clone(),
                revision: None,
                section: rule.section.clone(),
                page: rule.page,
                conflict,
            }
        };
        // one document is a link, the other no resource
        let resource = Resource {
            name: "DEN ATCT - 7110.1G".to_string(),
            link: Some("https://example.com/den".to_string()),
            ..Default::default()
        };
        let documents = documents(rules, &[resource]);
        let shown = |level, findings, reason: Option<&str>, no_suggestion: Option<&str>| {
            let verdict = Verdict {
                level,
                checked: 1,
                findings,
                set_aside: Vec::new(),
                not_applied: Vec::new(),
                reason: reason.map(str::to_string),
                suggestion: None,
                no_suggestion: no_suggestion.map(str::to_string),
                rules_version: String::new(),
            };
            checked(&verdict, "DVC J60 HEC", &documents)
        };

        let disagree = shown(
            VerdictLevel::CouldNotValidate,
            vec![
                finding(sop, VerdictLevel::Invalid, &[(0, 3), (8, 11)], true),
                finding(loa, VerdictLevel::Warning, &[(0, 3)], true),
                finding(sop, VerdictLevel::Info, &[], false),
            ],
            Some("Two rules disagree."),
            None,
        );
        let part = |text: &str, mark: Option<VerdictLevel>| RoutePart {
            text: text.to_string(),
            mark,
            conflict: mark.is_some(),
        };
        // the names two findings are about marked once, for the worse one
        assert_eq!(
            disagree.route,
            [
                part("DVC", Some(VerdictLevel::Invalid)),
                part(" J60 ", None),
                part("HEC", Some(VerdictLevel::Invalid)),
            ]
        );
        let den = Source {
            cite: "DEN ATCT 2-1-2.a.(1)".to_string(),
            page: Some(23),
            name: "DEN ATCT - 7110.1G, 2-1-2.a.(1); Appendix 2, Tables 1 to 5, page 23".to_string(),
            link: Some("https://example.com/den".to_string()),
        };
        let d01 = Source {
            cite: "D01-ZDV 6.c.(9)".to_string(),
            page: Some(4),
            name: "D01-ZDV, 6.c.(9), page 4".to_string(),
            link: None,
        };
        assert_eq!(disagree.sources, [den.clone(), d01.clone()]);
        let html = line(&state, &disagree);
        assert_eq!(html.matches("data-level=\"conflict\"").count(), 2, "{html}");
        assert!(html.contains(">Two rules disagree.</span></td>"), "{html}");
        assert!(
            !html.contains("Invalid") && !html.contains("title=\"\""),
            "{html}"
        );

        // more than one broken rule, one of them twice; no single route
        let broken = shown(
            VerdictLevel::Invalid,
            vec![
                finding(sop, VerdictLevel::Invalid, &[(0, 3)], false),
                finding(sop, VerdictLevel::Invalid, &[(0, 3)], false),
                finding(loa, VerdictLevel::Warning, &[], false),
                finding(loa, VerdictLevel::Info, &[], false),
            ],
            None,
            Some("20 SIDs fit"),
        );
        assert_eq!(broken.sources, [den, d01.clone()]);
        // a rule without a `short` says it in its own sentence
        assert_eq!(
            broken.wants,
            "West RNAV SID required; The reason of d01-zdv/6-c-9."
        );
        let html = line(&state, &broken);
        assert!(html.contains("<td class=\"ids-rv-what\"><span class=\"text-body-secondary\">No single route:</span> 20 SIDs fit</td>"), "{html}");
        assert!(!html.contains("<button"), "{html}");

        // an SOP that wants what an LOA does isn't cited beside it
        let both = ["pub-atct/3-2-a-i", "pub-d01/8-b-2-a"];
        let both = both.map(|rule| finding(rule, VerdictLevel::Invalid, &[(0, 3)], false));
        for (findings, cite) in [
            (both.to_vec(), "PUB-D01 8.b.(2)(a)"),
            (both[..1].to_vec(), "PUB ATCT 3-2.a.i"),
        ] {
            let same = shown(VerdictLevel::Invalid, findings, None, None);
            assert_eq!(same.wants, "CANYN# required");
            let cites = same.sources.iter().map(|source| source.cite.as_str());
            assert_eq!(cites.collect::<Vec<_>>(), [cite]);
        }

        // a reason, and what the flight will get all the same
        let unknown = shown(
            VerdictLevel::CouldNotValidate,
            vec![finding(loa, VerdictLevel::Info, &[], false)],
            Some("No confirmed rule covers KDEN to KFMM."),
            None,
        );
        let note = "No confirmed rule covers KDEN to KFMM. The reason of d01-zdv/6-c-9.";
        assert_eq!(
            (unknown.note.as_str(), &unknown.sources[..]),
            (note, &[d01][..])
        );

        // a SID without its number can't be filed, so there is no button
        let mut unnumbered = broken;
        unnumbered.no_suggestion = None;
        let part = |text: &str, changed| SuggestedPart {
            text: text.to_string(),
            changed,
        };
        unnumbered.suggestion = Some(Suggestion {
            parts: vec![part("BAYLR#", true), part("DVC", false), part("GUP", true)],
            route: "BAYLR# DVC GUP".to_string(),
            revision_known: false,
        });
        let html = line(&state, &unnumbered);
        assert!(html.contains("<td class=\"ids-rv-what\"><span class=\"ids-rv-suggested\"><ins class=\"ids-rv-fix\">BAYLR#</ins> DVC <ins class=\"ids-rv-fix\">GUP</ins></span> <span class=\"text-body-secondary\">revision not known</span></td>"), "{html}");
        assert!(!html.contains("<button"), "{html}");
    }

    /// The page's lines, the form, the lists and the card's data, each with the altitudes to
    /// file instead of a wrong one (vzdv-work#119).
    #[tokio::test]
    async fn a_wrong_cruise_altitude_is_marked_with_those_to_file_instead() {
        let state = state_where(|state| {
            let airports = crate::route_checker::load_airports(std::path::Path::new("../ids.json"));
            assert!(airports.is_some());
            let checker = std::mem::take(&mut state.route_checker);
            state.route_checker = checker.with_airports(airports);
        })
        .await;
        insert_facility_documents(&state).await;
        let with = |plan: Filed, callsign, altitude| {
            let [_, departure, arrival, route, _, rules, aircraft] = plan;
            [
                callsign, departure, arrival, route, altitude, rules, aircraft,
            ]
        };
        let to_kcos = [
            "TST204",
            "KDEN",
            "KCOS",
            "LUFSE V389 ADANE BRK",
            "12000",
            "I",
            "B738/L",
        ];
        let plans = [
            with(MEETS_ITS_RULES, "TST201", "35000"),
            with(BREAKS_A_RULE, "TST202", "35000"),
            with(NO_RULE, "TST203", "14000"),
            to_kcos,
            with(MEETS_ITS_RULES, "TST205", "34000"),
            with(NO_RULE, "TST206", "15000"),
            with(VFR, "TST207", "9000"),
        ];
        set_plans(&state, &plans);
        let session = roster_session(&state).await;
        let (_, html) = page(&state, &session, "/ids/routes").await;
        let of = |callsign: &str| {
            let key = format!("data-key=\"{callsign}\"");
            let mut blocks = blocks(&html).into_iter();
            blocks.find(|block| block.contains(&key)).unwrap()
        };
        let mark = |altitude: &str| {
            format!("<mark class=\"ids-rv-mark\" data-level=\"invalid\">{altitude}</mark></td>")
        };
        let instead = |altitudes: &str| {
            format!(
                "<div><span class=\"text-body-secondary\">Altitude:</span> <ins class=\"ids-rv-fix\">{altitudes}</ins>"
            )
        };
        let faa = format!(
            "<a href=\"{}\" title=\"FAA JO 7110.65, 4-5-2; TBL 4-5-1\" target=\"_blank\" rel=\"noopener\">FAA JO 7110.65 4-5-2</a>",
            altitude::URL.replace('/', "&#x2f;")
        );
        // the route met its rules: nothing is said of it
        let only = of("TST201");
        assert!(only.contains(&mark("350")), "{only}");
        assert!(
            only.contains("title=\"Wrong altitude for direction\""),
            "{only}"
        );
        let what = format!(
            "<td class=\"ids-rv-what\">{}</div></td>",
            instead("FL340 or FL360")
        );
        assert!(only.contains(&what), "{only}");
        assert!(only.contains(&faa), "{only}");
        // beside a broken route rule: the route first
        let both = of("TST202");
        for part in [
            "data-copy=\"CONNR8 WERNR ZAKRY CHESZ TYEGR CHOWW4\"",
            &instead("FL340 or FL360"),
            "; Wrong altitude for direction;",
            "DEN ATCT 2-1-2.a.(1)</a>",
            &faa,
        ] {
            assert!(both.contains(part), "{part}\n{both}");
        }
        // no rule is about its route
        let unknown = of("TST203");
        assert!(unknown.contains(&mark("140")), "{unknown}");
        let what = format!(
            "{} <span class=\"text-body-secondary text-nowrap\" title=\"No confirmed rule covers KLAS to KCOS.\">Route: could not validate</span></div></td>",
            instead("13000 or 15000")
        );
        assert!(unknown.contains(&what), "{unknown}");
        // an LOA's altitude
        let loa = of("TST204");
        assert!(loa.contains(&instead("11000")), "{loa}");
        assert!(
            loa.contains("Wrong altitude for KDEN to KCOS\"") && loa.contains(">COS-D01 2.A.a.1</"),
            "{loa}"
        );
        assert!(!loa.contains("FAA JO"), "{loa}");
        for (callsign, level) in [
            ("TST205", "Checked against"),
            ("TST206", "Could not validate"),
            ("TST207", ">VFR</span>"),
        ] {
            let right = of(callsign);
            assert!(right.contains(level), "{right}");
            assert!(!right.contains("ids-rv-mark") && !right.contains("Altitude:"));
        }
        assert!(!says_valid(&html));

        // the form says the same of the same flight, however the altitude is typed
        let [_, departure, arrival, route, ..] = plans[0];
        for altitude in ["FL350", "35000", "350"] {
            let typed = [departure, arrival, "B738", "L", altitude, route];
            let (_, html) = page(&state, &session, &sent(typed)).await;
            let typed = blocks(&html)[0];
            assert!(typed.contains(&mark("350")), "{typed}");
            assert_eq!(verdict_cells(typed), verdict_cells(only), "{altitude}");
        }

        // a list marks the altitude and names the flight Invalid; its route has no mark
        for (path, data) in [("/ids", "/ids/data"), ("/ids/KDEN", "/ids/KDEN/data")] {
            let (_, html) = page(&state, &session, path).await;
            let row = html.split("<tr data-key=\"TST201\"").nth(1).unwrap();
            let row = row.split("</tr>").next().unwrap();
            let cell = format!(
                "<td data-field=\"altitude\" class=\"text-nowrap\">{}",
                mark("350")
            );
            assert!(row.contains(&cell), "{row}");
            let flagged = format!("</i> Invalid</button> {route}</td>");
            assert!(row.contains(&flagged), "{row}");
            let right = html.split("<tr data-key=\"TST205\"").nth(1).unwrap();
            assert!(right.contains("<td data-field=\"altitude\" class=\"text-nowrap\">340</td>"));

            let checks = response_json(request(&state, &session, data).await).await;
            let checks = &checks["checks"];
            assert_eq!(
                checks["TST201"],
                json!({
                    "level": "invalid", "checked": checks["TST205"]["checked"],
                    "findings": [{"level": "invalid", "wants": "Wrong altitude for direction"}],
                    "wrong_altitude": {"level": "invalid", "instead": ["FL340", "FL360"]},
                    "sources": [{
                        "cite": "FAA JO 7110.65 4-5-2", "page": null,
                        "name": "FAA JO 7110.65, 4-5-2; TBL 4-5-1", "link": altitude::URL,
                    }],
                })
            );
            assert_eq!(
                checks["TST204"]["wrong_altitude"]["instead"],
                json!(["11000"])
            );
            assert!(checks["TST205"].get("wrong_altitude").is_none());
        }
    }

    /// The numbers of a cycle that is over may be old, which the page says and its refresh too.
    #[tokio::test]
    async fn the_page_says_when_the_navigation_datas_days_are_over() {
        let state = state().await;
        let checker = &state.route_checker;
        let day = |text: &str| text.parse::<NaiveDate>().unwrap();
        let last_day = checker.procedures().unwrap().cycle.to;
        assert_eq!(ended_cycle(checker, last_day), None);
        assert_eq!(ended_cycle(checker, day("2020-01-01")), None);
        assert_eq!(ended_cycle(checker, day("2100-01-01")), Some(last_day));
        assert_eq!(ended_cycle(&Checker::default(), day("2100-01-01")), None);

        let template = state.templates.get_template("ids/_routes.jinja").unwrap();
        let macros = template.eval_to_state(context! {}).unwrap();
        let line = |ended_cycle: Option<&str>| {
            let html = macros.call_macro("cycle", &[context! { ended_cycle }]);
            squeezed(&html.unwrap())
        };
        assert_eq!(
            line(Some("2027-01-20")),
            "<p id=\"ids-rv-cycle\" class=\"small text-warning mb-1\">Navigation data is from the cycle that ended 2027-01-20. Revision numbers in suggestions may be old.</p>"
        );
        assert!(line(None).ends_with(" hidden></p>"));
    }
}
