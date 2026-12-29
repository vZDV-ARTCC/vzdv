//! Tests of the cruise altitude's part of a verdict, on the shipped rules and airports.

use super::{
    altitude::{self, tests::shipped as airports},
    check::{Checker, Finding, Plan, Verdict, VerdictLevel, altitude_text},
    check_tests::{checker_of, confirmed, file, plan_of, shipped},
};
use itertools::Itertools;
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc};

fn with_airports() -> Checker {
    shipped().with_airports(Some(airports()))
}

/// One route rule, for KDEN to KSEA only, and none on an altitude.
fn of_one_rule() -> Checker {
    let route = json!({"route": {"at": "start", "one_of": [["CYS"]]}});
    let mut rule = confirmed("x/1", route);
    rule["applies"] = json!({"departure": ["KDEN"], "arrival": ["KSEA"]});
    checker_of(&[file("x", "SOP", &[rule])])
}

/// Why the direction of flight was not looked at.
fn not_applied(verdict: &Verdict) -> Option<&str> {
    let mut listed = verdict.not_applied.iter();
    let listed = listed.find(|listed| listed.rule == altitude::RULE)?;
    Some(&listed.reason)
}

/// The findings on the altitude.
fn on_altitude(verdict: &Verdict) -> Vec<&Finding> {
    let findings = verdict.findings.iter();
    findings.filter(|f| !f.instead_ft.is_empty()).collect()
}

const TO_KLAS: &str = "CONNR8 WERNR ZAKRY CHESZ TYEGR CHOWW4";
const TO_KORD: &str = "CONNR8 CONNR IRK SHAIN SHAIN2";

#[test]
fn an_altitude_that_is_wrong_for_the_direction_is_one_finding() {
    let checker = with_airports();
    for (legs, route, wrong, instead, right, course, altitudes) in [
        (
            "KDEN KLAS",
            TO_KLAS,
            "FL350",
            [34_000, 36_000],
            "FL340",
            "241",
            "an even thousand up to FL400, then FL430, FL470 and so on",
        ),
        (
            "KDEN KORD",
            TO_KORD,
            "FL360",
            [35_000, 37_000],
            "FL350",
            "68",
            "an odd thousand up to FL410, then FL450, FL490 and so on",
        ),
    ] {
        let check =
            |filed: &str| checker.check_once(&plan_of(legs, &format!("B738/L {filed}"), route));
        let verdict = check(wrong);
        assert_eq!(verdict.level, VerdictLevel::Invalid);
        assert_eq!(
            verdict.findings,
            [Finding {
                level: VerdictLevel::Invalid,
                reason: format!(
                    "On a magnetic course of {course} degrees an IFR flight cruises at {altitudes}."
                ),
                short: Some("Wrong altitude for direction".to_string()),
                expected: instead.map(altitude_text).join(" or "),
                filed: Some(wrong.to_string()),
                marks: Vec::new(),
                instead_ft: instead.to_vec(),
                rule: "jo-7110.65/4-5-2".to_string(),
                document: "FAA JO 7110.65".to_string(),
                revision: None,
                section: Some("4-5-2; TBL 4-5-1".to_string()),
                page: None,
                conflict: false,
            }]
        );
        assert_eq!(not_applied(&verdict), None);
        // there is no other route to offer for it
        assert_eq!((verdict.suggestion, verdict.no_suggestion), (None, None));

        let verdict = check(right);
        assert_eq!(verdict.findings, []);
        assert_eq!(verdict.level, VerdictLevel::Checked, "{verdict:#?}");
        assert_eq!(not_applied(&verdict), None);
    }
}

#[test]
fn where_the_direction_cannot_be_told_there_is_no_finding_but_the_reason() {
    let checker = of_one_rule().with_airports(Some(airports()));
    let plain = of_one_rule();
    let near_south = "the course of 174 degrees magnetic is within 10 degrees of north or south";
    for (legs, filed, reason) in [
        ("KDEN KCOS", "340", Some(near_south)),
        ("KDEN KCOS", "350", Some(near_south)),
        ("KDEN KLAS", "", Some("no altitude filed")),
        (
            "KDEN KLAS",
            "VFR",
            Some("the filed altitude VFR is not a clear one"),
        ),
        (
            "KDEN KLAS",
            "ABC",
            Some("the filed altitude ABC is not a clear one"),
        ),
        (
            "KDEN KLAS",
            "350B370",
            Some("the filed altitude 350B370 is not a clear one"),
        ),
        (
            "KDEN ZZZZ",
            "350",
            Some("ZZZZ is not in the list of airports"),
        ),
        (
            "ZZZZ KDEN",
            "350",
            Some("ZZZZ is not in the list of airports"),
        ),
        ("KDEN ", "350", Some("no arrival filed")),
        (
            "KLAX KJFK",
            "350",
            Some("neither KLAX nor KJFK is one of ZDV's"),
        ),
        ("KDEN KLAS", "340", None),
        // up to 3,000 ft above KDEN
        ("KDEN KLAS", "070", None),
    ] {
        let filed = Plan {
            altitude: filed.to_string(),
            ..plan_of(legs, "B738/L", "DVC")
        };
        let verdict = checker.check_once(&filed);
        assert_eq!(verdict.findings, [], "{filed:?}");
        assert_eq!(verdict.level, VerdictLevel::CouldNotValidate);
        assert_eq!(not_applied(&verdict), reason, "{filed:?}");
        // what is said of the route stays
        assert_eq!(verdict.reason, plain.check_once(&filed).reason);

        for rules in ["VFR", "V", ""] {
            let vfr = Plan {
                flight_rules: rules.to_string(),
                ..filed.clone()
            };
            let verdict = checker.check_once(&vfr);
            assert_eq!((verdict.findings, verdict.not_applied), (vec![], vec![]));
        }
    }
}

#[test]
fn a_right_altitude_validates_no_route_and_a_wrong_one_is_invalid_without_a_rule() {
    let checker = of_one_rule().with_airports(Some(airports()));
    let check = |legs: &str, altitude: &str, route: &str| {
        checker.check_once(&plan_of(legs, &format!("B738/L FL{altitude}"), route))
    };
    let uncovered = Some("No confirmed rule covers KDEN to KLAS.");
    let right = check("KDEN KLAS", "340", "DVC");
    assert_eq!(right.level, VerdictLevel::CouldNotValidate);
    assert_eq!((right.checked, right.reason.as_deref()), (0, uncovered));
    let wrong = check("KDEN KLAS", "350", "DVC");
    assert_eq!(wrong.level, VerdictLevel::Invalid);
    assert_eq!((wrong.checked, wrong.reason.as_deref()), (0, uncovered));
    assert_eq!(on_altitude(&wrong).len(), 1);
    // also without a route
    let wrong = check("KDEN KLAS", "350", "");
    assert_eq!(wrong.level, VerdictLevel::Invalid);
    assert_eq!(wrong.reason.as_deref(), Some("The filed route is empty."));

    // the route's rule met and broken, each with a wrong altitude
    let met = check("KDEN KSEA", "350", "CYS");
    assert_eq!((met.level, met.checked), (VerdictLevel::Invalid, 1));
    assert_eq!((met.findings.len(), met.reason), (1, None));
    let both = check("KDEN KSEA", "350", "DVC");
    let rules: Vec<_> = both.findings.iter().map(|f| f.rule.as_str()).collect();
    assert_eq!(rules, ["x/1", altitude::RULE]);
}

#[test]
fn a_broken_route_rule_and_a_wrong_altitude_each_have_their_own_suggestion_and_source() {
    let checker = with_airports();
    let verdict = checker.check_once(&plan_of("KDEN KDRO", "B738/L FL350", "DVC"));
    assert_eq!(verdict.level, VerdictLevel::Invalid);
    let suggested = verdict.suggestion.as_ref().map(|route| &*route.route);
    assert_eq!(suggested, Some("BAYLR6 TEHRU DVC"));
    let [route, _, altitude] = &verdict.findings[..] else {
        panic!("{verdict:#?}");
    };
    assert_eq!((&*route.document, &route.instead_ft), ("D01-ZDV", &vec![]));
    assert_eq!(altitude.document, altitude::DOCUMENT);
    assert_eq!(altitude.instead_ft, [34_000, 36_000]);
}

/// What the check says of the route and the route it offers are the same with every
/// altitude: with a right, a wrong and an unclear one, and as without the check.
#[test]
fn the_altitude_changes_nothing_that_is_said_of_the_route() {
    let (plain, checker) = (shipped(), with_airports());
    for (legs, aircraft, route) in [
        ("KDEN KDRO", "B738/L", "DVC"),
        ("KDEN KLAS", "B738/L", TO_KLAS),
        ("KDEN KCOS", "B738/L", "DVC"),
        ("KDEN KCOS", "B738/L", "LUFSE V389 ADANE BRK"),
        ("KCOS KDEN", "C172/G 110", "DVC"),
        ("KPUB KDEN", "B738/L", "PUB"),
        ("KGXY KLAS", "B738/L", "DVC J60 HEC"),
    ] {
        for altitude in ["110", "120", "340", "350", "ABC"] {
            let plan = Plan {
                altitude: altitude.to_string(),
                ..plan_of(legs, aircraft, route)
            };
            let (without, with) = (plain.check_once(&plan), checker.check_once(&plan));
            assert_eq!(with.checked, without.checked);
            assert_eq!(with.reason, without.reason);
            assert_eq!(with.suggestion, without.suggestion);
            assert_eq!(with.no_suggestion, without.no_suggestion);
            let of_route = with.findings.iter().filter(|f| f.instead_ft.is_empty());
            assert_eq!(
                of_route.collect::<Vec<_>>(),
                Vec::from_iter(&without.findings)
            );
            if on_altitude(&with).is_empty() {
                assert_eq!(with.level, without.level);
            }
        }
    }
}

const COS: &str = "COS-D01";
const PUB: &str = "PUB-D01";
const CYS: &str = "CYS-D01";

/// The altitudes that an LOA gives a city pair: a flight, those the check accepts, and
/// others with what is suggested instead and where the LOA says it.
#[test]
fn an_loas_altitude_for_a_city_pair_is_above_the_direction_of_flight() {
    type Wrong = &'static [(&'static str, &'static [u32])];
    type Source = (&'static str, &'static str, u32);
    type Row = (
        &'static str,
        &'static str,
        &'static [&'static str],
        Wrong,
        Source,
    );
    let checker = with_airports();
    let table: &[Row] = &[
        // north and south odd, by the owner's word and the LOA
        (
            "KDEN KCOS",
            "B738/L",
            &["110"],
            &[("120", &[11_000]), ("090", &[11_000]), ("340", &[11_000])],
            (COS, "2.A.a.1", 4),
        ),
        (
            "KDEN KCOS",
            "DH8D/L",
            &["110"],
            &[("120", &[11_000])],
            (COS, "2.A.a.1", 4),
        ),
        (
            "KDEN KCOS",
            "PC12/L 270",
            &["110"],
            &[("120", &[11_000])],
            (COS, "2.A.a.1", 4),
        ),
        (
            "KDEN KCOS",
            "C172/G 110",
            &["090"],
            &[("110", &[9_000]), ("080", &[9_000])],
            (COS, "2.A.a.2", 4),
        ),
        (
            "KCOS KDEN",
            "B738/L",
            &["130"],
            &[("120", &[13_000]), ("140", &[13_000]), ("110", &[13_000])],
            (COS, "2.B.a.1", 5),
        ),
        (
            "KCOS KDEN",
            "C172/G 110",
            &["100"],
            &[("130", &[10_000]), ("090", &[10_000])],
            (COS, "2.B.a.2", 5),
        ),
        (
            "KCOS KPUB",
            "B738/L",
            &["100"],
            &[("080", &[10_000]), ("110", &[10_000])],
            (COS, "2.B.d.1", 6),
        ),
        (
            "KCOS KPUB",
            "C172/G 110",
            &["080", "100"],
            &[("090", &[8_000, 10_000])],
            (COS, "2.B.d.1", 6),
        ),
        (
            "KPUB KCOS",
            "B738/L",
            &["090"],
            &[("100", &[9_000]), ("110", &[9_000])],
            (PUB, "8.b.(3)(a)", 4),
        ),
        (
            "KPUB KDEN",
            "C172/G 110",
            &["100"],
            &[("120", &[10_000])],
            (PUB, "8.b.(3)(b)", 4),
        ),
        (
            "KPUB KDEN",
            "PC12/L 270",
            &["110"],
            &[("120", &[11_000])],
            (PUB, "8.b.(3)(c)", 4),
        ),
        (
            "KPUB KDEN",
            "B738/L",
            &["150"],
            &[("140", &[15_000]), ("110", &[15_000])],
            (PUB, "8.b.(3)(e)", 4),
        ),
        (
            "KCYS KDEN",
            "B738/L",
            &["120"],
            &[("130", &[12_000]), ("170", &[12_000])],
            (CYS, "5.b.(1)", 2),
        ),
    ];
    for (legs, aircraft, right, wrong, (document, section, page)) in table {
        let check =
            |filed: &str| checker.check_once(&plan_of(legs, &format!("{aircraft} FL{filed}"), "X"));
        let instead_of_direction = format!("{document} {section} gives the altitude");
        for filed in *right {
            let verdict = check(filed);
            assert_eq!(on_altitude(&verdict), Vec::<&Finding>::new(), "{legs}");
            assert_eq!(not_applied(&verdict), Some(&*instead_of_direction));
        }
        for (filed, instead) in *wrong {
            let verdict = check(filed);
            assert_eq!(verdict.level, VerdictLevel::Invalid);
            let [finding] = on_altitude(&verdict)[..] else {
                panic!("{legs} at {filed}: {verdict:#?}");
            };
            assert_eq!(finding.instead_ft, *instead, "{legs} at {filed}");
            assert_eq!(
                (&*finding.document, finding.section.as_deref(), finding.page),
                (*document, Some(*section), Some(*page))
            );
            let short = format!("Wrong altitude for {}", legs.replace(' ', " to "));
            assert_eq!(finding.short.as_ref(), Some(&short));
            assert_eq!(not_applied(&verdict), Some(&*instead_of_direction));
        }
    }
}

/// Where an LOA gives only a limit, the direction of flight counts inside it.
#[test]
fn inside_an_loas_limit_the_direction_counts() {
    let checker = with_airports();
    for (legs, filed, instead) in [
        // 348 degrees: even
        ("KPUB KDEN", "160", &[][..]),
        ("KPUB KDEN", "170", &[16_000, 18_000]),
        ("KPUB KDEN", "155", &[16_000]),
        // 168 degrees: odd
        ("KCYS KDEN", "110", &[]),
        ("KCYS KDEN", "100", &[9_000, 11_000]),
        ("KCYS KDEN", "115", &[11_000]),
    ] {
        let verdict = checker.check_once(&plan_of(legs, &format!("B738/L FL{filed}"), "X"));
        let found = on_altitude(&verdict);
        let found: Vec<_> = { found.iter() }
            .map(|finding| (finding.document.as_str(), &finding.instead_ft[..]))
            .collect();
        let expected =
            Vec::from_iter((!instead.is_empty()).then_some((altitude::DOCUMENT, instead)));
        assert_eq!(found, expected, "{legs} at {filed}");
        assert_eq!(not_applied(&verdict), None);
    }
}

/// No flight has two altitudes given, and a group that can't be told gives none.
#[test]
fn an_loas_altitude_that_may_be_for_the_flight_leaves_the_direction_out() {
    let checker = with_airports();
    // a propeller aircraft without a true airspeed
    let verdict = checker.check_once(&plan_of("KDEN KCOS", "C172/G FL120", "X"));
    assert_eq!(on_altitude(&verdict), Vec::<&Finding>::new());
    let unknown = ["cos-d01/2-a-a-1/altitude", "cos-d01/2-a-a-2/altitude"];
    for rule in unknown.into_iter().chain([altitude::RULE]) {
        let listed = verdict.not_applied.iter().find(|n| n.rule == rule);
        assert_eq!(listed.unwrap().reason, "no filed true airspeed");
    }
    // the same flight of a type that isn't in the list
    let verdict = checker.check_once(&plan_of("KPUB KDEN", "ZZZZ/L FL110", "X"));
    assert_eq!(on_altitude(&verdict), Vec::<&Finding>::new());
    let unknown = Some("aircraft type ZZZZ is not in the aircraft list");
    assert_eq!(not_applied(&verdict), unknown);
    // and one from there without an altitude
    let verdict = checker.check_once(&plan_of("KPUB KCOS", "B738/L FL", "X"));
    assert_eq!(not_applied(&verdict), Some("no altitude filed"));
}

#[test]
fn an_advised_altitude_is_a_warning_and_a_drafts_is_none() {
    let check = |changes: Value| {
        let mut rule = json!({
            "id": "x/1", "applies": {}, "cruise": {"one_of_ft": [9000, 11000]}, "level": "advised",
            "reason": "A test.", "section": "1", "page": 1, "status": "confirmed",
            "confirmed": {"by": "test", "on": "2026-12-28", "story": "test"},
        });
        for (field, value) in changes.as_object().unwrap() {
            rule[field] = value.clone();
        }
        let checker = checker_of(&[file("x", "SOP", &[rule])]).with_airports(Some(airports()));
        assert_eq!(checker.rules().problems, []);
        checker.check_once(&plan_of("KDEN KLAS", "B738/L FL340", "X"))
    };
    let verdict = check(json!({}));
    assert_eq!(verdict.level, VerdictLevel::Warning);
    assert_eq!(verdict.findings[0].expected, "9,000 ft or 11,000 ft");
    let verdict = check(json!({"cruise": {"max_ft": 9000}}));
    assert_eq!(verdict.findings[0].expected, "At or below 9,000 ft");
    let verdict = check(json!({"cruise": {"min_ft": 35000}}));
    assert_eq!(verdict.findings[0].expected, "At or above FL350");
    let verdict = check(json!({"status": "draft"}));
    assert_eq!(verdict.level, VerdictLevel::CouldNotValidate);
    assert_eq!((verdict.findings, verdict.not_applied), (vec![], vec![]));
}

#[test]
fn a_plan_that_is_checked_twice_is_evaluated_once_and_without_the_file_not_for_its_altitude() {
    let checker = with_airports();
    let plans = [
        plan_of("KDEN KLAS", "B738/L FL350", TO_KLAS),
        plan_of("KDEN KCOS", "B738/L FL120", "DVC"),
    ];
    let first = checker.check_all(&plans);
    let second = checker.check_all(&plans);
    assert_eq!(checker.evaluations(), 2);
    assert!(first.iter().zip(&second).all(|(a, b)| Arc::ptr_eq(a, b)));
    assert!(first.iter().all(|verdict| on_altitude(verdict).len() == 1));

    // the file is part of the version
    let plain = shipped();
    assert_ne!(plain.version(), checker.version());
    assert_eq!(first[0].rules_version, checker.version());
    let without = shipped().with_airports(None);
    assert_eq!(without.version(), plain.version());
    let verdict = without.check_once(&plans[0]);
    assert_eq!(verdict.level, VerdictLevel::Checked);
    assert_eq!(verdict.not_applied, []);
    // and without rules nothing is known of the altitudes the LOAs give
    let no_rules = Checker::default().with_airports(Some(airports()));
    let verdict = no_rules.check_once(&plans[0]);
    assert_eq!(verdict.reason.as_deref(), Some("No rules loaded."));
    assert_eq!((verdict.findings, verdict.not_applied), (vec![], vec![]));
}

/// Between the airports of a feed and the pairs of the LOAs, at every altitude: the check
/// finds nothing against what it suggests.
#[test]
fn every_suggested_altitude_is_right() {
    let plans = include_str!("../../testdata/vatsim-plans-2026-12-27.json");
    let plans: Vec<[String; 7]> = serde_json::from_str(plans).unwrap();
    let of_feed = plans.into_iter().map(|[from, to, ..]| (from, to));
    let of_loas = [
        "KDEN KCOS",
        "KCOS KDEN",
        "KCOS KPUB",
        "KPUB KCOS",
        "KPUB KDEN",
        "KCYS KDEN",
    ];
    let of_loas = of_loas.map(|legs| (legs[..4].to_string(), legs[5..].to_string()));
    let checker = with_airports();
    let mut suggested = 0;
    for (departure, arrival) in of_feed.chain(of_loas).collect::<HashSet<_>>() {
        for (hundreds, aircraft) in (70..=500).step_by(15).cartesian_product(["B738", "C172"]) {
            let at = |hundreds: u32| Plan {
                altitude: format!("{hundreds:03}"),
                true_airspeed: "200".to_string(),
                ..plan_of(&format!("{departure} {arrival}"), aircraft, "X")
            };
            let verdict = checker.check_once(&at(hundreds));
            for finding in on_altitude(&verdict) {
                for feet in &finding.instead_ft {
                    suggested += 1;
                    let again = checker.check_once(&at(feet / 100));
                    let found = on_altitude(&again);
                    assert_eq!(found, Vec::<&Finding>::new(), "{verdict:#?}");
                }
            }
        }
    }
    assert!(suggested > 1_000, "{suggested}");
}
