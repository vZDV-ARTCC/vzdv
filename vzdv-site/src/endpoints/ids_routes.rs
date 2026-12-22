//! What the rules in `ids_routes/` say about the flight plans of the IDS lists, as
//! part of the IDS snapshot ([`check_plans`]), for the route validation page.

use super::{
    ids::{IdsSnapshot, resources},
    ids_traffic::ListedPlan,
};
use crate::shared::AppState;
use itertools::Itertools;
use log::warn;
use serde::Serialize;
use std::collections::HashMap;
use vzdv::{
    ids::{FlowSide, ResolvedFlow},
    ids_documents::resources_titled,
    routes::{
        check::{Finding, Plan, Verdict, VerdictLevel},
        rules::{RouteRules, RuleFile},
    },
    sql::Resource,
};

/// What the snapshot has for the page.
#[derive(Debug, Default)]
#[allow(dead_code)] // the page reads it
pub(super) struct RouteChecks {
    /// The flight plans of the IDS lists, the worst first, then by callsign.
    /// `None` while the feed can't be read.
    flights: Option<Vec<CheckedFlight>>,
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
    departure: String,
    arrival: String,
    /// The IDS identifiers of its ends, `None` where that isn't an IDS airport.
    dep_airport: Option<String>,
    arr_airport: Option<String>,
    route: Vec<RoutePart>,
    level: VerdictLevel,
    /// How many rules judged it.
    checked: usize,
    /// Why it could not be validated.
    reason: Option<String>,
    findings: Vec<ShownFinding>,
    /// The rules that were not applied, or set aside for an LOA.
    notes: Vec<String>,
}

/// A piece of a filed route. All of them, in order, are the whole route.
#[derive(Debug, Clone, PartialEq, Serialize)]
struct RoutePart {
    text: String,
    /// The level of the finding it is about.
    mark: Option<VerdictLevel>,
    /// The finding is one of two rules that disagree.
    conflict: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct ShownFinding {
    level: VerdictLevel,
    conflict: bool,
    reason: String,
    expected: String,
    filed: Option<String>,
    /// The document's name on the resources page.
    document: String,
    /// The document, at the finding's page.
    link: Option<String>,
    section: Option<String>,
    page: Option<u32>,
}

/// A document the rules are from.
#[derive(Debug, Clone, PartialEq)]
struct Document {
    /// The resource's name; without a resource, its title and revision.
    name: String,
    target: Option<Target>,
}

#[derive(Debug, Clone, PartialEq)]
enum Target {
    /// A file of the resources page, which opens at a page.
    File(String),
    Link(String),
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
    let flights = snapshot.plans.as_ref().map(|listed| {
        let plans: Vec<Plan> = listed
            .iter()
            .map(|listed| filed_plan(listed, &snapshot.flows))
            .collect();
        let verdicts = state.route_checker.check_all(&plans);
        let mut flights: Vec<CheckedFlight> = listed
            .iter()
            .zip(&verdicts)
            .map(|(listed, verdict)| CheckedFlight {
                typed: false,
                key: listed.key.clone(),
                callsign: listed.callsign.clone(),
                departure: listed.departure.clone(),
                arrival: listed.arrival.clone(),
                dep_airport: listed.dep_airport.clone(),
                arr_airport: listed.arr_airport.clone(),
                ..checked(verdict, &listed.route, rules, &documents)
            })
            .collect();
        flights.sort_by(|a, b| (a.level, &a.callsign, &a.key).cmp(&(b.level, &b.callsign, &b.key)));
        flights
    });
    RouteChecks { flights, documents }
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

/// Each rules file's document as the resources page has it.
fn documents(rules: &RouteRules, resources: &[Resource]) -> HashMap<String, Document> {
    let files = rules.files.iter();
    files
        .map(|file| (file.document.clone(), Document::of(file, resources)))
        .collect()
}

impl Document {
    fn of(file: &RuleFile, resources: &[Resource]) -> Self {
        let titled = resources_titled(&file.document, resources);
        let Some(resource) = titled.first() else {
            let name = [Some(&file.document), file.revision.as_ref()];
            return Self {
                name: name.into_iter().flatten().join(" - "),
                target: None,
            };
        };
        let file = resource.file_name.as_ref();
        let link = resource.link.clone().map(Target::Link);
        Self {
            name: resource.name.clone(),
            target: file
                .map(|file| Target::File(format!("/assets/{file}")))
                .or(link),
        }
    }
}

/// A verdict as the page shows it; the caller fills in the flight.
fn checked(
    verdict: &Verdict,
    route: &str,
    rules: &RouteRules,
    documents: &HashMap<String, Document>,
) -> CheckedFlight {
    let findings = verdict.findings.iter().map(|finding| {
        let document = documents.get(&finding.document);
        let link = document.and_then(|document| match document.target.as_ref()? {
            Target::File(path) => Some(match finding.page {
                Some(page) => format!("{path}#page={page}"),
                None => path.clone(),
            }),
            Target::Link(link) => Some(link.clone()),
        });
        ShownFinding {
            level: finding.level,
            conflict: finding.conflict,
            reason: finding.reason.clone(),
            expected: finding.expected.clone(),
            filed: finding.filed.clone(),
            document: document.map_or(&finding.document, |d| &d.name).clone(),
            link,
            section: finding.section.clone(),
            page: finding.page,
        }
    });
    // "D01-ZDV, 6.c.(9)"
    let place = |rule: &str| {
        let rule = rules.rule(rule)?;
        let title = &rules.file(&rule.file)?.document;
        let name = documents
            .get(title)
            .map_or(title, |document| &document.name);
        Some(
            [Some(name), rule.section.as_ref()]
                .into_iter()
                .flatten()
                .join(", "),
        )
    };
    let not_applied = verdict
        .not_applied_text()
        // said already
        .filter(|text| verdict.reason.as_ref() != Some(text));
    let set_aside = verdict.set_aside.iter().filter_map(|aside| {
        let (sop, loa) = (place(&aside.rule)?, place(&aside.by)?);
        Some(format!("Set aside: {sop}. An LOA comes first: {loa}."))
    });
    CheckedFlight {
        typed: false,
        key: String::new(),
        callsign: String::new(),
        departure: String::new(),
        arrival: String::new(),
        dep_airport: None,
        arr_airport: None,
        route: route_parts(route, &verdict.findings),
        level: verdict.level,
        checked: verdict.checked,
        reason: verdict.reason.clone(),
        findings: findings.collect(),
        notes: not_applied.into_iter().chain(set_aside).unique().collect(),
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::endpoints::ids::{
        get_snapshot,
        tests::{
            expire, feed_read, insert_facility_documents, request, response_json, roster_session,
            set_feed, state, state_where,
        },
    };
    use chrono::Utc;
    use serde_json::json;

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
        "CONNR8 CONNR J60 HEC",
        "34000",
        "I",
        "B738/L",
    ];
    const NO_RULE: Filed = [
        "TST103",
        "KDEN",
        "KCOS",
        "PIKES4 PUB",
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
    async fn the_json_of_the_ids_pages_is_as_it_was_without_verdicts() {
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
}
