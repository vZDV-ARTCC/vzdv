//! Tests of the checker: on the fixtures in `testdata/routes/` (copies of a few
//! real rules, and some made up; none is in force), and on the shipped rules.

use super::{
    aircraft::{AircraftTypes, DEFAULT_AIRCRAFT_TYPES_FILE_NAME},
    check::{Checker, Finding, NotApplied, Plan, SetAside, Verdict, VerdictLevel},
    conflict::{Disagreement, DisagreementKind, contradict, disagreements},
    navdata::{DEFAULT_NAVDATA_FILE_NAME, NavData},
    parse::parse_route,
    procedures::{DEFAULT_PROCEDURES_FILE_NAME, Procedures},
    rules::{
        At, Condition, DEFAULT_IDS_ROUTES_DIR_NAME, Effect, Name, Requirement, RouteRules, Status,
        read_rule_files,
    },
};
use crate::{
    config::ConfigIDS,
    ids_documents::{DEFAULT_IDS_DOCUMENTS_FILE_NAME, IdsDocuments},
};
use itertools::Itertools;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex, OnceLock},
    time::Instant,
};

const FIXTURES: &str = "testdata/routes";

pub(super) fn ids() -> ConfigIDS {
    ConfigIDS::load_from_disk(Path::new("../ids.json")).unwrap()
}

pub(super) fn aircraft() -> Option<AircraftTypes> {
    let path = Path::new("..").join(DEFAULT_AIRCRAFT_TYPES_FILE_NAME);
    AircraftTypes::load_from_disk(&path).unwrap()
}

pub(super) fn procedures() -> Option<Procedures> {
    let path = Path::new("..").join(DEFAULT_PROCEDURES_FILE_NAME);
    Procedures::load_from_disk(&path).unwrap()
}

pub(super) fn navdata() -> Option<Arc<NavData>> {
    static NAVDATA: OnceLock<Option<Arc<NavData>>> = OnceLock::new();
    let load = || {
        let path = Path::new("..").join(DEFAULT_NAVDATA_FILE_NAME);
        NavData::load_from_disk(&path).unwrap().map(Arc::new)
    };
    NAVDATA.get_or_init(load).clone()
}

/// The files' rules, whatever their documents are called.
pub(super) fn rules_of(files: &[(String, String)]) -> RouteRules {
    let titles = files.iter().filter_map(|(_, text)| {
        let file: Value = serde_json::from_str(text).ok()?;
        Some(file["document"].as_str()?.to_string())
    });
    let documents = IdsDocuments(BTreeMap::from([("KDEN".to_string(), titles.collect())]));
    RouteRules::load(files, &ids(), &documents)
}

pub(super) fn checker_of(files: &[(String, String)]) -> Checker {
    Checker::new(rules_of(files), aircraft(), procedures(), &ids())
}

pub(super) fn fixture_files() -> Vec<(String, String)> {
    let (files, problems) = read_rule_files(Path::new(FIXTURES));
    assert_eq!(problems, []);
    files
}

pub(super) fn fixtures() -> Checker {
    let checker = checker_of(&fixture_files());
    assert_eq!(checker.rules().problems, []);
    checker
}

pub(super) fn shipped() -> Checker {
    let documents = Path::new("..").join(DEFAULT_IDS_DOCUMENTS_FILE_NAME);
    let documents = IdsDocuments::load_from_disk(&documents).unwrap().unwrap();
    let dir = Path::new("..").join(DEFAULT_IDS_ROUTES_DIR_NAME);
    let rules = RouteRules::load_from_dir(&dir, &ids(), &documents);
    assert_eq!(rules.problems, []);
    Checker::new(rules, aircraft(), procedures(), &ids()).with_navdata(navdata())
}

/// An IFR plan: "KDEN KLAS", "B738/L", and its route.
pub(super) fn plan(legs: &str, aircraft: &str, route: &str) -> Plan {
    let (departure, arrival) = legs.split_once(' ').unwrap();
    let (aircraft_type, suffix) = aircraft.split_once('/').unwrap_or((aircraft, ""));
    Plan {
        departure: departure.to_string(),
        arrival: arrival.to_string(),
        route: route.to_string(),
        altitude: "340".to_string(),
        flight_rules: "IFR".to_string(),
        aircraft_type: aircraft_type.to_string(),
        equipment_suffix: suffix.to_string(),
        ..Default::default()
    }
}

const WEST: &str = "den-atct/2-1-2-a-1/west";
const NORTH_FLOW: &str = "den-atct/2-1-3-a-1/north";
const LONGZ: &str = "d01-zdv/6-b-2/longz";
const DEPARTURES: &str = "d01-zdv/6-c-1";
const RAMMS: &str = "d01-zdv/att-4/longz/kden-a-non-rnav";
const KBKF_LOA: &str = "d01-zdv/att-4/sskii/kbkf-a";
const KBKF_SOP: &str = "zdv-7110-65/5-3-5-b/kbkf";
const KFNL_LOA: &str = "satellite-d01/8-f-2/props";
const KFNL_SOP: &str = "fnl-atct/4-2-a";
const KASE: &str = "preferred/kden-kase";
const KSLC: &str = "made-up-altitude/kslc";
const KCOS_ONE: &str = "made-up-loa-one/kcos";
const KCOS_TWO: &str = "made-up-loa-two/kcos";

/// The findings' rules and levels, in order.
fn found(verdict: &Verdict) -> Vec<(&str, VerdictLevel)> {
    let findings = verdict.findings.iter();
    findings.map(|f| (f.rule.as_str(), f.level)).collect()
}

fn finding<'a>(verdict: &'a Verdict, rule: &str) -> &'a Finding {
    let mut findings = verdict.findings.iter();
    findings
        .find(|finding| finding.rule == rule)
        .unwrap_or_else(|| panic!("no finding of {rule}: {verdict:#?}"))
}

fn not_applied<'a>(verdict: &'a Verdict, rule: &str) -> Option<&'a str> {
    let mut listed = verdict.not_applied.iter();
    listed
        .find(|listed| listed.rule == rule)
        .map(|listed| listed.reason.as_str())
}

#[track_caller]
fn assert_checked(verdict: &Verdict, rules: usize) {
    assert_eq!(verdict.level, VerdictLevel::Checked, "{verdict:#?}");
    assert_eq!(verdict.checked, rules, "{verdict:#?}");
    assert_eq!(verdict.reason, None);
}

#[track_caller]
fn assert_not_validated(verdict: &Verdict, reason: &str) {
    assert_eq!(
        verdict.level,
        VerdictLevel::CouldNotValidate,
        "{verdict:#?}"
    );
    assert_eq!(verdict.reason.as_deref(), Some(reason));
}

// Each rule on its own.

#[test]
fn a_broken_required_rule_is_invalid_with_every_field_of_its_finding() {
    let checker = fixtures();
    let met = plan("KDEN KLAS", "B738/L", "CONNR8 WERNR ZAKRY CHOWW4");
    let verdict = checker.check_once(&met);
    assert_checked(&verdict, 2);
    assert_eq!(verdict.findings, []);
    assert_eq!(verdict.rules_version, checker.version());

    let broken = plan("KDEN KLAS", "B738/L", "ROCKI7 EKR J60 HEC");
    let verdict = checker.check_once(&broken);
    assert_eq!(verdict.level, VerdictLevel::Invalid);
    assert_eq!(verdict.reason, None);
    assert_eq!(verdict.checked, 2);
    assert_eq!(
        verdict.findings,
        [Finding {
            short: Some("West RNAV SID required".to_string()),
            level: VerdictLevel::Invalid,
            reason:
                "An RNAV-capable jet leaving Denver to the west is cleared on a West RNAV departure."
                    .to_string(),
            expected: "BAYLR#, CONNR#, COORZ# or ZIMMR# first".to_string(),
            filed: Some("ROCKI7 first".to_string()),
            marks: std::iter::once(0..6).collect(),
            instead_ft: Vec::new(),
            rule: WEST.to_string(),
            document: "DEN ATCT (test fixture)".to_string(),
            revision: Some("7110.1G".to_string()),
            section: Some("2-1-2.a.(1)".to_string()),
            page: Some(23),
            conflict: false,
        }]
    );
}

#[test]
fn an_arrival_rule_looks_at_the_routes_end() {
    let checker = fixtures();
    let met = plan("KSEA KDEN", "B738/L", "HAROB6 FEPOT J54 KURSE CHE LONGZ4");
    assert_checked(&checker.check_once(&met), 1);
    let broken = plan("KSEA KDEN", "B738/L", "HAROB6 FEPOT J54 KURSE CYS RAMMS8");
    let verdict = checker.check_once(&broken);
    assert_eq!(found(&verdict), [(LONGZ, VerdictLevel::Invalid)]);
    let finding = finding(&verdict, LONGZ);
    assert_eq!(finding.expected, "FLATI# or LONGZ# last");
    assert_eq!(finding.filed.as_deref(), Some("RAMMS8 last"));
}

#[test]
fn a_departure_rule_is_met_by_any_of_its_sids_in_any_revision() {
    let checker = fixtures();
    for route in ["ROCKI7 EKR", "ROCKI1 EKR", "BAYLR6.TEHRU EKR", "CHUWY1 X"] {
        assert_checked(&checker.check_once(&plan("KDEN KLAS", "C172/U", route)), 1);
    }
    // the fix isn't the SID
    let verdict = checker.check_once(&plan("KDEN KLAS", "C172/U", "CONNR DBL"));
    assert_eq!(found(&verdict), [(DEPARTURES, VerdictLevel::Invalid)]);
    let filed = finding(&verdict, DEPARTURES).filed.as_deref();
    assert_eq!(filed, Some("CONNR first"));
}

#[test]
fn a_broken_advised_rule_is_a_warning_and_a_preferred_one_a_preferred_route() {
    let checker = fixtures();
    let mut high = plan("KDEN KSLC", "B738/L", "ZIMMR4 CHNGY EKR RACER JAZZZ1");
    assert_checked(&checker.check_once(&high), 3);
    high.altitude = "380".to_string();
    let verdict = checker.check_once(&high);
    assert_eq!(verdict.level, VerdictLevel::Warning);
    assert_eq!(found(&verdict), [(KSLC, VerdictLevel::Warning)]);
    assert_eq!(finding(&verdict, KSLC).expected, "At or below FL340");
    assert_eq!(finding(&verdict, KSLC).filed.as_deref(), Some("FL380"));

    let preferred = plan("KDEN KASE", "B738/L", "CONNR8 CONNR MMARY MMARY1");
    assert_checked(&checker.check_once(&preferred), 3);
    let other = plan("KDEN KASE", "B738/L", "CONNR8 DBL");
    let verdict = checker.check_once(&other);
    assert_eq!(verdict.level, VerdictLevel::PreferredRoute);
    assert_eq!(found(&verdict), [(KASE, VerdictLevel::PreferredRoute)]);
    let finding = finding(&verdict, KASE);
    assert_eq!(finding.expected, "CONNR# CONNR MMARY MMARY#");
    assert_eq!(finding.filed.as_deref(), Some("CONNR8 DBL"));
    assert_eq!((&finding.section, finding.page), (&None, None));
}

#[test]
fn an_expect_rule_gives_information_and_leaves_the_level_alone() {
    let checker = fixtures();
    // no other rule covers it
    let ramms = plan("KSEA KDEN", "B738/W", "HAROB6 FEPOT J54 CYS RAMMS8");
    let verdict = checker.check_once(&ramms);
    assert_not_validated(&verdict, "No confirmed rule covers KSEA to KDEN.");
    assert_eq!(found(&verdict), [(RAMMS, VerdictLevel::Info)]);
    let expected = &finding(&verdict, RAMMS).expected;
    assert_eq!(expected, "17,000 ft, 250 kt or less, entering the TRACON");
    assert_eq!(finding(&verdict, RAMMS).filed, None);

    // beside a rule that is met, and one that is broken
    let mut north = plan("KDEN KBIL", "B738/L", "DDRTH5 LAR");
    north.departure_flow = "SOUTH ALL".to_string();
    let verdict = checker.check_once(&north);
    assert_checked(&verdict, 1);
    assert_eq!(found(&verdict), [(NORTH_FLOW, VerdictLevel::Info)]);
    let expected = &finding(&verdict, NORTH_FLOW).expected;
    assert_eq!(expected, "10,000 ft instead of climb via SID");
    north.route = "DVC DDRTH5".to_string();
    let verdict = checker.check_once(&north);
    assert_eq!(verdict.level, VerdictLevel::Invalid);
    // the first two names: DVC is a west gate, DDRTH5 a north SID (but not first,
    // so it is no SID whose runway the flow could give)
    let levels: Vec<_> = verdict.findings.iter().map(|f| f.level).collect();
    assert_eq!(levels, [VerdictLevel::Invalid; 2]);
}

#[test]
fn a_flow_rule_asks_for_the_runway_of_the_flights_own_sid() {
    let checker = fixtures();
    let mut north = plan("KDEN KBIL", "B738/L", "DDRTH5 LAR");
    let mut with = |flow: &str, route: &str| {
        north.departure_flow = flow.to_string();
        north.route = route.to_string();
        let verdict = checker.check_once(&north);
        let is_for = verdict.findings.iter().any(|f| f.rule == NORTH_FLOW);
        (
            is_for,
            not_applied(&verdict, NORTH_FLOW).map(str::to_string),
        )
    };
    assert_eq!(with("SOUTH ALL", "DDRTH5 LAR"), (true, None));
    // from runway 25 and 8 in this one, though 17L is in use
    assert_eq!(with("SOUTH CALM", "DDRTH5 LAR"), (false, None));
    assert_eq!(with("SOUTH CALM", "CHUWY1 BFF"), (false, None));
    let unknown = |reason: &str| (false, Some(reason.to_string()));
    assert_eq!(with("", "DDRTH5 LAR"), unknown("no flow is known for KDEN"));
    assert_eq!(
        with("NEW", "DDRTH5 LAR"),
        unknown("no flow is known for KDEN")
    );
}

#[test]
fn an_arrival_flow_gives_a_star_its_runway_by_its_name_or_its_gates() {
    let rule = json!({
        "id": "x/1", "applies": {"flow": {"arr_runway": ["35R"]}},
        "expect": {"speed": "slow"}, "level": "info", "reason": "A test.",
        "section": "1", "page": 1, "status": "confirmed",
        "confirmed": {"by": "test", "on": "2026-12-21", "story": "test"},
    });
    let checker = checker_of(&[file("x", "LOA", &[rule])]);
    let mut arrival = plan("KSEA KDEN", "B738/L", "");
    let mut is_for = |icao: &str, flow: &str, route: &str| {
        arrival.arrival = icao.to_string();
        arrival.arrival_flow = flow.to_string();
        arrival.route = route.to_string();
        let verdict = checker.check_once(&arrival);
        match verdict.not_applied.as_slice() {
            [unknown] => Err(unknown.reason.clone()),
            _ => Ok(!verdict.findings.is_empty()),
        }
    };
    // 35R has the gates NE and SE, and the STAR TBARR of the gate SW
    assert_eq!(is_for("KDEN", "NORTH CALM", "DVC AALLE4"), Ok(true));
    assert_eq!(is_for("KDEN", "NORTH CALM", "DVC TBARR3"), Ok(true));
    assert_eq!(is_for("KDEN", "NORTH CALM", "DVC SSKII4"), Ok(false));
    for (icao, flow, route, reason) in [
        ("KDEN", "", "DVC AALLE4", "no flow is known for KDEN"),
        ("KASE", "NORTH", "DVC AALLE4", "no flow is known for KASE"),
        ("KDEN", "NORTH CALM", "DVC HBU", "the route has no STAR"),
        (
            "KDEN",
            "NORTH CALM",
            "DVC ANAAY3",
            "the flow NORTH CALM of KDEN has no ANAAY",
        ),
        // a flow with variants has no runways of its own
        (
            "KDEN",
            "SOUTH EAST",
            "DVC AALLE4",
            "the flow SOUTH EAST of KDEN has no AALLE",
        ),
    ] {
        assert_eq!(is_for(icao, flow, route), Err(reason.to_string()));
    }
}

/// Each condition, asked of a rule that has only it: yes, no, or why not.
#[test]
fn each_condition_holds_does_not_or_cannot_be_told() {
    let answer = |applies: Value, change: &dyn Fn(&mut Plan)| {
        let rule = json!({
            "id": "x/1", "applies": applies, "expect": {"speed": "slow"}, "level": "info",
            "reason": "A test.", "short": "A test", "section": "1", "page": 1, "status": "confirmed",
            "confirmed": {"by": "test", "on": "2026-12-21", "story": "test"},
        });
        let groups = json!({"or": {"any": [{"tas_over": 200}, {"type": ["C172"]}]}});
        let checker = checker_of(&[file_with("x", "LOA", &[rule], json!({"groups": groups}))]);
        let mut filed = plan("KDEN KLAS", "B738/L", "CONNR8 DBL J60 HEC CHOWW4");
        filed.true_airspeed = "450".to_string();
        change(&mut filed);
        let verdict = checker.check_once(&filed);
        match verdict.not_applied.as_slice() {
            [unknown] => Err(unknown.reason.clone()),
            _ => Ok(!verdict.findings.is_empty()),
        }
    };
    let as_is = |_: &mut Plan| {};
    for (applies, expected) in [
        (json!({}), true),
        (json!({"departure": ["KASE", "KDEN"]}), true),
        (json!({"departure": ["KASE"]}), false),
        (json!({"departure_not": ["KASE"]}), true),
        (json!({"departure_not": ["KDEN"]}), false),
        (json!({"arrival": ["KLAS"]}), true),
        (json!({"arrival_not": ["KLAS"]}), false),
        // two names from either end; a procedure also under its plain name
        (json!({"first_names_in": ["CONNR"]}), true),
        (json!({"first_names_in": ["CONNR#"]}), true),
        (json!({"first_names_in": ["DBL"]}), true),
        (json!({"first_names_in": ["J60"]}), false),
        // only the fixes among them
        (json!({"first_fixes_not_in": ["CONNR"]}), true),
        (json!({"first_fixes_not_in": ["CONNR", "DBL"]}), false),
        (json!({"first_fixes_not_in": ["J60", "HEC"]}), true),
        (json!({"last_names_in": ["HEC"]}), true),
        (json!({"last_names_in": ["CHOWW"]}), true),
        (json!({"last_names_in": ["J60"]}), false),
        (json!({"engine": ["jet"]}), true),
        (json!({"engine": ["piston", "turboprop"]}), false),
        (json!({"type": ["B738"]}), true),
        (json!({"type_not": ["B738"]}), false),
        (json!({"tas_over": 449}), true),
        (json!({"tas_over": 450}), false),
        (json!({"tas_max": 450}), true),
        (json!({"tas_max": 449}), false),
        (json!({"filed_at_or_above_ft": 34000}), true),
        (json!({"filed_at_or_above_ft": 34001}), false),
        (json!({"filed_at_or_below_ft": 34000}), true),
        (json!({"filed_at_or_below_ft": 33999}), false),
        (json!({"rnav": true}), true),
        (json!({"rnav": false}), false),
        (json!({"sid": true}), true),
        (json!({"sid": false}), false),
        (json!({"group": "or"}), true),
        (json!({"rnav": true, "engine": ["piston"]}), false),
    ] {
        assert_eq!(answer(applies.clone(), &as_is), Ok(expected), "{applies}");
    }
    // a filed fix isn't the procedure of its name
    let fix = |plan: &mut Plan| plan.route = "CONNR DBL".to_string();
    assert_eq!(
        answer(json!({"first_names_in": ["CONNR#"]}), &fix),
        Ok(false)
    );
    assert_eq!(answer(json!({"first_names_in": ["CONNR"]}), &fix), Ok(true));
    assert_eq!(
        answer(json!({"first_fixes_not_in": ["CONNR"]}), &fix),
        Ok(false)
    );
    assert_eq!(answer(json!({"sid": false}), &fix), Ok(true));
    // a STAR is none, nor is a procedure in mid-route
    let star = |plan: &mut Plan| plan.route = "DBL BAYLR6 HBU CHOWW4".to_string();
    assert_eq!(answer(json!({"sid": false}), &star), Ok(true));
    // the SID of a route changed in the air may be behind it
    let in_flight = |plan: &mut Plan| plan.route = "HBU245009 HEC CHOWW4".to_string();
    for sid in [true, false] {
        assert_eq!(
            answer(json!({"sid": sid}), &in_flight),
            Err(super::check::NO_START.to_string())
        );
    }
    // an FAA code is the same airport
    let faa = |plan: &mut Plan| plan.departure = "den".to_string();
    assert_eq!(answer(json!({"departure": ["KDEN"]}), &faa), Ok(true));

    let bare = |plan: &mut Plan| {
        *plan = Plan {
            route: plan.route.clone(),
            flight_rules: plan.flight_rules.clone(),
            ..Default::default()
        }
    };
    for (applies, reason) in [
        (json!({"departure_not": ["KDEN"]}), "no departure filed"),
        (json!({"arrival": ["KLAS"]}), "no arrival filed"),
        (json!({"engine": ["jet"]}), "no aircraft type filed"),
        (json!({"type_not": ["B738"]}), "no aircraft type filed"),
        (json!({"tas_max": 210}), "no filed true airspeed"),
        (json!({"rnav": false}), "no equipment filed"),
        (json!({"filed_at_or_above_ft": 1}), "no altitude filed"),
        (json!({"filed_at_or_below_ft": 1}), "no altitude filed"),
        // the first unknown one
        (json!({"group": "or"}), "no filed true airspeed"),
        (
            json!({"rnav": true, "engine": ["jet"]}),
            "no aircraft type filed",
        ),
    ] {
        assert_eq!(answer(applies, &bare), Err(reason.to_string()));
    }
    let block = |plan: &mut Plan| plan.altitude = "340B360".to_string();
    assert_eq!(
        answer(json!({"filed_at_or_above_ft": 24000}), &block),
        Err("the filed altitude 340B360 is not a clear one".to_string())
    );
    // one that doesn't hold settles it, whatever can't be told
    let slow = |plan: &mut Plan| plan.equipment_suffix = "H".to_string();
    assert_eq!(
        answer(json!({"rnav": true, "tas_max": 210}), &slow),
        Ok(false)
    );
    // one set of the group that holds does too; a speed of 0 is none
    let c172 = |plan: &mut Plan| {
        plan.aircraft_type = "C172".to_string();
        plan.true_airspeed = "0".to_string();
    };
    assert_eq!(answer(json!({"group": "or"}), &c172), Ok(true));
    let no_speed = |plan: &mut Plan| plan.true_airspeed = "0".to_string();
    assert_eq!(
        answer(json!({"group": "or"}), &no_speed),
        Err("no filed true airspeed".to_string())
    );
}

#[test]
fn a_route_is_compared_name_by_name_at_each_place() {
    let is_met = |at: &str, one_of: Value, route: &str| {
        let rule = confirmed("x/1", json!({"route": {"at": at, "one_of": one_of}}));
        let checker = checker_of(&[file("x", "LOA", &[rule])]);
        let verdict = checker.check_once(&plan("KDEN KLAS", "B738/L", route));
        let shown = verdict.findings.first();
        let shown = shown.map(|f| format!("{} / {}", f.expected, f.filed.as_deref().unwrap()));
        assert_eq!(shown.is_none(), verdict.level == VerdictLevel::Checked);
        shown
    };
    let two = json!([["CONNR#", "DBL"], ["J60"]]);
    for (at, one_of, route, shown) in [
        ("start", &two, "CONNR8 DBL HEC", None),
        ("start", &two, "J60 HEC", None),
        // an unknown word is no name
        ("start", &two, "HUO51 CONNR8 X DBL HEC", None),
        (
            "start",
            &two,
            "CONNR8 HEC DBL",
            Some("CONNR# DBL or J60 first / CONNR8 HEC first"),
        ),
        (
            "start",
            &two,
            "CONNR8",
            Some("CONNR# DBL or J60 first / CONNR8 first"),
        ),
        ("end", &two, "HEC CONNR8 DBL", None),
        (
            "end",
            &two,
            "CONNR8 DBL HEC",
            Some("CONNR# DBL or J60 last / DBL HEC last"),
        ),
        ("anywhere", &two, "HEC CONNR8 DBL HBU", None),
        (
            "anywhere",
            &two,
            "CONNR8 HEC DBL",
            Some("CONNR# DBL or J60 in the route / CONNR8 HEC DBL"),
        ),
        ("whole", &two, "CONNR8 DBL", None),
        (
            "whole",
            &two,
            "CONNR8 DBL HEC",
            Some("CONNR# DBL or J60 / CONNR8 DBL HEC"),
        ),
    ] {
        let found = is_met(at, one_of.clone(), route);
        assert_eq!(found.as_deref(), shown, "{at} {route}");
    }
    // a direct flight, however it is filed, meets `DCT` and nothing else
    let direct = json!([["DCT"], ["J60"]]);
    for at in ["start", "end", "anywhere", "whole"] {
        for route in [
            "DCT",
            "dct",
            "KDEN DCT KLAS",
            "N0450F350 DCT",
            "KLAS",
            // the navaid at the arrival
            "LAS",
            "DCT LAS",
        ] {
            assert_eq!(is_met(at, direct.clone(), route), None, "{at} {route}");
            assert!(is_met(at, two.clone(), route).is_some(), "{at} {route}");
        }
        for route in ["DVC", "DCT DVC DCT", "CONNR8", "HEC LAS"] {
            assert!(is_met(at, direct.clone(), route).is_some(), "{at} {route}");
        }
    }
    assert_eq!(
        is_met("end", two, "DCT").unwrap(),
        "CONNR# DBL or J60 last / DCT"
    );
    assert_eq!(
        is_met("whole", direct, "DVC HEC").unwrap(),
        "DCT or J60 / DVC HEC"
    );
}

#[test]
fn a_route_finding_marks_the_names_it_is_about() {
    let marked = |at: &str, one_of: Value, route: &str| {
        let rule = confirmed("x/1", json!({"route": {"at": at, "one_of": one_of}}));
        let own = json!({"procedures": ["MMARY", "CHOWW", "RKSTR", "TORGY", "SHAIN", "ENCEE"]});
        let checker = checker_of(&[file_with("x", "LOA", &[rule], own)]);
        let verdict = checker.check_once(&plan("KDEN KASE", "B738/L", route));
        let finding = finding(&verdict, "x/1");
        let marks = finding.marks.iter();
        let marks = marks.map(|place| &route[place.clone()]).join(" ");
        (marks, finding.filed.clone().unwrap_or_default())
    };
    for (at, route, marks) in [
        ("start", "DCT DVC DCT GUP", "DVC"),
        ("start", "DVC/N0450F350 GUP", "DVC"),
        ("start", "KDEN ééŉ 12345 dvc GUP", "dvc"),
        ("start", "ROCKI7.EKR GUP", "ROCKI7"),
        ("end", "DVC HBU/N0450F350 DCT KASE", "HBU"),
        ("end", "DVC TEHRU.ANAAY3", "ANAAY3"),
        ("anywhere", "DVC HBU", ""),
    ] {
        let one_of = match at {
            "end" => json!([["DBL", "LONGZ#"], ["FLATI#"]]),
            _ => json!([["CONNR#", "DBL"], ["BAYLR#"]]),
        };
        assert_eq!(marked(at, one_of, route).0, marks, "{at} {route}");
    }

    // the end's as many last names as the closest sequence has
    let end = json!([
        ["TYEGR", "CHOWW#"],
        ["SQIRE", "RKSTR#"],
        ["J114", "FSD", "SSWAN", "TORGY#"]
    ]);
    for (route, marks) in [
        ("CONNR8 CHESZ GGAPP CHOWW4", "GGAPP"),
        ("CONNR8 CHESZ GGAPP DCT CHOWW4 KASE", "GGAPP"),
        ("CONNR8 GGAPP RKSTR4", "GGAPP"),
        // the STAR itself is wrong, or missing
        ("CONNR8 CHESZ TYEGR ANAAY3", "ANAAY3"),
        ("CONNR8 CHESZ TYEGR", "TYEGR"),
        ("CONNR8 J114 SSWAN TORGY4", "J114"),
        ("CONNR8 CHUWY TECUD SSWAN TORGY4", "CHUWY TECUD"),
        // nothing in common: the shortest one's
        ("CONNR8 HBU HEC ANAAY3", "HEC ANAAY3"),
        // names are only missing
        ("SSWAN TORGY4", "SSWAN"),
        ("CHOWW4 KASE", "CHOWW4"),
        // of a route changed in flight only what is ahead
        ("BCE045020 GGAPP CHOWW4", "GGAPP"),
        ("BCE045020 ANAAY3", "ANAAY3"),
    ] {
        assert_eq!(marked("end", end.clone(), route).0, marks, "{route}");
    }

    // never the STAR's own fix, which is no name of its own in what was filed
    let shain = json!([["IRK", "SHAIN#"]]);
    let encee = json!([["HANKI", "ENCEE", "ENCEE#"]]);
    for (one_of, route, marks, filed) in [
        (
            &shain,
            "CONNR8 IRK WYNDE SHAIN SHAIN2",
            "WYNDE",
            "WYNDE SHAIN SHAIN2 last",
        ),
        (
            &shain,
            "BRL245009 WYNDE SHAIN SHAIN2",
            "WYNDE",
            "WYNDE SHAIN SHAIN2 last",
        ),
        (&shain, "SHAIN SHAIN2", "SHAIN2", "SHAIN SHAIN2 last"),
        (
            &shain,
            "CONNR8 IRK WYNDE WYNDE3",
            "WYNDE3",
            "IRK WYNDE WYNDE3 last",
        ),
        (
            &encee,
            "CONNR8 WYNDE ENCEE ENCEE4",
            "WYNDE",
            "WYNDE ENCEE ENCEE4 last",
        ),
        (&encee, "ENCEE ENCEE4", "ENCEE4", "ENCEE ENCEE4 last"),
        (
            &encee,
            "CONNR8 HANKI ENCEE4",
            "HANKI",
            "CONNR8 HANKI ENCEE4 last",
        ),
    ] {
        let expected = (marks.to_string(), filed.to_string());
        assert_eq!(marked("end", one_of.clone(), route), expected, "{route}");
    }

    let whole = json!([["J60"], ["CONNR#", "CONNR", "MMARY", "MMARY#"]]);
    for (route, marks) in [
        ("CONNR8 DBL", "DBL"),
        ("ROCKI7 EKR", "ROCKI7 EKR"),
        ("CONNR8.CONNR DBL MMARY RLG MMARY1", "DBL RLG"),
        ("CONNR8 CONNR CONNR MMARY MMARY1", "CONNR"),
        // swapped: without either of the two it would fit
        ("CONNR8 MMARY CONNR MMARY1", "CONNR"),
        // a name is wrong and one is missing: the wrong one
        ("CONNR8 CONNR DBL MMARY1", "DBL"),
        // names are only missing: the one before the gap
        ("CONNR8 MMARY MMARY1", "CONNR8"),
        ("CONNR8 DCT CONNR DCT MMARY", "MMARY"),
        ("CONNR8 CONNR", "CONNR"),
        ("CONNR MMARY MMARY1", "CONNR"),
        // an unknown word is no name
        ("CONNR8 12345 CONNR DCT MMARY1", "CONNR"),
        // the other sequence is closer
        ("J60 HEC", "HEC"),
    ] {
        assert_eq!(marked("whole", whole.clone(), route).0, marks, "{route}");
    }

    // an altitude has no place in the route
    let rule = confirmed("x/1", json!({"altitude": {"max_ft": 9000}}));
    let checker = checker_of(&[file("x", "LOA", &[rule])]);
    let verdict = checker.check_once(&plan("KDEN KASE", "B738/L", "DVC"));
    assert_eq!(finding(&verdict, "x/1").marks, []);
}

#[test]
fn an_altitude_is_compared_in_feet_and_an_unclear_one_not_at_all() {
    let judged = |altitude: Value, filed: &str| {
        let rule = confirmed("x/1", json!({"altitude": altitude}));
        let checker = checker_of(&[file("x", "LOA", &[rule])]);
        let mut plan = plan("KDEN KLAS", "B738/L", "DVC");
        plan.altitude = filed.to_string();
        let verdict = checker.check_once(&plan);
        match (verdict.findings.first(), verdict.not_applied.first()) {
            (Some(f), None) => format!("{} / {}", f.expected, f.filed.as_deref().unwrap()),
            (None, Some(unknown)) => {
                let reason = format!("1 rule not applied: {}.", unknown.reason);
                assert_not_validated(&verdict, &reason);
                unknown.reason.clone()
            }
            _ => "met".to_string(),
        }
    };
    let between = json!({"min_ft": 12000, "max_ft": 23000});
    for (altitude, filed, expected) in [
        (json!({"max_ft": 34000}), "340", "met"),
        (json!({"max_ft": 34000}), "350", "At or below FL340 / FL350"),
        (
            json!({"min_ft": 18000}),
            "095",
            "At or above FL180 / 9,500 ft",
        ),
        (
            json!({"max_ft": 17900}),
            "180",
            "At or below 17,900 ft / FL180",
        ),
        (between.clone(), "120", "met"),
        (between.clone(), "110", "12,000 ft to FL230 / 11,000 ft"),
        (between.clone(), "", "no altitude filed"),
        (
            between.clone(),
            "VFR/085",
            "the filed altitude VFR/085 is not a clear one",
        ),
        (
            between,
            "15000",
            "the filed altitude 15000 is not a clear one",
        ),
        (
            json!({"min_ft": 9000, "max_ft": 9000}),
            "100",
            "At 9,000 ft / 10,000 ft",
        ),
    ] {
        assert_eq!(judged(altitude, filed), expected, "{filed}");
    }
}

// What could not be validated.

#[test]
fn a_plan_no_confirmed_rule_covers_could_not_be_validated() {
    let checker = fixtures();
    let uncovered = plan("KGXY KLAS", "B738/L", "DVC J60 HEC");
    let verdict = checker.check_once(&uncovered);
    assert_not_validated(&verdict, "No confirmed rule covers KGXY to KLAS.");
    assert_eq!((verdict.checked, verdict.findings.len()), (0, 0));

    let with = |change: &dyn Fn(&mut Plan)| {
        let mut plan = plan("KDEN KLAS", "B738/L", "DVC J60 HEC");
        change(&mut plan);
        checker.check_once(&plan)
    };
    let route = |route: &str| {
        let route = route.to_string();
        with(&|plan| plan.route = route.clone())
    };
    assert_not_validated(&route(""), "The filed route is empty.");
    assert_not_validated(&route(" \t"), "The filed route is empty.");
    for unread in ["12345 A KDEN", "SID DCT STAR", "+"] {
        assert_not_validated(&route(unread), "The filed route could not be read.");
    }
    // a direct flight can be read
    assert_eq!(route("DCT").level, VerdictLevel::Invalid);
    let rules = |rules: &str| {
        let rules = rules.to_string();
        with(&|plan| plan.flight_rules = rules.clone())
    };
    assert_not_validated(&rules(""), "This is not an IFR flight plan.");
    assert_not_validated(&rules("Y"), "This is not an IFR flight plan.");
    assert_eq!(rules("i").level, VerdictLevel::Invalid);
}

/// Whatever is filed, and without any rules.
#[test]
fn a_vfr_plan_is_not_checked() {
    for checker in [fixtures(), shipped(), checker_of(&[])] {
        for (rules, route) in [("VFR", "DVC J60 HEC"), (" v ", "")] {
            let mut plan = plan("KDEN KLAS", "", route);
            plan.flight_rules = rules.to_string();
            let verdict = checker.check_once(&plan);
            assert_eq!(verdict.level, VerdictLevel::Vfr);
            assert_eq!((verdict.reason, verdict.checked), (None, 0));
            assert_eq!((verdict.findings, verdict.not_applied), (vec![], vec![]));
            assert_eq!((verdict.suggestion, verdict.no_suggestion), (None, None));
        }
    }
}

#[test]
fn a_draft_rule_does_nothing_at_all() {
    let (name, text) = fixture_files().swap_remove(1);
    assert_eq!(name, "den-atct");
    let drafts = text.replace(r#""status": "confirmed""#, r#""status": "draft""#);
    let checker = checker_of(&[(name, drafts)]);
    assert!(
        checker
            .rules()
            .rules
            .iter()
            .all(|rule| rule.status == Status::Draft)
    );
    let mut broken = plan("KDEN KLAS", "", "DVC J60 HEC");
    let verdict = checker.check_once(&broken);
    assert_not_validated(&verdict, "No confirmed rule covers KDEN to KLAS.");
    assert_eq!(verdict.not_applied, []);
    broken.aircraft_type = "B738".to_string();
    broken.equipment_suffix = "L".to_string();
    assert_eq!(checker.check_once(&broken).findings, []);
}

#[test]
fn a_faulty_rules_file_costs_its_own_rules_only() {
    let filed = plan("KDEN KLAS", "B738/L", "DVC J60 HEC");
    // no directory
    let rules = RouteRules::load_from_dir(
        Path::new("testdata/no-such-directory"),
        &ids(),
        &IdsDocuments::default(),
    );
    let checker = Checker::new(rules, aircraft(), procedures(), &ids());
    assert_not_validated(&checker.check_once(&filed), "No rules loaded.");

    // a file cut short among good ones, and a reference that finds nothing
    let mut files = fixture_files();
    let (name, text) = &mut files[1];
    assert_eq!(name, "den-atct");
    let whole = text.clone();
    *text = whole.replace(r#""direction": "West""#, r#""direction": "Wset""#);
    let bad_reference = checker_of(&files);
    files[1].1.truncate(200);
    let cut_short = checker_of(&files);
    for checker in [bad_reference, cut_short] {
        assert_eq!(checker.rules().problems.len(), 1);
        assert_eq!(checker.rules().problems[0].file, "den-atct");
        let verdict = checker.check_once(&filed);
        assert_eq!(found(&verdict), [(DEPARTURES, VerdictLevel::Invalid)]);
    }

    // confirmed by nobody: a draft
    files[1].1 = whole.replace(r#""by": "test""#, r#""by": """#);
    let checker = checker_of(&files);
    assert_eq!(checker.rules().problems.len(), 2);
    let verdict = checker.check_once(&filed);
    assert_eq!(found(&verdict), [(DEPARTURES, VerdictLevel::Invalid)]);
}

// Several rules.

#[test]
fn two_broken_rules_give_two_findings_and_the_worse_level() {
    let mut filed = plan("KDEN KSLC", "B738/L", "ROCKI7 EKR");
    filed.altitude = "380".to_string();
    let verdict = fixtures().check_once(&filed);
    assert_eq!(verdict.level, VerdictLevel::Invalid);
    assert_eq!(verdict.checked, 3);
    // the LOA's rule is met; it doesn't switch the SOP's off
    assert_eq!(
        found(&verdict),
        [(WEST, VerdictLevel::Invalid), (KSLC, VerdictLevel::Warning)]
    );
    assert_eq!(verdict.set_aside, []);
}

#[test]
fn an_loa_judges_alone_where_an_sop_contradicts_it() {
    let checker = fixtures();
    let set_aside = [SetAside {
        rule: KBKF_SOP.to_string(),
        by: KBKF_LOA.to_string(),
    }];
    let as_the_sop_asks = plan("KLAS KBKF", "B738/L", "DVC ALS ZOMBZ3");
    let verdict = checker.check_once(&as_the_sop_asks);
    assert_eq!(verdict.level, VerdictLevel::Invalid);
    assert_eq!(found(&verdict), [(KBKF_LOA, VerdictLevel::Invalid)]);
    let only = finding(&verdict, KBKF_LOA);
    assert!(!only.conflict);
    assert_eq!(only.expected, "LARKS# last");
    assert_eq!(only.filed.as_deref(), Some("ZOMBZ3 last"));
    assert_eq!(
        (verdict.checked, &verdict.set_aside[..]),
        (1, &set_aside[..])
    );

    let as_the_loa_asks = plan("KLAS KBKF", "B738/L", "DVC ALS LARKS4");
    let verdict = checker.check_once(&as_the_loa_asks);
    assert_checked(&verdict, 1);
    assert_eq!(verdict.findings, []);
    assert_eq!(verdict.set_aside, set_aside);
}

#[test]
fn an_loa_that_allows_what_is_filed_sets_the_sops_rule_aside() {
    let filed = plan("KFNL KLAS", "C172/G", "DVC J60 HEC");
    let verdict = fixtures().check_once(&filed);
    assert_eq!(verdict.findings, []);
    assert_eq!(
        verdict.set_aside,
        [SetAside {
            rule: KFNL_SOP.to_string(),
            by: KFNL_LOA.to_string(),
        }]
    );
    // the rule that allows it is what the route was checked against
    assert_checked(&verdict, 1);
    // it isn't for a jet
    let jet = plan("KFNL KLAS", "B738/L", "DVC J60 HEC");
    let verdict = fixtures().check_once(&jet);
    assert_eq!(found(&verdict), [(KFNL_SOP, VerdictLevel::Invalid)]);

    // the same rule from an SOP or the owner sets nothing aside
    for kind in ["SOP", "OWNER"] {
        let mut files = fixture_files();
        let (_, text) = files
            .iter_mut()
            .find(|(name, _)| name == "satellite-d01")
            .unwrap();
        let mut satellite: Value = serde_json::from_str(text).unwrap();
        satellite["kind"] = json!(kind);
        if kind == "OWNER" {
            satellite["source"] =
                json!({"statement": "x", "by": "x", "on": "2026-12-21", "where": "x"});
        }
        *text = satellite.to_string();
        let checker = checker_of(&files);
        assert_eq!(checker.rules().problems, []);
        let verdict = checker.check_once(&filed);
        assert_eq!(found(&verdict), [(KFNL_SOP, VerdictLevel::Invalid)]);
        assert_eq!(verdict.set_aside, []);
    }
}

#[test]
fn two_loas_that_contradict_are_a_conflict_whichever_the_plan_meets() {
    let checker = fixtures();
    for route in ["SLEEK2 SLEEK", "PIKES5 COS"] {
        let verdict = checker.check_once(&plan("KDEN KCOS", "B738/L", route));
        assert_not_validated(&verdict, "Two rules disagree.");
        assert_eq!(
            found(&verdict),
            [
                (KCOS_ONE, VerdictLevel::Invalid),
                (KCOS_TWO, VerdictLevel::Invalid)
            ]
        );
        assert!(verdict.findings.iter().all(|finding| finding.conflict));
        assert_eq!(verdict.set_aside, []);
        // the departure rule judges, and is met; the two don't judge
        assert_eq!(verdict.checked, 1);
    }
    // another finding still gives the level
    let verdict = checker.check_once(&plan("KDEN KCOS", "B738/L", "DVC ALS"));
    assert_eq!(verdict.level, VerdictLevel::Invalid);
    assert_eq!(verdict.reason, None);
    let judging = verdict.findings.iter().filter(|finding| !finding.conflict);
    let judging: Vec<&str> = judging.map(|finding| finding.rule.as_str()).collect();
    // the SOP's west rule is under the first of the two LOAs
    assert_eq!(judging, [DEPARTURES]);
    let set_aside = SetAside {
        rule: WEST.to_string(),
        by: KCOS_ONE.to_string(),
    };
    assert_eq!(verdict.set_aside, [set_aside]);
}

/// Every message logged in this crate's tests.
fn logged() -> &'static Mutex<Vec<String>> {
    struct Capture(Mutex<Vec<String>>);
    impl log::Log for Capture {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, record: &log::Record) {
            self.0.lock().unwrap().push(record.args().to_string());
        }
        fn flush(&self) {}
    }
    static CAPTURE: Capture = Capture(Mutex::new(Vec::new()));
    static INSTALLED: OnceLock<()> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        log::set_logger(&CAPTURE).expect("no other logger is installed in these tests");
        log::set_max_level(log::LevelFilter::Warn);
    });
    &CAPTURE.0
}

#[test]
fn a_conflict_is_logged_once_for_two_checks_with_both_rules_and_the_airports() {
    let logged = logged();
    let requires = |sid: &str| json!({"route": {"at": "start", "one_of": [[sid]]}});
    let files = [
        file("log-a", "LOA", &[confirmed("log-a/1", requires("SLEEK#"))]),
        file("log-b", "LOA", &[confirmed("log-b/1", requires("BAYLR#"))]),
    ];
    for checker in [checker_of(&files), checker_of(&files)] {
        for legs in ["KDEN KCOS", "KDEN KPUB"] {
            // a typed route's conflict isn't logged: nothing typed is
            let typed = checker.check_once(&plan("KDEN KAFF", "B738/L", "SLEEK2"));
            assert_not_validated(&typed, "Two rules disagree.");
            let verdicts = checker.check_all(&[plan(legs, "B738/L", "SLEEK2")]);
            assert_not_validated(&verdicts[0], "Two rules disagree.");
        }
    }
    let logged = logged.lock().unwrap();
    let lines: Vec<&String> = logged
        .iter()
        .filter(|line| line.contains("log-a/1"))
        .collect();
    assert_eq!(
        lines,
        ["IDS route rules: log-a/1 and log-b/1 disagree, first for KDEN to KCOS"]
    );
}

#[test]
fn requirements_contradict_when_no_plan_can_meet_both() {
    let name = |name: &str| match name.strip_suffix('#') {
        Some(procedure) => Name::Procedure(procedure.to_string()),
        None => Name::Exact(name.to_string()),
    };
    let route = |at, sequences: &[&[&str]]| Requirement::Route {
        at,
        one_of: sequences
            .iter()
            .map(|names| names.iter().map(|n| name(n)).collect())
            .collect(),
    };
    let altitude = |min_ft, max_ft| Requirement::Altitude { min_ft, max_ft };
    let (a, ab, ba, b) = (&["A"][..], &["A", "B"][..], &["B", "A"][..], &["B"][..]);
    // with and without a STAR's own fix
    let (fix, no_fix) = (&["A", "S", "S#"][..], &["A", "S#"][..]);
    for (one, other, expected) in [
        (route(At::Start, &[a]), route(At::Start, &[b]), true),
        (route(At::Start, &[a]), route(At::Start, &[b, a]), false),
        (route(At::Start, &[a]), route(At::Start, &[ab]), false),
        (route(At::Start, &[a]), route(At::Start, &[ba]), true),
        (route(At::End, &[a]), route(At::End, &[ba]), false),
        (route(At::End, &[a]), route(At::End, &[ab]), true),
        (route(At::End, &[fix]), route(At::End, &[no_fix]), false),
        (
            route(At::End, &[fix]),
            route(At::End, &[&["B", "S#"]]),
            true,
        ),
        (route(At::Start, &[fix]), route(At::Start, &[no_fix]), true),
        (route(At::Whole, &[fix]), route(At::Whole, &[no_fix]), true),
        (route(At::Whole, &[a]), route(At::Whole, &[ab]), true),
        (route(At::Whole, &[a, ab]), route(At::Whole, &[ab]), false),
        (route(At::Whole, &[&["DCT"]]), route(At::Whole, &[a]), true),
        (route(At::Anywhere, &[a]), route(At::Anywhere, &[b]), false),
        // different places, and different kinds
        (route(At::Start, &[a]), route(At::End, &[b]), false),
        (route(At::Start, &[a]), route(At::Whole, &[b]), false),
        (route(At::Start, &[a]), altitude(Some(1), None), false),
        (altitude(None, Some(1)), altitude(Some(2), None), true),
        (altitude(None, Some(2)), altitude(Some(2), None), false),
        (altitude(Some(1), Some(4)), altitude(Some(5), Some(6)), true),
        (altitude(Some(1), None), altitude(Some(5), None), false),
        (altitude(None, Some(1)), altitude(None, Some(5)), false),
    ] {
        assert_eq!(contradict(&one, &other), expected, "{one:?} {other:?}");
        assert_eq!(contradict(&other, &one), expected, "{other:?} {one:?}");
    }
}

#[test]
fn disagreements_are_the_pairs_that_can_be_for_one_flight() {
    let pair = |kind, a: &str, b: &str| Disagreement {
        kind,
        rules: [a.to_string(), b.to_string()],
    };
    use DisagreementKind::{Conflict, LoaOverSop};
    assert_eq!(
        disagreements(fixtures().rules()),
        [
            pair(LoaOverSop, KBKF_LOA, KBKF_SOP),
            // a flight to KCOS may start with a west fix
            pair(LoaOverSop, KCOS_ONE, WEST),
            pair(LoaOverSop, KCOS_TWO, WEST),
            pair(Conflict, KCOS_ONE, KCOS_TWO)
        ]
    );

    let requires = |sid: &str| json!({"route": {"at": "start", "one_of": [[sid]]}});
    let listed = |a: Value, b: Value| {
        let with = |id: &str, applies: &Value, sid: &str| {
            let mut rule = confirmed(id, requires(sid));
            rule["applies"] = applies.clone();
            rule
        };
        let rules = [with("x/1", &a, "SLEEK#"), with("x/2", &b, "BAYLR#")];
        let groups = json!({
            "fast": {"engine": ["turboprop", "piston"], "tas_over": 210},
            "slow": {"engine": ["turboprop", "piston"], "tas_max": 210},
            "either": {"any": [{"type": ["SF50"]}, {"engine": ["piston"]}]},
        });
        let checker = checker_of(&[file_with("x", "SOP", &rules, json!({"groups": groups}))]);
        !disagreements(checker.rules()).is_empty()
    };
    for (a, b, expected) in [
        (json!({}), json!({}), true),
        (
            json!({"arrival": ["KLAS", "KSLC"]}),
            json!({"arrival": ["KSLC"]}),
            true,
        ),
        (
            json!({"arrival": ["KLAS"]}),
            json!({"arrival": ["KSLC"]}),
            false,
        ),
        (
            json!({"departure": ["KDEN"]}),
            json!({"departure_not": ["KDEN"]}),
            false,
        ),
        (
            json!({"engine": ["jet"]}),
            json!({"engine": ["piston"]}),
            false,
        ),
        (json!({"rnav": true}), json!({"rnav": false}), false),
        (json!({"sid": true}), json!({"sid": false}), false),
        (
            json!({"type": ["SF50"]}),
            json!({"type_not": ["SF50"]}),
            false,
        ),
        (json!({"group": "fast"}), json!({"group": "slow"}), false),
        (json!({"group": "either"}), json!({"engine": ["jet"]}), true),
        (json!({"group": "either"}), json!({"group": "slow"}), true),
        // both can be among a route's first two names
        (
            json!({"first_names_in": ["DVC"]}),
            json!({"first_names_in": ["HBU"]}),
            true,
        ),
        // but not where a rule wants none of the other's fixes
        (
            json!({"first_names_in": ["DVC", "HBU"]}),
            json!({"first_fixes_not_in": ["HBU", "ALS", "DVC"]}),
            false,
        ),
        (
            json!({"first_names_in": ["DVC", "HBU"]}),
            json!({"first_names_in": ["LAR"], "first_fixes_not_in": ["DVC"]}),
            true,
        ),
        // a SID is no fix
        (
            json!({"first_names_in": ["CONNR#"]}),
            json!({"first_fixes_not_in": ["CONNR"]}),
            true,
        ),
        (
            json!({"filed_at_or_below_ft": 17000}),
            json!({"filed_at_or_above_ft": 17001}),
            false,
        ),
        (
            json!({"filed_at_or_below_ft": 17000}),
            json!({"filed_at_or_above_ft": 17000}),
            true,
        ),
        // unsure: the last names and the flow aren't compared
        (
            json!({"last_names_in": ["DVC"], "filed_at_or_above_ft": 24000}),
            json!({"last_names_in": ["HBU"], "flow": {"dep_runway": ["8"]}}),
            true,
        ),
    ] {
        assert_eq!(listed(a.clone(), b.clone()), expected, "{a} {b}");
    }
}

// Aircraft.

#[test]
fn without_a_known_type_or_a_list_the_engine_rules_are_not_applied() {
    let filed = plan("KSEA KDEN", "ZZZZ/L", "CYS RAMMS8");
    let not_known = [NotApplied {
        rule: LONGZ.to_string(),
        reason: "aircraft type ZZZZ is not in the aircraft list".to_string(),
    }];
    let verdict = fixtures().check_once(&filed);
    // the rule for aircraft without RNAV isn't for it, whatever its engine is
    assert_eq!(verdict.not_applied, not_known);
    assert_eq!(verdict.findings, []);
    assert_not_validated(
        &verdict,
        "1 rule not applied: aircraft type ZZZZ is not in the aircraft list.",
    );

    let no_list = Checker::new(rules_of(&fixture_files()), None, procedures(), &ids());
    let west = plan("KDEN KLAS", "B738/L", "DVC J60 HEC");
    let verdict = no_list.check_once(&west);
    let reason = not_applied(&verdict, WEST);
    assert_eq!(reason, Some("there is no aircraft list"));
    // the rule without an engine still judges
    assert_eq!(found(&verdict), [(DEPARTURES, VerdictLevel::Invalid)]);
}

/// A client writes where the flight is as the first name when its route is
/// changed in the air. Its filed start is gone, so no rule judges the start.
#[test]
fn a_route_that_starts_at_a_radial_and_distance_is_not_judged_by_its_start() {
    const NO_START: &str =
        "the route starts at a radial and distance, as one changed in flight does";
    const JETS: &str = "d01-zdv/6-c-1/group-a";
    let one = format!("1 rule not applied: {NO_START}.");
    let checker = shipped();
    // near its arrival, on the live feed
    let mut changed = plan("KDEN KORD", "B738/L", "BRL245009 SHAIN SHAIN2");
    changed.altitude = "120".to_string();
    let verdict = checker.check_once(&changed);
    assert_not_validated(&verdict, &one);
    assert_eq!((verdict.checked, verdict.findings.as_slice()), (0, &[][..]));
    // only the rule that is otherwise for the flight, not the propeller aircraft's
    let not_applied = |rules: &[&str]| -> Vec<NotApplied> {
        let listed = rules.iter().map(|rule| NotApplied {
            rule: rule.to_string(),
            reason: NO_START.to_string(),
        });
        listed.collect()
    };
    assert_eq!(verdict.not_applied, not_applied(&[JETS]));

    // a preferred route is a whole one; DBL is a gate to the west, and an end
    let verdict = checker.check_once(&plan("KDEN KASE", "B738/L", "DBL045020 DBL"));
    assert_checked(&verdict, 1);
    let preferred = "zdv-preferred-routes/kden-kase";
    assert_eq!(verdict.not_applied, not_applied(&[JETS, WEST, preferred]));

    // what a document allows at the start is nothing to check a lost one against
    let verdict = checker.check_once(&plan("KDEN KAPA", "B738/L", "BRL245009 FQF"));
    assert_not_validated(&verdict, &one);
    assert_eq!(verdict.not_applied, not_applied(&["den-atct/2-1-2-b"]));

    // a plain fix is a start, and a radial and distance later in the route is none
    for route in ["DVC J60 HEC", "DVC SAT105012 HEC"] {
        let verdict = checker.check_once(&plan("KDEN KSEA", "B738/L", route));
        assert_eq!(verdict.level, VerdictLevel::Invalid, "{route}");
        assert_eq!((verdict.checked, verdict.not_applied.len()), (2, 0));
    }
    let sid = plan("KDEN KSEA", "B738/L", "CONNR8 SAT105012 HEC");
    assert_checked(&checker.check_once(&sid), 2);
}

#[test]
fn the_other_rules_judge_a_route_that_starts_at_a_radial_and_distance() {
    let rule = |id: &str, requires: Value| {
        json!({
            "id": id, "applies": {}, "requires": requires, "level": "required",
            "reason": "A test.", "short": "A test", "section": "1", "page": 1, "status": "confirmed",
            "confirmed": {"by": "test", "on": "2026-12-21", "story": "test"},
        })
    };
    let route = |at: &str| json!({"route": {"at": at, "one_of": [["SHAIN", "SHAIN#"]]}});
    let (end, anywhere) = (
        rule("x/end", route("end")),
        rule("x/anywhere", route("anywhere")),
    );
    let altitude = rule("x/altitude", json!({"altitude": {"max_ft": 34_000}}));
    let start = rule("x/start", route("start"));
    let checker = checker_of(&[file_with(
        "x",
        "SOP",
        &[end, anywhere, altitude, start],
        json!({"procedures": ["SHAIN"]}),
    )]);
    assert_eq!(checker.rules().problems, []);

    let met = checker.check_once(&plan("KDEN KORD", "B738/L", "BRL245009 SHAIN SHAIN2"));
    assert_checked(&met, 3);
    assert_eq!(met.not_applied.len(), 1);
    assert_eq!(met.not_applied[0].rule, "x/start");
    let mut broken = plan("KDEN KORD", "B738/L", "BRL245009 WYNDE3");
    broken.altitude = "350".to_string();
    let broken = checker.check_once(&broken);
    let invalid = |rule| (rule, VerdictLevel::Invalid);
    assert_eq!(found(&broken), ["x/end", "x/altitude"].map(invalid));
    let not_applied: Vec<&str> = broken.not_applied.iter().map(|n| &*n.rule).collect();
    assert_eq!(not_applied, ["x/anywhere", "x/start"]);
    // the end's mark is the name in the way
    let mark = finding(&broken, "x/end").marks.first().cloned();
    assert_eq!(mark, Some(10..16));
}

/// Of a route changed in flight the front has been flown; what is ahead is the
/// rest of what a rule asks for, or not.
#[test]
fn a_route_changed_in_flight_meets_the_end_of_a_sequence() {
    let shain = json!(["IRK", "SHAIN#"]);
    let choww = json!(["TYEGR", "CHOWW#"]);
    let torgy = json!(["J114", "FSD", "SSWAN", "TORGY#"]);
    let encee = json!(["HANKI", "ENCEE", "ENCEE#"]);
    let vktry = json!(["IBAKE", "VKTRY#"]);
    let q90 = json!(["JASSE", "Q90", "DNERO"]);
    for (at, sequence, route, expected) in [
        ("end", &shain, "BRL245009 IRK SHAIN2", "met"),
        ("end", &shain, "BRL245009 FOD IRK SHAIN2", "met"),
        ("end", &shain, "BRL245009 SHAIN SHAIN2", "met"),
        ("end", &shain, "BRL245009 IRK SHAIN SHAIN2", "met"),
        ("end", &shain, "BRL245009 SHAIN2", "met"),
        ("end", &shain, "BRL245009 WYNDE3", "broken"),
        ("end", &shain, "BRL245009 SHAIN", "broken"),
        ("end", &shain, "BRL245009 IRK", "broken"),
        ("end", &choww, "BCE045020 TYEGR CHOWW4", "met"),
        ("end", &choww, "BCE045020 CHOWW4 KORD", "met"),
        ("end", &choww, "BCE045020 GGAPP CHOWW4", "broken"),
        ("end", &torgy, "ONL070030 FSD SSWAN TORGY4", "met"),
        ("end", &torgy, "ONL070030 TECUD SSWAN TORGY4", "broken"),
        ("end", &encee, "ONL070030 ENCEE ENCEE4", "met"),
        ("end", &encee, "ONL070030 ENCEE4", "met"),
        // nothing is ahead, or nothing that is a name
        ("end", &shain, "BRL245009", "not applied"),
        ("end", &shain, "BRL245009 KORD", "not applied"),
        ("end", &shain, "BRL245009 12345", "not applied"),
        // a plain fix is where a route starts
        ("end", &shain, "SHAIN SHAIN2", "broken"),
        ("anywhere", &q90, "GUP045020 DVC JASSE Q90 DNERO HEC", "met"),
        ("anywhere", &q90, "GUP045020 Q90 DNERO HEC", "met"),
        ("anywhere", &q90, "GUP045020 DNERO", "met"),
        ("anywhere", &q90, "GUP045020 DVC DNERO", "not applied"),
        ("anywhere", &q90, "GUP045020", "not applied"),
        ("anywhere", &q90, "DVC DNERO", "broken"),
        ("anywhere", &vktry, "GUP045020 VKTRY VKTRY3", "met"),
        ("start", &q90, "GUP045020 JASSE Q90 DNERO", "not applied"),
        ("whole", &q90, "GUP045020 JASSE Q90 DNERO", "not applied"),
    ] {
        assert_eq!(judged(at, sequence, route), expected, "{at} {route}");
    }
}

#[test]
fn a_stars_own_fix_is_part_of_the_star_at_the_end_and_anywhere() {
    let shain = json!(["IRK", "SHAIN#"]);
    let encee = json!(["HANKI", "ENCEE", "ENCEE#"]);
    let vktry = json!(["MDANO", "VKTRY#"]);
    for (at, sequence, route, expected) in [
        ("end", &shain, "CONNR8 IRK SHAIN2", "met"),
        ("end", &shain, "CONNR8 IRK SHAIN SHAIN2", "met"),
        ("end", &shain, "CONNR8 IRK SHAIN.SHAIN2 KORD", "met"),
        ("end", &shain, "CONNR8 IRK WYNDE SHAIN SHAIN2", "broken"),
        ("end", &shain, "CONNR8 SHAIN SHAIN2", "broken"),
        // another fix, no STAR, and a fix that isn't right before the STAR
        ("end", &shain, "CONNR8 IRK WYNDE SHAIN2", "broken"),
        ("end", &shain, "CONNR8 IRK SHAIN", "broken"),
        ("end", &shain, "CONNR8 IRK SHAIN FOD SHAIN2", "broken"),
        // a sequence with the fix asks for it
        ("end", &encee, "CONNR8 HANKI ENCEE ENCEE4", "met"),
        ("end", &encee, "CONNR8 HANKI ENCEE4", "broken"),
        ("anywhere", &vktry, "CONNR8 MDANO VKTRY3", "met"),
        ("anywhere", &vktry, "CONNR8 MDANO VKTRY VKTRY3", "met"),
        (
            "anywhere",
            &vktry,
            "CONNR8 MDANO GCK VKTRY VKTRY3",
            "broken",
        ),
        ("anywhere", &encee, "CONNR8 HANKI ENCEE ENCEE4", "met"),
        ("anywhere", &encee, "CONNR8 HANKI ENCEE4", "broken"),
        // the start and the whole route name by name
        ("start", &shain, "IRK SHAIN2", "met"),
        ("start", &shain, "IRK SHAIN SHAIN2", "broken"),
        ("whole", &shain, "IRK SHAIN2", "met"),
        ("whole", &shain, "IRK SHAIN SHAIN2", "broken"),
    ] {
        assert_eq!(judged(at, sequence, route), expected, "{at} {route}");
    }
}

/// What a rule on one sequence says about a route.
fn judged(at: &str, sequence: &Value, route: &str) -> &'static str {
    let rule = confirmed("x/1", json!({"route": {"at": at, "one_of": [sequence]}}));
    let own = json!({"procedures": ["SHAIN", "CHOWW", "TORGY", "ENCEE", "VKTRY"]});
    let checker = checker_of(&[file_with("x", "LOA", &[rule], own)]);
    assert_eq!(checker.rules().problems, []);
    let verdict = checker.check_once(&plan("KDEN KORD", "B738/L", route));
    match (verdict.level, verdict.not_applied.len()) {
        (VerdictLevel::Checked, 0) => "met",
        (VerdictLevel::Invalid, 0) => "broken",
        (VerdictLevel::CouldNotValidate, 1) => "not applied",
        _ => panic!("{verdict:#?}"),
    }
}

/// Whichever file is read first.
#[test]
fn an_loa_that_allows_any_start_leaves_a_lost_start_unjudged() {
    let rule = |id: &str, level: &str, effect: (&str, Value)| {
        let short = (effect.0 == "requires").then_some("A test");
        json!({
            "id": id, "applies": {"departure": ["KDEN"]}, effect.0: effect.1, "level": level,
            "reason": "A test.", "short": short, "section": "1", "page": 1, "status": "confirmed",
            "confirmed": {"by": "test", "on": "2026-12-21", "story": "test"},
        })
    };
    let allows = rule(
        "allows/1",
        "info",
        ("allows", json!({"route": {"at": "start"}})),
    );
    let sid = json!({"route": {"at": "start", "one_of": [["CONNR#"]]}});
    let requires = rule("requires/1", "required", ("requires", sid));
    let files = [
        file("allows", "LOA", &[allows]),
        file("requires", "SOP", &[requires]),
    ];
    let reversed = [files[1].clone(), files[0].clone()];
    for files in [files, reversed] {
        let checker = checker_of(&files);
        assert_eq!(checker.rules().problems, []);
        let verdict = checker.check_once(&plan("KDEN KFMM", "B738/L", "DVC FMM"));
        assert_checked(&verdict, 1);
        assert_eq!(verdict.set_aside.len(), 1);
        let verdict = checker.check_once(&plan("KDEN KFMM", "B738/L", "BRL245009 FMM"));
        assert_eq!(verdict.level, VerdictLevel::CouldNotValidate);
        assert_eq!((verdict.findings.len(), verdict.set_aside.len()), (0, 0));
        let mut not_applied: Vec<&str> = verdict.not_applied.iter().map(|n| &*n.rule).collect();
        not_applied.sort();
        assert_eq!(not_applied, ["allows/1", "requires/1"]);
        assert_eq!(verdict.checked, 0);
    }
}

#[test]
fn the_reason_counts_the_rules_not_applied_and_names_each_cause_once() {
    let with = |id: &str, applies: Value| {
        let mut rule = confirmed(id, json!({"altitude": {"max_ft": 9000}}));
        rule["applies"] = applies;
        rule
    };
    let rules = [
        with("x/1", json!({"engine": ["jet"]})),
        with("x/2", json!({"tas_max": 210})),
        with("x/3", json!({"engine": ["piston"]})),
    ];
    let filed = plan("KBJC KPUB", "ZZZZ/L", "DVC");
    let unknown_type = "aircraft type ZZZZ is not in the aircraft list";
    for (rules, reason) in [
        (&rules[..1], format!("1 rule not applied: {unknown_type}.")),
        (
            &rules[..],
            format!("3 rules not applied: {unknown_type}; no filed true airspeed."),
        ),
        (&[], "No confirmed rule covers KBJC to KPUB.".to_string()),
    ] {
        // a rule for others, so that some are loaded
        let other = with("x/4", json!({"departure": ["KDEN"]}));
        let checker = checker_of(&[file("x", "SOP", &[rules, &[other]].concat())]);
        assert_not_validated(&checker.check_once(&filed), &reason);
    }
}

// All plans of a snapshot.

/// A small generator with a fixed seed (xorshift), so that each run is the same.
struct Generator(u64);

impl Generator {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % end as u64) as usize
    }

    fn pick<'a, T: ?Sized>(&mut self, from: &[&'a T]) -> &'a T {
        from[self.below(from.len())]
    }

    fn route(&mut self) -> String {
        const WORDS: [&str; 16] = [
            "CONNR8",
            "ROCKI7",
            "SLEEK2",
            "DDRTH5",
            "BAYLR6.TEHRU",
            "DVC",
            "EKR",
            "HBU",
            "J60",
            "Q88",
            "DCT",
            "KD54U",
            "45N105W",
            "LONGZ4",
            "RAMMS8",
            "CHOWW4",
        ];
        let length = 1 + self.below(12);
        let words: Vec<&str> = (0..length).map(|_| self.pick(&WORDS)).collect();
        words.join(" ")
    }
}

#[test]
fn a_thousand_generated_routes_are_parsed_and_checked_without_a_panic() {
    const PIECES: [&str; 32] = [
        "A",
        "Z",
        "0",
        "9",
        "DCT",
        "CONNR8",
        "KDEN",
        "KD54U",
        "45N",
        "105W",
        ".",
        "..",
        "...",
        "/",
        "//",
        "/N0450F350",
        "/16R",
        "+",
        "*",
        ",;",
        " ",
        "\t",
        "\n",
        "\0",
        "\u{7f}",
        "\u{202e}",
        "é",
        "ß",
        "ŉ",
        "中",
        "🛩",
        "\u{301}",
    ];
    let checker = fixtures();
    let mut generator = Generator(96);
    let mut routes = vec![
        String::new(),
        "A".repeat(10_000),
        ". ".repeat(5_000),
        "/".repeat(10_000),
        "é".repeat(5_000),
    ];
    while routes.len() < 1_000 {
        let length = generator.below(40);
        routes.push((0..length).map(|_| generator.pick(&PIECES)).collect());
    }
    assert!(routes.iter().any(|route| route.len() >= 10_000));
    for route in &routes {
        let parsed = parse_route(route, "KDEN", "KASE");
        let mut end = 0;
        for name in &parsed.names {
            // a cut inside a character gives nothing
            let there = route.get(name.place.clone()).unwrap();
            assert!(there.eq_ignore_ascii_case(&name.filed), "{route:?}");
            assert!(name.place.start >= end);
            end = name.place.end;
        }
        for legs in ["KDEN KASE", "KSEA KDEN"] {
            let mut filed = plan(legs, "B738/L", route);
            filed.altitude = route.clone();
            filed.departure_flow = "SOUTH ALL".to_string();
            filed.arrival_flow = "SOUTH CALM".to_string();
            let verdict = checker.check_once(&filed);
            let mut marks = verdict.findings.iter().flat_map(|f| &f.marks);
            assert!(marks.all(|place| route.get(place.clone()).is_some()));
            // and in every other field
            let odd = Plan {
                departure: route.clone(),
                arrival: route.clone(),
                aircraft_type: route.clone(),
                equipment_suffix: String::new(),
                equipment_codes: route.clone(),
                true_airspeed: route.clone(),
                departure_flow: route.clone(),
                arrival_flow: route.clone(),
                route: "CONNR8 LONGZ4".to_string(),
                ..filed
            };
            checker.check_once(&odd);
        }
    }
}

#[test]
fn a_second_pass_over_the_same_plans_evaluates_nothing() {
    let mut generator = Generator(300);
    // 300 rules in 10 files
    const SIDS: [&str; 6] = ["CONNR#", "BAYLR#", "SLEEK#", "DDRTH#", "EEONS#", "ZIMMR#"];
    const AIRPORTS: [&str; 8] = [
        "KDEN", "KASE", "KLAS", "KSLC", "KCOS", "KBKF", "KSEA", "KAPA",
    ];
    let files: Vec<(String, String)> = (0..10)
        .map(|number| {
            let name = format!("generated-{number}");
            let rules: Vec<Value> = (0..30)
                .map(|rule| {
                    let id = format!("{name}/{rule}");
                    let one_of = json!([[generator.pick(&SIDS)], [generator.pick(&SIDS)]]);
                    let mut rule =
                        confirmed(&id, json!({"route": {"at": "start", "one_of": one_of}}));
                    rule["applies"] = json!({
                        "departure": [generator.pick(&AIRPORTS), generator.pick(&AIRPORTS)],
                        "arrival_not": [generator.pick(&AIRPORTS)],
                        "engine": [generator.pick(&["jet", "turboprop", "piston"])],
                        "rnav": generator.below(2) == 0,
                        "first_names_in": {"ids": "KDEN.depCorridors", "take": "gates"},
                    });
                    rule
                })
                .collect();
            file(&name, generator.pick(&["SOP", "LOA"]), &rules)
        })
        .collect();
    let checker = checker_of(&files);
    assert_eq!(checker.rules().problems, []);
    assert_eq!(checker.rules().rules.len(), 300);

    let mut plans: Vec<Plan> = (0..1_000)
        .map(|number| {
            let legs = format!(
                "{} {}",
                generator.pick(&AIRPORTS),
                generator.pick(&AIRPORTS)
            );
            let aircraft = generator.pick(&["B738/L", "C172/G", "PC12/G", "B738/W", "ZZZZ/L"]);
            let mut plan = plan(&legs, aircraft, &generator.route());
            // each plan is another one
            plan.true_airspeed = (100 + number).to_string();
            plan
        })
        .collect();
    let start = Instant::now();
    let first = checker.check_all(&plans);
    println!(
        "first pass, 1,000 plans and 300 rules ({}): {:?}",
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
        start.elapsed()
    );
    assert_eq!(checker.evaluations(), 1_000);
    let start = Instant::now();
    let second = checker.check_all(&plans);
    println!("second pass: {:?}", start.elapsed());
    assert_eq!(checker.evaluations(), 1_000);
    assert!(first.iter().zip(&second).all(|(a, b)| Arc::ptr_eq(a, b)));
    // each verdict is its own plan's
    for (plan, verdict) in plans.iter().zip(&first).step_by(50) {
        assert_eq!(**verdict, checker.check_once(plan));
    }

    // a change in any field is another plan
    let changes: [fn(&mut Plan); 11] = [
        |plan| plan.departure.push('X'),
        |plan| plan.arrival.push('X'),
        |plan| plan.route.push_str(" HEC"),
        |plan| plan.altitude = "350".to_string(),
        |plan| plan.flight_rules = "VFR".to_string(),
        |plan| plan.aircraft_type = "A320".to_string(),
        |plan| plan.equipment_suffix = "Z".to_string(),
        |plan| plan.equipment_codes = "M-SGR/S".to_string(),
        |plan| plan.true_airspeed.push('0'),
        |plan| plan.departure_flow = "SOUTH ALL".to_string(),
        |plan| plan.arrival_flow = "SOUTH CALM".to_string(),
    ];
    let before = checker.evaluations();
    for (index, change) in changes.iter().enumerate() {
        change(&mut plans[index]);
    }
    checker.check_all(&plans);
    assert_eq!(checker.evaluations(), before + changes.len() as u64);
}

#[test]
fn a_pass_forgets_the_plans_that_are_gone_and_a_typed_route_is_not_kept() {
    let checker = fixtures();
    let a = plan("KDEN KLAS", "B738/L", "DVC J60 HEC");
    let b = plan("KDEN KLAS", "B738/L", "CONNR8 DBL");
    // the same plan twice is one
    let verdicts = checker.check_all(&[a.clone(), b.clone(), a.clone()]);
    assert_eq!(checker.evaluations(), 2);
    let levels: Vec<_> = verdicts.iter().map(|verdict| verdict.level).collect();
    use VerdictLevel::{Checked, Invalid};
    assert_eq!(levels, [Invalid, Checked, Invalid]);
    checker.check_all(std::slice::from_ref(&b));
    assert_eq!(checker.evaluations(), 2);
    checker.check_all(&[a, b.clone()]);
    assert_eq!(checker.evaluations(), 3);

    let typed = plan("KDEN KLAS", "B738/L", "ROCKI7 EKR");
    checker.check_once(&typed);
    checker.check_once(&typed);
    assert_eq!(checker.evaluations(), 5);
    // it didn't push the others out
    checker.check_all(&[b]);
    assert_eq!(checker.evaluations(), 5);
}

#[test]
fn the_rules_version_changes_with_one_byte_of_one_file_that_loaded() {
    let files = fixture_files();
    let version = rules_of(&files).version;
    assert_eq!(version.len(), 12);
    assert!(version.bytes().all(|b| b"0123456789abcdef".contains(&b)));
    // the files' order doesn't matter
    let reversed: Vec<_> = files.iter().cloned().rev().collect();
    assert_eq!(rules_of(&reversed).version, version);
    let mut changed = files.clone();
    changed[0].1.push(' ');
    assert_ne!(rules_of(&changed).version, version);
    let mut renamed = files.clone();
    renamed[0].0.push('x');
    assert_ne!(rules_of(&renamed).version, version);
    // a file that is left out isn't in it
    let mut with_broken = files;
    with_broken.push(("broken".to_string(), "{".to_string()));
    assert_eq!(rules_of(&with_broken).version, version);
    // SHA-256 of "a", a zero byte and the text; and of nothing
    let empty = r#"{"document":"A","kind":"SOP","effective":"2026-01-01","read_on":"2026-01-01","rules":[]}"#;
    let one = rules_of(&[("a".to_string(), empty.to_string())]);
    assert_eq!(one.version, "d9b5334fd31b");
    assert_eq!(rules_of(&[]).version, "e3b0c44298fc");
}

// The shipped rules.

/// A plan as [`plan`] makes it, its aircraft with more after it: a true airspeed
/// (`C172/G 110`) or an altitude (`B738/L FL120`).
pub(super) fn plan_of(legs: &str, aircraft: &str, route: &str) -> Plan {
    let mut parts = aircraft.split_whitespace();
    let mut plan = plan(legs, parts.next().unwrap(), route);
    for part in parts {
        match part.strip_prefix("FL") {
            Some(level) => plan.altitude = level.to_string(),
            None => plan.true_airspeed = part.to_string(),
        }
    }
    plan
}

/// Each plan goes through the real files; run with `--nocapture` for the
/// verdicts.
#[test]
fn the_shipped_rules_give_these_verdicts() {
    use VerdictLevel::{Checked, CouldNotValidate, Info, Invalid, PreferredRoute};
    const DEN: &str = "den-atct/2-1-2-a-1/west";
    const PROPS: &str = "d01-zdv/6-c-1/group-b-c";
    const HYBRID_PROPS: &str = "den-atct/2-1-2-a-2/props";
    const HYBRID_JETS: &str = "den-atct/2-1-2-a-2/jets-without-rnav";
    const INSIDE_ALTITUDE: &str = "den-atct/2-1-3-b-1";
    const PROP_ALTITUDE: &str = "den-atct/2-1-3-b-2";
    const KASE: &str = "zdv-preferred-routes/kden-kase";
    const KLAS: &str = "zdv-preferred-routes/kden-klas";
    const KLAS_JETS: &str = "zla-zdv/att-1/klas-jets";
    const KPUB: &str = "den-atct/app-2-table-5/kpub";
    let checker = shipped();
    type Row<'a> = (
        &'a str,
        &'a str,
        &'a str,
        (VerdictLevel, usize),
        &'a [(&'a str, VerdictLevel)],
        &'a [&'a str],
    );
    let rows: &[Row] = &[
        (
            "KDEN KLAS",
            "B738/L",
            "CONNR8 WERNR ZAKRY CHESZ GGAPP CHOWW4",
            (Invalid, 4),
            &[(KLAS_JETS, Invalid)],
            &[],
        ),
        (
            "KDEN KLAS",
            "B738/L",
            "CONNR8 WERNR ZAKRY CHESZ TYEGR CHOWW4",
            (Checked, 4),
            &[],
            &[],
        ),
        (
            "KDEN KLAS",
            "B738/L",
            "BAYLR6 TEHRU SQIRE RKSTR4",
            (PreferredRoute, 4),
            &[(KLAS, PreferredRoute)],
            &[],
        ),
        (
            "KDEN KLAS",
            "B738/L",
            "ROCKI7 EKR J60 HEC CHOWW4",
            (Invalid, 4),
            &[(DEN, Invalid), (KLAS_JETS, Invalid), (KLAS, PreferredRoute)],
            &[],
        ),
        // the fix is a west one, and that is the way out, whatever the SID
        (
            "KDEN KLAS",
            "B738/L",
            "SMMUR2 HBU",
            (Invalid, 4),
            &[(DEN, Invalid), (KLAS_JETS, Invalid), (KLAS, PreferredRoute)],
            &[],
        ),
        // the preference is no conflict with the rule for the south departures
        (
            "KDEN KLAS",
            "B738/L",
            "SMMUR2 ALS TYEGR CHOWW4",
            (PreferredRoute, 4),
            &[(KLAS, PreferredRoute)],
            &[],
        ),
        // two SIDs of two directions: the first one is filed first
        (
            "KDEN KSEA",
            "B738/L",
            "CONNR8 SMMUR2",
            (Invalid, 3),
            &[("den-atct/2-1-2-a-1/south", Invalid)],
            &[],
        ),
        (
            "KDEN KAPA",
            "B738/L",
            "FQF",
            (Checked, 1),
            &[(INSIDE_ALTITUDE, Info)],
            &[],
        ),
        (
            "KDEN KAPA",
            "B738/L",
            "DEN3 FQF",
            (Checked, 1),
            &[(INSIDE_ALTITUDE, Info)],
            &[],
        ),
        (
            "KDEN KFMM",
            "B738/L",
            "AKO",
            (Checked, 1),
            &[],
            &["den-atct/2-1-2-a-1/east"],
        ),
        (
            "KDEN KFMM",
            "C172/G 110",
            "AKO",
            (Checked, 1),
            &[(PROP_ALTITUDE, Info)],
            &[HYBRID_PROPS],
        ),
        (
            "KDEN KCOS",
            "B738/L",
            "SLEEK2 SLEEK",
            (Invalid, 1),
            &[("cos-d01/2-a-a-1", Invalid)],
            &[],
        ),
        (
            "KDEN KCOS",
            "B738/L",
            "LUFSE V389 ADANE BRK",
            (Checked, 1),
            &[],
            &[],
        ),
        ("KDEN KCOS", "B738/L", "ADANE", (Checked, 1), &[], &[]),
        (
            "KDEN KCOS",
            "C172/G 110",
            "ADANE",
            (Checked, 1),
            &[(PROP_ALTITUDE, Info)],
            &[],
        ),
        (
            "KDEN KCOS",
            "C172/G 110",
            "LUFSE V389 ADANE BRK",
            (Invalid, 1),
            &[("cos-d01/2-a-a-2", Invalid), (PROP_ALTITUDE, Info)],
            &[],
        ),
        (
            "KDEN KCOS",
            "B350/G 280",
            "V389 ADANE BRK",
            (Checked, 1),
            &[(PROP_ALTITUDE, Info)],
            &[],
        ),
        (
            "KDEN KCYS",
            "B738/L",
            "CYS",
            (Checked, 1),
            &[],
            &["den-atct/2-1-2-a-1/north"],
        ),
        (
            "KDEN KPUB",
            "B738/L",
            "LUFSE V389 PUB",
            (Checked, 1),
            &[],
            &[],
        ),
        (
            "KDEN KPUB",
            "B738/L",
            "FQF V389 PUB",
            (Checked, 1),
            &[],
            &[],
        ),
        (
            "KDEN KPUB",
            "B738/L",
            "DEN3 LUFSE V389 PUB",
            (Checked, 1),
            &[],
            &[],
        ),
        ("KDEN KPUB", "B738/L", "PUB", (Checked, 1), &[], &[]),
        (
            "KDEN KPUB",
            "B738/L",
            "SLEEK2 SLEEK PUB",
            (Invalid, 1),
            &[(KPUB, Invalid)],
            &[],
        ),
        (
            "KDEN KPUB",
            "C172/G 110",
            "PIKES3 PUB",
            (Checked, 1),
            &[(PROP_ALTITUDE, Info)],
            &[],
        ),
        (
            "KDEN KLAS",
            "B350/G 280",
            "CONNR8 CONNR SQIRE RKSTR4",
            (Invalid, 3),
            &[(HYBRID_PROPS, Invalid), (PROP_ALTITUDE, Info)],
            &[KLAS],
        ),
        (
            "KDEN KLAS",
            "B350/A 280",
            "CONNR8 CONNR SQIRE RKSTR4",
            (Invalid, 3),
            &[
                (HYBRID_PROPS, Invalid),
                ("zla-zdv/att-1/klas-props-without-rnav", Invalid),
                (PROP_ALTITUDE, Info),
            ],
            &[KLAS],
        ),
        (
            "KDEN KLAS",
            "B350/A 280",
            "CONNR8 CONNR PGS ISHEE2",
            (Invalid, 3),
            &[(HYBRID_PROPS, Invalid), (PROP_ALTITUDE, Info)],
            &[KLAS],
        ),
        (
            "KDEN KLAS",
            "B738/A",
            "CONNR8 CONNR SQIRE RKSTR4",
            (Invalid, 3),
            &[
                (HYBRID_JETS, Invalid),
                ("zla-zdv/att-1/klas-jets-without-rnav", Invalid),
                ("den-atct/2-1-3-b-3", Info),
            ],
            &[KLAS],
        ),
        (
            "KDEN KMSP",
            "A359/L",
            "CHUWY1 CHUWY TECUD SSWAN TORGY4",
            (Invalid, 3),
            &[("zmp-zdv/att-c/kmsp-rnav-jets", Invalid)],
            &[],
        ),
        (
            "KDEN KSLC",
            "B738/L",
            "ZIMMR4 CHNGY EKR RACER JAZZZ1",
            (Checked, 3),
            &[],
            &[],
        ),
        // a STAR's own fix before the STAR is part of it
        (
            "KDEN KORD",
            "B738/L FL350",
            "CONNR8 CONNR IRK SHAIN SHAIN2",
            (Checked, 3),
            &[],
            &[],
        ),
        (
            "KDEN KORD",
            "B738/L FL350",
            "CONNR8 CONNR IRK WYNDE SHAIN SHAIN2",
            (Invalid, 3),
            &[("zmp-zdv/att-c/kord", Invalid)],
            &[],
        ),
        (
            "KDEN KOMA",
            "B738/L FL350",
            "EEONS8 EEONS GRI HOWRY HOWRY3",
            (Checked, 3),
            &[],
            &[],
        ),
        (
            "KDEN KLAS",
            "B738/L",
            "CONNR8 WERNR ZAKRY CHESZ TYEGR CHOWW CHOWW4",
            (Checked, 4),
            &[],
            &[],
        ),
        (
            "KDEN KDFW",
            "B738/L",
            "SMMUR2 SMMUR GCK MMB MDANO VKTRY VKTRY3",
            (Checked, 3),
            &[],
            &[],
        ),
        // but a sequence with the fix asks for it
        (
            "KDEN KSTP",
            "B738/L FL350",
            "CHUWY1 CHUWY HANKI ENCEE ENCEE4",
            (Checked, 3),
            &[],
            &[],
        ),
        (
            "KDEN KSTP",
            "B738/L FL350",
            "CHUWY1 CHUWY HANKI ENCEE4",
            (Invalid, 3),
            &[("zmp-zdv/att-c/msp-satellites", Invalid)],
            &[],
        ),
        // its start is not judged, and the rule for KORD is for FL240 and up
        (
            "KDEN KORD",
            "B738/L FL120",
            "BRL245009 SHAIN SHAIN2",
            (CouldNotValidate, 0),
            &[],
            &[],
        ),
        (
            "KDEN KORD",
            "B738/L FL350",
            "BRL245009 SHAIN SHAIN2",
            (Checked, 1),
            &[],
            &[],
        ),
        (
            "KDEN KASE",
            "B738/L",
            "CONNR8 CONNR MMARY MMARY1",
            (Checked, 4),
            &[],
            &[],
        ),
        (
            "KDEN KASE",
            "B738/L",
            "CONNR8 DBL",
            (PreferredRoute, 4),
            &[(KASE, PreferredRoute)],
            &[],
        ),
        (
            "KDEN KGJT",
            "C172/G 110",
            "ROCKI7 EKR",
            (Checked, 2),
            &[(PROP_ALTITUDE, Info)],
            &[],
        ),
        (
            "KDEN KGJT",
            "C172/G 110",
            "DVC HBU",
            (Invalid, 2),
            &[
                (PROPS, Invalid),
                (HYBRID_PROPS, Invalid),
                (PROP_ALTITUDE, Info),
            ],
            &[],
        ),
        // no rule asks for an altitude
        (
            "KDEN KSDL",
            "B738/L FL380",
            "CONNR8 CONNR FLG GABBL3",
            (Checked, 3),
            &[],
            &[],
        ),
        (
            "KDEN KSDL",
            "B738/L FL380",
            "CONNR8 CONNR GUP GABBL3",
            (Invalid, 3),
            &[("zab-zdv/7/phx-satellites", Invalid)],
            &[],
        ),
        (
            "KDEN KPHX",
            "B738/L FL260",
            "CONNR8 CONNR INW BRUSR1",
            (Checked, 2),
            &[],
            &[],
        ),
        (
            "KDEN KPHX",
            "B738/L FL270",
            "CONNR8 CONNR INW BRUSR1",
            (Invalid, 3),
            &[("zab-zdv/7/kphx", Invalid)],
            &[],
        ),
    ];
    for (legs, aircraft, route, (level, checked), findings, set_aside) in rows {
        let verdict = checker.check_once(&plan_of(legs, aircraft, route));
        println!(
            "\n{legs}, {aircraft}: {route}\n{}",
            serde_json::to_string_pretty(&verdict).unwrap()
        );
        let row = format!("{legs}, {aircraft}: {route}");
        assert_eq!(
            (verdict.level, verdict.checked),
            (*level, *checked),
            "{row}"
        );
        let mut found = found(&verdict);
        let mut findings = findings.to_vec();
        // of one level, in the files' order
        found.sort_by_key(|(rule, level)| (*level, *rule));
        findings.sort_by_key(|(rule, level)| (*level, *rule));
        assert_eq!(found, findings, "{row}");
        let aside: Vec<&str> = verdict.set_aside.iter().map(|s| s.rule.as_str()).collect();
        assert_eq!(aside, *set_aside, "{row}");
        assert!(!verdict.findings.iter().any(|f| f.conflict), "{row}");
        assert_eq!(verdict.reason.is_some(), *level == CouldNotValidate);
    }
}

/// Each rule with a requirement of the shipped files: a flight it is for, and a
/// route that breaks it.
pub(super) fn a_flight_for_each_rule() -> BTreeMap<&'static str, [&'static str; 3]> {
    const OTHER: &str = "CONNR8 CONNR ZZZZZ";
    [
        // CONNR8 is no SID of a satellite airport
        ("apa-atct/2-2-1-1/with-rnav", "KAPA KSEA", "C56X/L", OTHER),
        (
            "apa-atct/2-2-1-1/without-rnav",
            "KAPA KSEA",
            "C172/A 110",
            "WNGSS1 WERNR ZZZZZ",
        ),
        ("bjc-atct/2-2-1-1/with-rnav", "KBJC KSEA", "C56X/L", OTHER),
        (
            "bjc-atct/2-2-1-1/without-rnav",
            "KBJC KSEA",
            "C56X/A",
            "WNGSS1 WERNR ZZZZZ",
        ),
        ("cfo-atct/4-2-a-i/with-rnav", "KCFO KSEA", "C56X/L", OTHER),
        (
            "cfo-atct/4-2-a-i/without-rnav",
            "KCFO KSEA",
            "C56X/A",
            "WNGSS1 WERNR ZZZZZ",
        ),
        (
            "cfo-atct/4-2-a-i-1",
            "KCFO KSEA",
            "B350/G 280",
            "WNGSS1 WERNR ZZZZZ",
        ),
        (
            "fnl-atct/4-2-a-i/with-rnav",
            "KFNL KSEA",
            "C172/G 110",
            OTHER,
        ),
        (
            "fnl-atct/4-2-a-i/without-rnav",
            "KFNL KSEA",
            "C56X/A",
            OTHER,
        ),
        ("satellite-d01/8-b-1", "KAPA KSEA", "C56X/L", "DVC ZZZZZ"),
        ("satellite-d01/8-c-1", "KBJC KSEA", "C56X/L", "DVC ZZZZZ"),
        (
            "satellite-d01/8-e-1",
            "KCFO KSEA",
            "C56X/L",
            "PIKES3 PUB ZZZZZ",
        ),
        ("satellite-d01/8-f-1", "KFNL KSEA", "C56X/L", "DVC ZZZZZ"),
        (
            "d01-zdv/6-c-1/satellites-with-rnav",
            "KGXY KSEA",
            "C56X/L",
            OTHER,
        ),
        (
            "d01-zdv/6-c-1/satellites-without-rnav",
            "KGXY KSEA",
            "C172/A 110",
            "WNGSS1 WERNR ZZZZZ",
        ),
        (
            "d01-zdv/6-c-1/klmo",
            "KLMO KSEA",
            "C172/G 110",
            "PIKES3 PUB ZZZZZ",
        ),
        // no RNAV SID serves it
        (
            "d01-zdv/6-c-1/kbkf",
            "KBKF KSEA",
            "C56X/L",
            "WNGSS1 WERNR ZZZZZ",
        ),
        ("ase-zdv/6-a/kase-rnav", "KDEN KASE", "B738/L", OTHER),
        ("ase-zdv/6-a/kril-rnav", "KDEN KRIL", "B738/L", OTHER),
        (
            "ase-zdv/6-a/kase-without-rnav",
            "KEGE KASE",
            "B350/A 280",
            "GYPSM6 RLG",
        ),
        (
            "ase-zdv/6-a/kril-without-rnav",
            "KDEN KRIL",
            "B738/A",
            OTHER,
        ),
        ("ase-atct-tracab/4-1-1-a", "KASE KDFW", "C56X/L", "DBL ALS"),
        ("cpr-atct-tracon/4-2-a-i", "KCPR KSLC", "C56X/L", "OCS"),
        ("cys-d01/5-b-2", "KCYS KDEN", "C56X/L", "CYS V81 GLL"),
        ("cys-d01/5-b-3", "KCYS KFNL", "C172/G 110", "CYS V81 GLL"),
        ("cys-d01/5-b-3-a", "KCYS KAPA", "C172/G 110", "DCT"),
        ("ege-fct/3-2-a-i/with-rnav", "KEGE KDFW", "C56X/L", OTHER),
        (
            "ege-fct/3-2-a-i/without-rnav",
            "KEGE KDFW",
            "C56X/A",
            "BEVVR1 APRES",
        ),
        ("gjt-d01/8-b-1-a", "KGJT KDFW", "C56X/L", "HBU ALS"),
        ("gjt-fct/3-3-a-i", "KGJT KDFW", "C56X/L", "HBU ALS"),
        ("cos-d01/2-a-a-1", "KDEN KCOS", "B738/L", OTHER),
        ("cos-d01/2-a-a-2", "KDEN KFLY", "C172/G 110", OTHER),
        (
            "cos-d01/2-a-c-1/kpub",
            "KPUB KCOS",
            "B738/L",
            "CANYN4 DRAKE",
        ),
        ("cos-d01/2-a-c-1/1v6", "1V6 KCOS", "C172/G 110", "PUB DRAKE"),
        ("cos-d01/2-b-a-1", "KCOS KDEN", "B738/L", "FQF"),
        ("cos-d01/2-b-a-2", "KCOS KDEN", "C172/G 110", "V389 FQF"),
        ("cos-d01/2-b-b-1", "KCOS KAPA", "B738/L", "ADANE V389 FQF"),
        ("cos-d01/2-b-b-2", "KAFF KBJC", "B350/G 250", "CAARS DUNNN6"),
        ("cos-d01/2-b-b-3", "KFLY KAPA", "C172/G 110", "ELLZA"),
        ("cos-d01/2-b-d-1/kpub", "KCOS KPUB", "B738/L", "V83 PUB"),
        ("cos-d01/2-b-d-1/1v6", "KFCS 1V6", "C172/G 110", "DCT"),
        ("cos-zdv/4-c/without-academy", "KCOS KDFW", "B738/L", "LAA"),
        (
            "cos-zdv/4-c/with-academy",
            "KCOS KSLC",
            "C172/G 110 FL120",
            "BASEE DBL",
        ),
        // CONNR8 is a departure these two ask for
        ("d01-zdv/6-c-1/group-a", "KDEN KSEA", "B738/L", "DVC ZZZZZ"),
        (
            "d01-zdv/6-c-1/group-b-c",
            "KDEN KSEA",
            "C172/G 110",
            "DVC ZZZZZ",
        ),
        // for a route that goes this way, by its fix
        (
            "den-atct/2-1-2-a-1/west",
            "KDEN KSEA",
            "B738/L",
            "DVC ZZZZZ",
        ),
        (
            "den-atct/2-1-2-a-1/north",
            "KDEN KSEA",
            "B738/L",
            "LAR ZZZZZ",
        ),
        (
            "den-atct/2-1-2-a-1/east",
            "KDEN KSEA",
            "B738/L",
            "AKO ZZZZZ",
        ),
        (
            "den-atct/2-1-2-a-1/south",
            "KDEN KSEA",
            "B738/L",
            "ALS ZZZZZ",
        ),
        (
            "den-atct/2-1-2-a-2/jets-without-rnav",
            "KDEN KSEA",
            "B738/A",
            OTHER,
        ),
        ("den-atct/2-1-2-a-2/props", "KDEN KSEA", "C172/G 110", OTHER),
        ("den-atct/app-2-table-5/kpub", "KDEN KPUB", "B738/L", OTHER),
        ("pub-atct/3-2-a-i", "KPUB KDEN", "B738/L", "V389 FQF"),
        ("pub-d01/8-b-2-a", "KPUB KDEN", "B738/L", "V389 FQF"),
        ("zab-zdv/7/kphx", "KDEN KPHX", "B738/L FL270", OTHER),
        ("zab-zdv/7/phx-satellites", "KDEN KSDL", "B738/L", OTHER),
        ("zab-zdv/7/kdfw-rnav-jets", "KCOS KDFW", "B738/L", OTHER),
        ("zab-zdv/7/kdfw-others", "KGJT KDFW", "B350/G 280", OTHER),
        ("zab-zdv/7/kskx-rnav", "KDEN KSKX", "B738/L", OTHER),
        ("zab-zdv/7/kskx-without-rnav", "KDEN KSKX", "B738/A", OTHER),
        (
            "zab-zdv/7/kaxx-without-rnav",
            "KDEN KAXX",
            "C172/A 110",
            OTHER,
        ),
        (
            "zdv-preferred-routes/kden-kase",
            "KDEN KASE",
            "B738/L",
            OTHER,
        ),
        (
            "zdv-preferred-routes/kden-klas",
            "KDEN KLAS",
            "B738/L",
            "BAYLR6 ZZZZZ",
        ),
        ("zkc-zdv/att-b/kmci", "KDEN KMCI", "B350/G 280", OTHER),
        ("zkc-zdv/att-b/kstl-rnav-jets", "KDEN KSTL", "B738/L", OTHER),
        ("zkc-zdv/att-b/kstl-others", "KDEN KSTL", "B738/A", OTHER),
        ("zkc-zdv/att-b/kdfw-rnav-jets", "KDEN KDFW", "B738/L", OTHER),
        (
            "zkc-zdv/att-b/kdfw-others",
            "KDEN KDFW",
            "B350/G 280",
            OTHER,
        ),
        ("zkc-zdv/att-b/kokc", "KDEN KOKC", "B738/L", OTHER),
        ("zla-zdv/att-1/klas-jets", "KDEN KLAS", "B738/L", OTHER),
        (
            "zla-zdv/att-1/klas-jets-without-rnav",
            "KDEN KLAS",
            "B738/A",
            OTHER,
        ),
        ("zla-zdv/att-1/klas-props", "KDEN KLAS", "B350/G 280", OTHER),
        (
            "zla-zdv/att-1/klas-props-without-rnav",
            "KDEN KLAS",
            "B350/A 280",
            OTHER,
        ),
        ("zla-zdv/att-1/khnd-jets", "KDEN KHND", "B738/L", OTHER),
        (
            "zla-zdv/att-1/khnd-jets-without-rnav",
            "KDEN KHND",
            "B738/A",
            OTHER,
        ),
        ("zla-zdv/att-1/khnd-props", "KDEN KHND", "C172/G 110", OTHER),
        ("zla-zdv/att-1/kvgt-jets", "KDEN KVGT", "B738/L", OTHER),
        ("zla-zdv/att-1/kvgt-props", "KDEN KVGT", "C172/G 110", OTHER),
        ("zla-zdv/att-1/klax", "KDEN KLAX", "B738/L", OTHER),
        ("zla-zdv/att-1/ksan", "KDEN KSAN", "B738/L", OTHER),
        ("zla-zdv/att-1/kbur-kvny-ksmo", "KDEN KVNY", "B738/L", OTHER),
        ("zlc-zdv/table-2/kslc-jets", "KDEN KSLC", "B738/L", OTHER),
        (
            "zlc-zdv/table-2/kslc-jets-without-rnav",
            "KDEN KSLC",
            "B738/A",
            OTHER,
        ),
        (
            "zlc-zdv/table-2/kslc-props",
            "KDEN KSLC",
            "C172/G 110",
            OTHER,
        ),
        ("zlc-zdv/table-2/kpvu-rnav", "KDEN KPVU", "B738/L", OTHER),
        (
            "zlc-zdv/table-2/kpvu-without-rnav",
            "KDEN KPVU",
            "B738/A",
            OTHER,
        ),
        ("zlc-zdv/table-2/ksfo", "KRAP KSFO", "B738/L", OTHER),
        ("zmp-zdv/att-c/kmsp-rnav-jets", "KDEN KMSP", "B738/L", OTHER),
        ("zmp-zdv/att-c/msp-satellites", "KDEN KSTP", "B738/L", OTHER),
        (
            "zmp-zdv/att-c/koma-koff",
            "KDEN KOFF",
            "B738/L FL110",
            OTHER,
        ),
        ("zmp-zdv/att-c/kord", "KDEN KORD", "B738/L FL240", OTHER),
        (
            "zmp-zdv/att-c/kord-without-rnav",
            "KDEN KORD",
            "B738/A FL240",
            OTHER,
        ),
    ]
    .map(|(rule, legs, aircraft, broken)| (rule, [legs, aircraft, broken]))
    .into()
}

/// Each requirement of the shipped files can be met and broken: by a flight it is
/// for, with each of its sequences and with a route that has none.
#[test]
fn every_shipped_requirement_is_met_by_each_of_its_routes_and_broken_by_another() {
    let flights = a_flight_for_each_rule();
    let checker = shipped();

    let mut in_files = Vec::new();
    for rule in &checker.rules().rules {
        let Effect::Requires(Requirement::Route { at, one_of }) = &rule.effect else {
            assert!(!matches!(rule.effect, Effect::Requires(_)), "{}", rule.id);
            continue;
        };
        in_files.push(rule.id.as_str());
        let Some([legs, aircraft, broken]) = flights.get(rule.id.as_str()) else {
            panic!("{} has no flight in this test", rule.id);
        };
        let judge = |route: &str| {
            let verdict = checker.check_once(&plan_of(legs, aircraft, route));
            let row = format!("{}: {legs}, {aircraft}: {route}: {verdict:#?}", rule.id);
            // the rule is for the flight, and judges it
            assert_eq!(not_applied(&verdict, &rule.id), None, "{row}");
            assert!(
                !verdict.set_aside.iter().any(|s| s.rule == rule.id),
                "{row}"
            );
            let found = verdict.findings.iter().find(|f| f.rule == rule.id);
            assert!(!found.is_some_and(|f| f.conflict), "{row}");
            (found.is_none(), row)
        };
        for sequence in one_of {
            let names = sequence.iter().map(|name| match name {
                Name::Exact(name) => name.clone(),
                Name::Procedure(name) => format!("{name}4"),
            });
            let names = names.collect::<Vec<_>>().join(" ");
            let route = match at {
                _ if names == "DCT" => names,
                At::Start | At::Whole => names,
                At::End | At::Anywhere => format!("CONNR8 CONNR {names}"),
            };
            let (is_met, row) = judge(&route);
            assert!(is_met, "{row}");
        }
        let (is_met, row) = judge(broken);
        assert!(!is_met, "{row}");
    }
    in_files.sort();
    assert_eq!(in_files, flights.keys().copied().collect::<Vec<_>>());
}

/// A SID that a shipped rule asks for at an airport serves it: each one of a rule
/// on the start, for each airport the rule names. DEN#, BKF# and APRES# aren't in
/// the data.
#[test]
fn every_sid_a_shipped_rule_asks_for_serves_the_rules_airports() {
    let checker = shipped();
    let departures = &checker.procedures().unwrap().departures;
    let mut asked = 0;
    for rule in &checker.rules().rules {
        let Effect::Requires(Requirement::Route {
            at: At::Start,
            one_of,
        }) = &rule.effect
        else {
            continue;
        };
        let airports = rule.applies.iter().find_map(|condition| match condition {
            Condition::Departure(airports) => Some(airports),
            _ => None,
        });
        for (airport, names) in airports.expect(&rule.id).iter().cartesian_product(one_of) {
            let Name::Procedure(sid) = &names[0] else {
                continue;
            };
            if ["DEN", "BKF", "APRES"].contains(&sid.as_str()) {
                continue;
            }
            assert!(
                departures[sid].serves(airport),
                "{}: {sid} at {airport}",
                rule.id
            );
            asked += 1;
        }
    }
    assert!(asked > 150, "{asked}");
}

/// Run with `--nocapture` for the list.
#[test]
fn the_shipped_rules_are_in_no_conflict() {
    let checker = shipped();
    let (conflicts, loa_over_sop): (Vec<_>, Vec<_>) = disagreements(checker.rules())
        .into_iter()
        .partition(|found| found.kind == DisagreementKind::Conflict);
    println!("an LOA's rule above an SOP's: {}", loa_over_sop.len());
    for disagreement in &loa_over_sop {
        println!("{}", serde_json::to_string(disagreement).unwrap());
    }
    assert_eq!(conflicts, []);
}

/// A preference is in no document: a finding names its list, and nothing of
/// where it comes from.
#[test]
fn a_finding_on_a_preferred_route_says_nothing_of_its_source() {
    let checker = shipped();
    let verdict = checker.check_once(&plan("KDEN KLAS", "B738/L", "BAYLR6 TEHRU SQIRE RKSTR4"));
    let finding = finding(&verdict, "zdv-preferred-routes/kden-klas");
    assert_eq!(finding.document, "ZDV preferred routes");
    assert_eq!((&finding.section, finding.page), (&None, None));
    assert_eq!(finding.revision, None);
    let file = checker.rules().file("zdv-preferred-routes").unwrap();
    let source = file.source.as_ref().unwrap();
    let text = serde_json::to_string(&verdict).unwrap();
    for part in [&source.statement, &source.by, &source.place] {
        assert!(!text.contains(part), "{part}");
    }
    assert!(!text.contains(&source.on.to_string()));
}

#[test]
fn a_verdict_never_calls_a_route_valid_or_ok() {
    let checkers = [fixtures(), shipped(), checker_of(&[])];
    let mut generator = Generator(7);
    for number in 0..300 {
        let legs = generator.pick(&[
            "KDEN KLAS",
            "KDEN KASE",
            "KSEA KDEN",
            "KDEN KFMM",
            "KFNL KLAS",
        ]);
        let aircraft = generator.pick(&["B738/L", "C172/G", "B738", "ZZZZ/L"]);
        let filed = plan(legs, aircraft, &generator.route());
        let verdict = checkers[number % 3].check_once(&filed);
        let text = serde_json::to_string(&verdict).unwrap().to_lowercase();
        let mut words = text.split(|c: char| !c.is_ascii_alphabetic());
        assert!(
            !words.any(|word| ["valid", "ok", "okay"].contains(&word)),
            "{text}"
        );
    }
}

// Small rules files.

/// A confirmed rule for every flight.
pub(super) fn confirmed(id: &str, requires: Value) -> Value {
    json!({
        "id": id, "applies": {}, "requires": requires, "level": "required",
        "reason": "A test.", "short": "A test", "section": "1", "page": 1, "status": "confirmed",
        "confirmed": {"by": "test", "on": "2026-12-21", "story": "test"},
    })
}

pub(super) fn file(name: &str, kind: &str, rules: &[Value]) -> (String, String) {
    file_with(name, kind, rules, json!({}))
}

pub(super) fn file_with(name: &str, kind: &str, rules: &[Value], more: Value) -> (String, String) {
    let mut file = json!({
        "document": format!("{name} (made up)"), "kind": kind, "effective": "2026-01-01",
        "read_on": "2026-01-01", "rules": rules,
    });
    for (field, value) in more.as_object().unwrap() {
        file[field] = value.clone();
    }
    (name.to_string(), file.to_string())
}
