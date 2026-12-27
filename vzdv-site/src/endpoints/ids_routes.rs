//! The route validation page, `/ids/routes`: every flight plan of the IDS lists
//! with what the rules in `ids_routes/` say about its route, and a form that
//! checks a route someone types.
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
        check::{Finding, Plan, Verdict, VerdictLevel},
        rules::{RouteRules, RuleFile, Status},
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
            departure: plan.departure,
            arrival: plan.arrival,
            dep_airport,
            arr_airport,
            ..checked(&verdict, &plan.route, checker.rules(), documents)
        }
    }
}

/// What the page's list shows, for the page and its refresh.
fn list(snapshot: &IdsSnapshot) -> Value {
    let flights = &snapshot.routes.flights;
    context! {
        flights,
        counts => flights.as_deref().map(Counts::of),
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
        user_info, flashed_messages, airport, form, problems, typed, presets, presets_json,
        towered_json => serde_json::to_string(&towered).unwrap_or_default(),
        rules => RulesLoaded::of(state.route_checker.rules()),
        list => list(&snapshot),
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
        .call_macro("refresh", &[list(&snapshot)])?;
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
        "CONNR8 WERNR ZAKRY CHESZ TYEGR CHOWW4",
        "34000",
        "I",
        "B738/L",
    ];
    const NO_RULE: Filed = [
        "TST103",
        "KCOS",
        "KLAS",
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

    /// The cells from the level on: what the check says.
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
            "data-field=\"departure\" class=\"text-nowrap\">KDEN</td>",
            "data-field=\"arrival\" class=\"text-nowrap\">KLAS</td>",
            "class=\"font-monospace\"><mark class=\"ids-rv-mark\" data-level=\"invalid\">DVC</mark> <mark class=\"ids-rv-mark\" data-level=\"invalid\">J60</mark> <mark class=\"ids-rv-mark\" data-level=\"invalid\">HEC</mark></td>",
            "aria-hidden=\"true\"></i> Invalid</span>",
            "<div>A jet that leaves the Denver terminal area starts on a published SID; only a route over CYS, RAP or PUB may go there direct.</div>",
            "Expected:</span> <span class=\"ids-rv-expected\">",
            "Filed:</span> <span class=\"ids-rv-expected\">DVC first</span>",
            "page 3</div>",
        ] {
            assert!(row.contains(part), "{part}\n{row}");
        }
        // the document by its name on the resources page, open at the page
        let link = "<a href=\"/assets/865e1fee-21b2-4fc4-855b-455056bcae93_ZDV-D01 LOA (1).pdf#page=3\" target=\"_blank\" rel=\"noopener\">D01-ZDV</a><div class=\"text-body-secondary\">6.c.(1), with (b) to (d), page 3</div>";
        assert!(row.replace("&#x2f;", "/").contains(link), "{row}");

        let of = |callsign: &str| {
            let at = |block: &&str| block.contains(&format!("data-key=\"{callsign}\""));
            verdict_cells(blocks.iter().copied().find(at).unwrap())
        };
        let checked = of("TST102");
        assert!(
            checked.contains("Checked against 4 rules</span>"),
            "{checked}"
        );
        assert!(checked.contains("No rule broken."), "{checked}");
        for (callsign, reason) in [
            ("TST103", "No confirmed rule covers KCOS to KLAS."),
            ("TST104", "This is a VFR flight plan."),
            ("TST105", "The filed route is empty."),
        ] {
            let cells = of(callsign);
            assert!(cells.contains("</i> Could not validate</span>"), "{cells}");
            assert!(
                cells.contains(&format!("colspan=\"2\">{reason}</td>")),
                "{cells}"
            );
        }
        let order: Vec<&str> = blocks[1..].iter().map(|block| &block[11..17]).collect();
        assert_eq!(order, ["TST101", "TST102", "TST103", "TST104", "TST105"]);

        assert!(html.contains("<span data-count=\"all\">5</span> <span data-count-noun>flight plans</span> <span data-count-where>on the IDS lists</span>: <strong><span data-count=\"invalid\">1</span></strong> Invalid, <strong><span data-count=\"warning\">0</span></strong> Warning, <strong><span data-count=\"preferred_route\">0</span></strong> Preferred route, <strong><span data-count=\"checked\">1</span></strong> Checked, <strong><span data-count=\"could_not_validate\">3</span></strong> Could not validate."), "{html}");
        assert!(html.contains("Checked against 55 confirmed rules from 11 documents. A flight plan without a finding has broken none of these rules; other rules may still apply to it."), "{html}");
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
            cells.contains("<td class=\"ids-rv-doc\">ZDV preferred routes</td>"),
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
        for (block, more) in blocks(&html)[1..].iter().zip([
            "<span class=\"ids-rv-expected\">9,000 ft</span>",
            "An LOA comes first: D01-ZDV, 6.c.(9).",
        ]) {
            let cells = verdict_cells(block);
            assert!(cells.contains("Checked against 1 rule</span>"), "{cells}");
            assert!(cells.contains("No rule broken."), "{cells}");
            assert!(cells.contains(more), "{cells}");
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
        assert_eq!(verdict_cells(typed).trim(), verdict_cells(flight).trim());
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
        // with that airport
        let button = "SOPs and LOAs</span></button> <a id=\"ids-routes-button\" class=\"btn btn-sm btn-outline-secondary\" href=\"/ids/routes\">Route validation</a> </div>";
        let (_, html) = page(&state, &session, "/ids").await;
        assert_eq!(html.matches(button).count(), 1, "{html}");
        assert_eq!(html.matches("href=\"/ids/routes").count(), 1);
        for airport in ["KDEN", "KGXY"] {
            let link = format!(
                "<a class=\"ids-plans-routes small ms-auto mb-1\" href=\"/ids/routes?airport={airport}\">Route validation</a> <div class=\"ids-plans-legend"
            );
            let (_, html) = page(&state, &session, &format!("/ids/{airport}")).await;
            assert_eq!(html.matches(&link).count(), 1, "{airport}");
            assert_eq!(html.matches("href=\"/ids/routes").count(), 1);
        }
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
        assert!(html.contains("<div class=\"alert alert-warning\" role=\"alert\"><strong>No rules loaded.</strong> No route can be checked, so every flight plan reads “Could not validate”. The site's log names the file and the error.</div>"), "{html}");
        assert!(html.contains("<div id=\"ids-rv-page\" data-rules=\"false\">"));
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
                confirmed: 55,
                documents: 11,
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

    /// Two rules that disagree, an Info finding, and rules set aside or not applied, as the page
    /// shows them. No shipped rules disagree.
    #[tokio::test]
    async fn conflicts_info_and_the_rules_that_did_not_judge_are_shown() {
        use vzdv::routes::check::{NotApplied, SetAside};
        let state = state().await;
        let rules = state.route_checker.rules();
        let (sop, loa) = ("den-atct/2-1-2-a-1/west", "d01-zdv/6-c-9");
        let finding = |rule: &str, level, marks: &[(usize, usize)], conflict| Finding {
            short: None,
            level,
            reason: format!("The reason of {rule}."),
            expected: "CONNR# first".to_string(),
            filed: Some("DVC first".to_string()),
            marks: marks.iter().map(|&(from, to)| from..to).collect(),
            rule: rule.to_string(),
            document: rules
                .file(&rules.rule(rule).unwrap().file)
                .unwrap()
                .document
                .clone(),
            revision: None,
            section: rules.rule(rule).unwrap().section.clone(),
            page: rules.rule(rule).unwrap().page,
            conflict,
        };
        let verdict = Verdict {
            suggestion: None,
            no_suggestion: None,
            level: VerdictLevel::CouldNotValidate,
            checked: 0,
            findings: vec![
                finding(sop, VerdictLevel::Invalid, &[(0, 3), (8, 11)], true),
                finding(loa, VerdictLevel::Warning, &[(0, 3)], true),
                finding(sop, VerdictLevel::Info, &[], false),
            ],
            set_aside: vec![SetAside {
                rule: sop.to_string(),
                by: loa.to_string(),
            }],
            not_applied: vec![NotApplied {
                rule: sop.to_string(),
                reason: "no aircraft type filed".to_string(),
            }],
            reason: Some("Two rules disagree.".to_string()),
            rules_version: rules.version.clone(),
        };
        // one document is a link, the other no resource
        let resource = Resource {
            name: "DEN ATCT - 7110.1G".to_string(),
            link: Some("https://example.com/den".to_string()),
            ..Default::default()
        };
        let documents = documents(rules, &[resource]);
        let shown = checked(&verdict, "DVC J60 HEC", rules, &documents);
        let part = |text: &str, mark: Option<VerdictLevel>| RoutePart {
            text: text.to_string(),
            mark,
            conflict: mark.is_some(),
        };
        // the names two findings are about marked once, for the worse one
        assert_eq!(
            shown.route,
            [
                part("DVC", Some(VerdictLevel::Invalid)),
                part(" J60 ", None),
                part("HEC", Some(VerdictLevel::Invalid)),
            ]
        );
        assert_eq!(
            shown.notes,
            [
                "1 rule not applied: no aircraft type filed.",
                "Set aside: DEN ATCT - 7110.1G, 2-1-2.a.(1); Appendix 2, Tables 1 to 5. An LOA comes first: D01-ZDV, 6.c.(9).",
            ]
        );
        let links = shown.findings.iter().map(|finding| finding.link.as_deref());
        let den = Some("https://example.com/den");
        assert_eq!(links.collect::<Vec<_>>(), [den, None, den]);
        let html = state
            .templates
            .get_template("ids/_routes.jinja")
            .unwrap()
            .eval_to_state(context! {})
            .unwrap()
            .call_macro("rows", &[Value::from_serialize(&shown)])
            .unwrap();
        let html = squeezed(&html);
        assert_eq!(html.matches("<tr").count(), 5, "{html}");
        assert_eq!(html.matches("rowspan=\"5\"").count(), 4, "{html}");
        assert_eq!(
            html.matches("</i> Rules disagree</span>").count(),
            2,
            "{html}"
        );
        assert_eq!(html.matches("</i> Info</span>").count(), 1, "{html}");
        assert_eq!(html.matches("data-level=\"conflict\"").count(), 2, "{html}");
        assert!(
            html.contains("colspan=\"2\">Two rules disagree.</td>"),
            "{html}"
        );
        assert!(!html.contains("Invalid"), "{html}");
    }
}
