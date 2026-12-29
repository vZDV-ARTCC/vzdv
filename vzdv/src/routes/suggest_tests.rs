//! Tests of the suggested routes, on the shipped rules and procedures.

use super::{
    check::{Checker, Plan, Verdict, VerdictLevel},
    check_tests::{
        a_flight_for_each_rule, aircraft, checker_of, confirmed, file, ids, plan_of, procedures,
        shipped,
    },
    excerpt::LEFT_OUT,
};
use itertools::Itertools;
use serde_json::{Value, json};

/// `CONNR8 CONNR *IRK* SHAIN2`: a changed part between stars. Or why there is no
/// route: `none: 20 SIDs fit`.
fn suggested(verdict: &Verdict) -> String {
    match (&verdict.suggestion, &verdict.no_suggestion) {
        (Some(suggestion), None) => {
            let parts = suggestion.parts.iter().map(|part| match part.changed {
                true => format!("*{}*", part.text),
                false => part.text.clone(),
            });
            parts.collect::<Vec<_>>().join(" ")
        }
        (None, Some(accepted)) => format!("none: {accepted}"),
        (None, None) => String::new(),
        both => panic!("a route and none: {both:?}"),
    }
}

/// A flight, its route and what is suggested.
const TABLE: &[[&str; 4]] = &[
    ["KDEN KDRO", "B738/L", "DVC", "*BAYLR6* *TEHRU* DVC"],
    ["KDEN KDRO", "B738/A", "DVC", "*ROCKI7* DVC"],
    ["KDEN KDRO", "BE20/A", "DVC", "*ROCKI7* DVC"],
    ["KDEN KDRO", "C172/G", "DVC", "*ROCKI7* DVC"],
    ["KDEN KDRO", "B738/L", "MTJ", "*BAYLR6* *TEHRU* MTJ"],
    ["KDEN KDRO", "B738/L", "HBU", "*BAYLR6* HBU"],
    ["KDEN KDRO", "B738/L", "DBL", "*CONNR8* *CONNR* DBL"],
    ["KDEN KDRO", "B738/L", "EKR", "*ZIMMR4* *ZIMMR* EKR"],
    // on no transition: the fix where the SID ends
    ["KDEN KDRO", "B738/L", "OAL", "*COORZ7* *COORZ* OAL"],
    ["KDEN KDRO", "B738/L", "AKO", "*EEONS8* *WYNDM* AKO"],
    ["KDEN KDRO", "B738/L", "ROCKI7 DVC", "*BAYLR6* *TEHRU* DVC"],
    ["KDEN KDRO", "B738/L", "SMMUR2 DVC", "*BAYLR6* *TEHRU* DVC"],
    ["KDEN KDRO", "B738/A", "BAYLR6 TEHRU DVC", "*ROCKI7* DVC"],
    [
        "KDEN KPHX",
        "B738/L FL350",
        "DCT DVC DCT GUP DCT PXR",
        "*BAYLR6* *TEHRU* DVC GUP *EAGUL6*",
    ],
    [
        "KDEN KLAS",
        "B738/L",
        "CONNR8 WERNR ZAKRY CHESZ GGAPP CHOWW4",
        "CONNR8 WERNR ZAKRY CHESZ *TYEGR* CHOWW4",
    ],
    [
        "KDEN KLAS",
        "B738/L",
        "ROCKI7 EKR J60 HEC CHOWW4",
        "*CONNR8* *WERNR* *ZAKRY* *CHESZ* *TYEGR* CHOWW4",
    ],
    [
        "KDEN KLAS",
        "B738/L",
        "SMMUR2 HBU",
        "*CONNR8* *WERNR* *ZAKRY* *CHESZ* *TYEGR* *CHOWW4*",
    ],
    [
        "KDEN KLAS",
        "B738/L",
        "DVC",
        "*CONNR8* *WERNR* *ZAKRY* *CHESZ* *TYEGR* *CHOWW4*",
    ],
    [
        "KDEN KLAS",
        "B738/L",
        "BAYLR6 TEHRU SQIRE RKSTR4",
        "*CONNR8* *WERNR* *ZAKRY* *CHESZ* *TYEGR* *CHOWW4*",
    ],
    [
        "KDEN KLAS",
        "B738/A",
        "DVC PGS ISHEE2",
        "*ROCKI7* DVC PGS ISHEE2",
    ],
    [
        "KDEN KLAS",
        "B738/A",
        "DVC",
        "none: PGA BLAID2 or PGS ISHEE2 last",
    ],
    [
        "KDEN KASE",
        "CRJ7/L",
        "COORZ6 COORZ DBL",
        "*CONNR8* *CONNR* *MMARY* *MMARY1*",
    ],
    ["KDEN KASE", "DH8D/G", "COORZ6 COORZ DBL", "*ROCKI7* DBL"],
    [
        "KDEN KCOS",
        "B738/L",
        "SLEEK2 SLEEK",
        "*LUFSE* *V389* *ADANE* *BRK*",
    ],
    [
        "KDEN KPUB",
        "B738/L",
        "SLEEK2 SLEEK PUB",
        "*LUFSE* *V389* PUB",
    ],
    [
        "KDEN KORD",
        "B738/L FL350",
        "CONNR8 CONNR IRK WYNDE SHAIN SHAIN2",
        "CONNR8 CONNR IRK SHAIN2",
    ],
    [
        "KDEN KSTP",
        "B738/L",
        "CHUWY1 CHUWY HANKI ENCEE4",
        "CHUWY1 CHUWY HANKI *ENCEE* *ENCEE3*",
    ],
    [
        "KDEN KMCI",
        "B738/L",
        "EEONS8 HCT",
        "EEONS8 HCT *DPEAK* *JSONN4*",
    ],
    [
        "KDEN KMSP",
        "A359/L",
        "CHUWY1 CHUWY TECUD SSWAN TORGY4",
        "none: J114 FSD SSWAN TORGY4 last",
    ],
    [
        "KDEN KSLC",
        "B738/L",
        "ZIMMR4 ZIMMR EKR",
        "none: 8 routes fit",
    ],
    ["KDEN KDRO", "B738/L", "ZZZZZ", "none: 20 SIDs fit"],
    // more than one point of the SID that goes
    [
        "KDEN KDRO",
        "B738/A",
        "COORZ7 MOLSN COORZ DBL",
        "*ROCKI7* DBL",
    ],
    // the owner's example: the preferred route, whole
    [
        "KDEN KASE",
        "B737/L",
        "CONNR8 DBL",
        "CONNR8 *CONNR* *MMARY* *MMARY1*",
    ],
    // the one transition with CONNR
    [
        "KDEN KDRO",
        "B738/A",
        "CONNR8 CONNR ZZZZZ",
        "*ROCKI7* *DBL* ZZZZZ",
    ],
    ["KDEN KDRO", "B738/A", "CONNR8 CONNR", "*ROCKI7* *DBL*"],
    // it goes to PUB, which is filed
    [
        "KDEN KDRO",
        "B738/A",
        "DRAKE V83 PUB/N0450F350 ALS",
        "*PIKES3* PUB/N0450F350 ALS",
    ],
    // no airway may lose its start
    [
        "KDEN KDRO",
        "B738/A",
        "CONNR8 CONNR J60 HEC",
        "none: ROCKI7 with transition DBL",
    ],
    [
        "KDEN KDRO",
        "B738/L",
        "TUULO J60 HEC",
        "none: BAYLR6 with transition HBU or TEHRU",
    ],
    // on two transitions of a SID without an end, and of one with an end
    [
        "KDEN KDRO",
        "B738/A",
        "BAYLR6 TEHRU ZZZZZ",
        "none: ROCKI7 with transition DVC or MTJ",
    ],
    [
        "KDEN KDRO",
        "B738/L",
        "BOBBA ZZZZZ",
        "*BAYLR6* *BAYLR* BOBBA ZZZZZ",
    ],
    // a new end leaves the transition there
    [
        "KDEN KLAS",
        "B738/A",
        "DVC BLAID2",
        "*ROCKI7* DVC *PGA* BLAID2",
    ],
    // the direct flight, and a filed route that goes for it
    ["KCOS KDEN", "C182/G 150 FL090", "ADANE V389 FQF", "*DCT*"],
    // a SID of radar vectors, before the route as filed, or in place of its SID
    ["KPUB KDRO", "B738/L", "V83 ALS", "*CANYN4* V83 ALS"],
    [
        "KPUB KDRO",
        "B738/L",
        "DCT ALS DCT ABQ/N0450F350",
        "*CANYN4* ALS DCT ABQ/N0450F350",
    ],
    [
        "KPUB KDRO",
        "B738/L",
        "PIKES3 PUB V83 ALS",
        "*CANYN4* PUB V83 ALS",
    ],
    ["KPUB KDRO", "B738/L", "DCT", "*CANYN4*"],
    ["KPUB KDEN", "B738/L", "LANDR2", "*CANYN4* LANDR2"],
    // the departure gate on the shortest way, and what is filed behind it
    ["KCOS KDFW", "B738/L", "DCT", "*BRESH*"],
    ["KCOS KLAS", "B738/L", "DVC J60 HEC", "*PUB* DVC J60 HEC"],
    [
        "KCOS KICT",
        "B738/L",
        "HGO V108 GLD",
        "*JEWLS* HGO V108 GLD",
    ],
    [
        "KCOS KORD",
        "B738/L",
        "COS5 BRK V108 GLD OBH FYTTE8",
        "*COS6* *JEWLS* GLD OBH FYTTE8",
    ],
    [
        "KCOS KORD",
        "B738/L",
        "ZIMMR4 GLD OBH FYTTE8",
        "*JEWLS* GLD OBH FYTTE8",
    ],
    ["KCOS KCYS", "B738/L", "BRK V81 CYS", "*FQF* CYS"],
    // a propeller aircraft has one gate more, up to 17,000 ft
    ["KCOS KSLC", "B350/G 250 FL170", "DBL", "*STAMY* DBL"],
    ["KCOS KSLC", "B350/G 250 FL180", "STAMY DBL", "*FQF* DBL"],
    // nothing behind the gate has a known place
    ["KCOS KJFK", "B738/L", "DCT", "none: 8 routes fit"],
];

/// The flights of vzdv-work#145: a jet, a turboprop and a piston to KDEN, to KAPA and
/// beyond ZDV. Each flight, a route that is accepted, one that isn't, and what is
/// suggested for that.
const FROM_KCOS_AND_KPUB: &[[&str; 5]] = &[
    [
        "KCOS KDEN",
        "B738/L",
        "ADANE V389 LUFSE JEFEL FQF",
        "FQF",
        "*ADANE* *V389* *LUFSE* *JEFEL* FQF",
    ],
    [
        "KCOS KDEN",
        "B350/G 250 FL130",
        "COS6 ADANE V389 LUFSE DCT JEFEL DCT FQF",
        "DCT",
        "*ADANE* *V389* *LUFSE* *JEFEL* *FQF*",
    ],
    ["KCOS KDEN", "C182/G 150 FL090", "DCT", "V389 FQF", "*DCT*"],
    [
        "KCOS KAPA",
        "B738/L",
        "CAARS DUNNN6",
        "ADANE V389 FQF",
        "*ELLZA*",
    ],
    [
        "KCOS KAPA",
        "B350/G 250 FL120",
        "ELLZA",
        "CAARS DUNNN6",
        "*ELLZA*",
    ],
    ["KCOS KAPA", "C182/G 150 FL090", "DCT", "ELLZA", "*DCT*"],
    ["KCOS KDFW", "B738/L", "JEWLS LAA", "LAA", "*JEWLS* LAA"],
    [
        "KCOS KPHX",
        "B350/G 250 FL230",
        "V83 PUB ALS",
        "STAMY DCT ALS",
        "*PUB* ALS",
    ],
    [
        "KCOS KSLC",
        "C182/G 150 FL120",
        "BRK V108 STAMY DCT DBL",
        "BASEE DBL",
        "*STAMY* BASEE DBL",
    ],
    [
        "KPUB KDEN",
        "B738/L",
        "CANYN4 V389 FQF",
        "V389 FQF",
        "*CANYN4* V389 FQF",
    ],
    [
        "KPUB KAPA",
        "B350/G 250 FL120",
        "CANYN4 DRAKE",
        "DRAKE",
        "*CANYN4* DRAKE",
    ],
    ["KPUB KDFW", "C182/G 150 FL090", "CANYN4", "DCT", "*CANYN4*"],
    [
        "KPUB KCOS",
        "B738/L",
        "CANYN4 V389 DRAKE",
        "DRAKE",
        "*CANYN4* *V389* DRAKE",
    ],
];

/// The accepted route is Checked; the other one is Invalid with one route, which is
/// Checked when the same flight files it. Under VFR nothing is said of either.
#[test]
fn the_flights_from_kcos_and_kpub_get_the_routes_of_their_documents() {
    let checker = shipped();
    for [legs, aircraft, accepted, broken, expected] in FROM_KCOS_AND_KPUB {
        let of = |route: &str| {
            let plan = plan_of(legs, aircraft, route);
            let verdict = checker.check_once(&plan);
            print(&plan, &verdict);
            let vfr = checker.check_once(&Plan {
                flight_rules: "VFR".to_string(),
                ..plan
            });
            assert_eq!(vfr.level, VerdictLevel::Vfr);
            assert_eq!((vfr.findings, vfr.suggestion), (vec![], None));
            verdict
        };
        let row = format!("{legs} {aircraft}");
        assert_eq!(of(accepted).level, VerdictLevel::Checked, "{row}");
        let verdict = of(broken);
        assert_eq!(verdict.level, VerdictLevel::Invalid, "{row}");
        assert_eq!(suggested(&verdict), *expected, "{row}");
        let suggestion = verdict.suggestion.unwrap();
        assert!(suggestion.revision_known, "{row}");
        assert_eq!(of(&suggestion.route).level, VerdictLevel::Checked, "{row}");
    }
}

/// A flight from another airport with rules of its own, its route, the verdict and
/// what is suggested: a route that its documents accept, and one or two they don't.
const FROM_THE_OTHER_AIRPORTS: &[(&str, &str, &str, VerdictLevel, &str)] = {
    use VerdictLevel::{Checked, Invalid, PreferredRoute};
    &[
        ("KGJT KDFW", "C56X/L", "GRAND2 HBU ALS", Checked, ""),
        (
            "KGJT KDFW",
            "C56X/L",
            "HBU ALS",
            Invalid,
            "*GRAND2* HBU ALS",
        ),
        (
            "KGJT KDFW",
            "C56X/L",
            "JNC1 JNC HBU ALS",
            Invalid,
            "*GRAND2* JNC HBU ALS",
        ),
        ("KGJT KSLC", "C172/A 110", "DCT", Invalid, "*GRAND2*"),
        ("KASE KDFW", "C56X/L", "LINDZ1 DBL ALS", Checked, ""),
        (
            "KASE KDFW",
            "C56X/L",
            "DBL ALS",
            PreferredRoute,
            "*LINDZ1* DBL ALS",
        ),
        (
            "KASE KPHX",
            "C56X/L",
            "DVC",
            PreferredRoute,
            "*LINDZ1* *LINDZ* DVC",
        ),
        (
            "KASE KPHX",
            "C56X/L",
            "PITKN5 DVC",
            PreferredRoute,
            "*LINDZ1* *LINDZ* DVC",
        ),
        (
            "KASE KSLC",
            "C56X/L",
            "DCT",
            PreferredRoute,
            "*LINDZ1* *LINDZ*",
        ),
        // an airway needs its start
        (
            "KASE KPHX",
            "C56X/L",
            "V108 DVC",
            PreferredRoute,
            "none: LINDZ1 first",
        ),
        ("KEGE KDFW", "C56X/L", "GYPSM6 RLG ALS", Checked, ""),
        ("KEGE KDFW", "C56X/L", "APRES1 ALS", Checked, ""),
        ("KEGE KDFW", "C56X/L", "ALS", Checked, ""),
        (
            "KEGE KDFW",
            "C56X/L",
            "LINDZ1 DBL ALS",
            Invalid,
            "*BEVVR1* *APRES* ALS",
        ),
        (
            "KEGE KORD",
            "C56X/L",
            "LINDZ1 RLG ONL",
            Invalid,
            "*GYPSM6* RLG ONL",
        ),
        // the new start ends at a filed fix
        (
            "KEGE KORD",
            "C56X/L",
            "LINDZ1 ASE RLG ONL",
            Invalid,
            "*GYPSM6* RLG ONL",
        ),
        (
            "KEGE KSLC",
            "C56X/L",
            "LINDZ1 MTU",
            Invalid,
            "*BEVVR1* *APRES* MTU",
        ),
        (
            "KEGE KSLC",
            "C56X/A",
            "BEVVR1 SPRKT MTU",
            Invalid,
            "*EKR4* *EKR* MTU",
        ),
        ("KEGE KASE", "C56X/L", "EKR4 EKR TRUEL DBL", Checked, ""),
        (
            "KEGE KASE",
            "C56X/L",
            "GYPSM6 RLG",
            Invalid,
            "GYPSM6 RLG *MMARY* *MMARY1*",
        ),
        (
            "KEGE KASE",
            "C56X/L",
            "EKR4 EKR",
            Invalid,
            "EKR4 EKR *TRUEL* *DBL*",
        ),
        ("KEGE KASE", "C56X/L", "DCT", Invalid, "*MMARY* *MMARY1*"),
        (
            "KEGE KASE",
            "C172/A 110",
            "EKR4 EKR RIL",
            Invalid,
            "EKR4 EKR RIL *DBL*",
        ),
        (
            "KGJT KASE",
            "C56X/L",
            "GRAND2 JNC PRTTY LOYYD1",
            Checked,
            "",
        ),
        (
            "KGJT KASE",
            "C56X/L",
            "GRAND2 JNC",
            Invalid,
            "GRAND2 JNC *PRTTY* *LOYYD1*",
        ),
        (
            "KGJT KASE",
            "C172/A 110",
            "GRAND2 JNC",
            Invalid,
            "GRAND2 JNC *DBL*",
        ),
        (
            "KGJT KASE",
            "C56X/L",
            "JNC",
            Invalid,
            "*GRAND2* JNC *PRTTY* *LOYYD1*",
        ),
        ("KCPR KSLC", "C56X/L", "CPR4 OCS", Checked, ""),
        ("KCPR KSLC", "C56X/L", "OCS", PreferredRoute, "*CPR4* OCS"),
        (
            "KCPR KBIL",
            "C56X/L",
            "ALCOS6 SHR",
            PreferredRoute,
            "*CPR4* SHR",
        ),
        ("KCYS KDEN", "C56X/L", "DEN", Checked, ""),
        ("KCYS KDEN", "C56X/L", "CYS V81 GLL", Invalid, "*DEN*"),
        ("KCYS KAPA", "C172/G 110", "CYS V81 BJC", Checked, ""),
        (
            "KCYS KAPA",
            "C172/G 110",
            "DCT",
            Invalid,
            "*CYS* *V81* *BJC*",
        ),
        ("KCYS KBKF", "C56X/L", "GLL", Invalid, "*CYS* *V81* *BJC*"),
        ("KCYS KFNL", "C172/G 110", "DCT", Checked, ""),
        ("KCYS KFNL", "C172/G 110", "CYS V81 GLL", Invalid, "*DCT*"),
        ("KAPA KCYS", "C172/G 110", "CYS", Checked, ""),
        // to Aspen from elsewhere: over the gate on the way
        ("KSLC KASE", "C56X/L", "MTU", Invalid, "MTU *TRUEL* *DBL*"),
        (
            "KORD KASE",
            "C56X/L",
            "ONL AKO",
            Invalid,
            "ONL AKO *MMARY* *MMARY1*",
        ),
        (
            "KDFW KASE",
            "C56X/L",
            "PUB",
            Invalid,
            "PUB *DUMBR* *HAREI1*",
        ),
        (
            "KLAX KASE",
            "C56X/L",
            "HVE",
            Invalid,
            "HVE *PRTTY* *LOYYD1*",
        ),
        ("KLAX KASE", "C56X/A", "HVE", Invalid, "HVE *DBL*"),
    ]
};

/// Each has the verdict and the route of the table, and that route is Checked when the
/// same flight files it. Under VFR nothing is said of any.
#[test]
fn the_flights_from_the_other_airports_get_the_routes_of_their_documents() {
    let checker = shipped();
    for (legs, aircraft, route, level, expected) in FROM_THE_OTHER_AIRPORTS {
        let plan = plan_of(legs, aircraft, route);
        let verdict = checker.check_once(&plan);
        print(&plan, &verdict);
        let row = format!("{legs} {aircraft} {route}");
        assert_eq!(verdict.level, *level, "{row}");
        assert_eq!(suggested(&verdict), *expected, "{row}");
        if let Some(suggestion) = verdict.suggestion {
            assert!(suggestion.revision_known, "{row}");
            let again = checker.check_once(&Plan {
                route: suggestion.route,
                ..plan.clone()
            });
            assert_eq!(again.level, VerdictLevel::Checked, "{row}");
        }
        let vfr = checker.check_once(&Plan {
            flight_rules: "VFR".to_string(),
            ..plan
        });
        assert_eq!(vfr.level, VerdictLevel::Vfr, "{row}");
        assert_eq!((vfr.findings, vfr.suggestion), (vec![], None), "{row}");
    }
}

/// The documents of these airports have no rule on a route.
#[test]
fn a_flight_from_an_airport_without_rules_is_not_judged() {
    let checker = shipped();
    for (legs, route) in [
        ("KFMN KABQ", "CHACO1 ABQ"),
        ("KGUR KRAP", "MLS RAP"),
        ("KRAP KBIL", "RAP SHR"),
        ("KRCA KBIL", "RAP SHR"),
    ] {
        let plan = plan_of(legs, "C56X/L", route);
        let verdict = checker.check_once(&plan);
        print(&plan, &verdict);
        assert_eq!(verdict.level, VerdictLevel::CouldNotValidate, "{legs}");
        assert_eq!(verdict.findings, [], "{legs}");
        assert_eq!(verdict.suggestion, None, "{legs}");
    }
}

/// The places of fixes only choose a gate and between the ways of a `fallback`:
/// without them such a flight has no route, and everything else is the same.
#[test]
fn without_navigation_data_no_departure_gate_is_suggested() {
    let checker = shipped();
    let without = Checker::new(checker.rules().clone(), aircraft(), procedures(), &ids());
    let several = { checker.rules().rules.iter() }.filter(|rule| rule.fallback.len() > 1);
    let several: Vec<&str> = several.map(|rule| rule.id.as_str()).collect();
    let (mut gates, mut fallbacks) = (0, 0);
    for plan in plans() {
        let (with, without) = (checker.check_once(&plan), without.check_once(&plan));
        let is_fallback = |verdict: &Verdict| {
            let mut findings = verdict.findings.iter();
            findings.any(|finding| several.contains(&finding.rule.as_str()))
        };
        let is_gate = |verdict: &Verdict| {
            let mut findings = verdict.findings.iter();
            findings.any(|finding| finding.rule.starts_with("cos-zdv/4-c/"))
        };
        if is_gate(&with) {
            assert_eq!(without.suggestion, None);
            assert!(without.no_suggestion.is_some());
            gates += usize::from(with.suggestion.is_some());
        } else if with != without && is_fallback(&with) {
            assert_eq!(without.suggestion, None);
            assert!(without.no_suggestion.is_some());
            fallbacks += 1;
        } else {
            assert_eq!(with, without);
        }
        assert_eq!(
            (with.level, with.findings),
            (without.level, without.findings)
        );
    }
    assert!(gates >= 5 && fallbacks >= 5, "{gates}, {fallbacks}");
}

/// A line for each flight, with `--nocapture`.
fn print(plan: &Plan, verdict: &Verdict) {
    let suffix = match plan.equipment_suffix.as_str() {
        "" => String::new(),
        suffix => format!("/{suffix}"),
    };
    let rules = verdict
        .findings
        .iter()
        .filter(|f| f.level < VerdictLevel::Info);
    println!(
        "{} {}  {}{suffix} {} {}  |  {}  |  {:?}  |  {}  |  {}",
        plan.departure,
        plan.arrival,
        plan.aircraft_type,
        plan.altitude,
        plan.true_airspeed,
        plan.route,
        verdict.level,
        suggested(verdict),
        rules.map(|finding| finding.rule.as_str()).join(", ")
    );
}

#[test]
fn the_shipped_rules_suggest_these_routes() {
    let checker = shipped();
    for [legs, aircraft, route, expected] in TABLE {
        let plan = plan_of(legs, aircraft, route);
        let verdict = checker.check_once(&plan);
        print(&plan, &verdict);
        assert_eq!(suggested(&verdict), *expected, "{legs} {aircraft}: {route}");
    }
}

/// What the tower tells a flight without one of the airport's SIDs.
const DEN: &str = "Expect DEN#";

/// From each satellite tower with an RNAV rule: an aircraft and its route, and what
/// is suggested, or how the note begins of a route that is Checked. With no SID,
/// with one of the airport's and with one that is only KDEN's.
#[test]
fn a_flight_from_a_satellite_airport_gets_a_sid_it_can_fly() {
    let checker = shipped();
    let table = [
        // an RNAV jet
        ("C56X/L", "HBU", "*WNGSS1* HBU"),
        ("C56X/L", "ROCKI7 HBU", "*WNGSS1* HBU"),
        ("C56X/L", "BAYLR6 HBU", "*WNGSS1* HBU"),
        ("C56X/L", "DEN3 HBU", "*WNGSS1* HBU"),
        ("C56X/L", "WNGSS1 HBU", ""),
        ("C56X/L", "CONNR8 WERNR ZAKRY", "*WNGSS1* WERNR ZAKRY"),
        // a jet without RNAV
        ("LJ35/A", "HBU", DEN),
        ("LJ35/A", "ROCKI7 HBU", ""),
        ("LJ35/A", "DEN3 HBU", ""),
        ("LJ35/A", "WNGSS1 HBU", "*ROCKI7* HBU"),
        ("LJ35/A", "BAYLR6 HBU", "*ROCKI7* HBU"),
        // a piston, without RNAV and with it
        ("C172/A 110", "HBU", DEN),
        ("C172/A 110", "ROCKI7 HBU", ""),
        ("C172/A 110", "WNGSS1 HBU", "*ROCKI7* HBU"),
        ("C172/G 110", "HBU", DEN),
        ("C172/G 110", "ROCKI7 HBU", ""),
        ("C172/G 110", "WNGSS1 HBU", ""),
        ("C172/G 110", "BAYLR6 HBU", "none: 9 SIDs fit"),
    ];
    for airport in ["KAPA", "KBJC", "KCFO", "KFNL"] {
        for (aircraft, route, expected) in table {
            let expected = match (airport, aircraft, route, expected) {
                // no tower departure is given there: cleared as filed
                ("KFNL", _, _, DEN) => "",
                // its RNAV SIDs are for jets only
                ("KCFO", "C172/G 110", "WNGSS1 HBU" | "BAYLR6 HBU", _) => "*ROCKI7* HBU",
                (_, _, _, expected) => expected,
            };
            let legs = format!("{airport} KDRO");
            let plan = plan_of(&legs, aircraft, route);
            let verdict = checker.check_once(&plan);
            let row = format!("{legs} {aircraft}: {route}: {verdict:#?}");
            print(&plan, &verdict);

            let is_broken = !(expected.is_empty() || expected == DEN);
            let level = match is_broken {
                true => VerdictLevel::Invalid,
                false => VerdictLevel::Checked,
            };
            assert_eq!(verdict.level, level, "{row}");
            let shown = match is_broken {
                true => suggested(&verdict),
                false => verdict.findings.iter().map(|f| &f.reason).join(" "),
            };
            let is_as_expected = match expected {
                DEN => shown.starts_with(DEN),
                _ => shown == expected,
            };
            assert!(is_as_expected, "{expected}, but {shown}: {row}");
            // the same flight on the suggested route, and as a VFR flight
            if let Some(suggestion) = &verdict.suggestion {
                assert!(suggestion.revision_known, "{row}");
                let route = suggestion.route.clone();
                let again = checker.check_once(&Plan {
                    route,
                    ..plan.clone()
                });
                assert_eq!(again.level, VerdictLevel::Checked, "{row}");
                assert_eq!(again.findings, [], "{row}");
            }
            let vfr = checker.check_once(&Plan {
                flight_rules: "VFR".to_string(),
                ..plan
            });
            assert_eq!(vfr.level, VerdictLevel::Vfr, "{row}");
            assert_eq!(vfr.findings, [], "{row}");
        }
    }
}

/// The other satellites, flights inside the TRACON, and those another agreement
/// sends on its own way: the level, and the suggestion or the note.
#[test]
fn a_flight_from_a_satellite_airport_is_judged_by_where_it_goes() {
    use VerdictLevel::{Checked, CouldNotValidate, Invalid};
    let checker = shipped();
    let direct_timeh = "The TRACON may send this RNAV departure direct TIMEH.";
    let table = [
        // inside the TRACON, with no SID and with one
        ("KAPA KFNL", "C56X/L", "GLL", Checked, DEN),
        ("KAPA KFNL", "C172/G 110", "GLL", Checked, DEN),
        ("KAPA KFNL", "C172/G 110", "DEN3 GLL", Checked, DEN),
        ("KFNL KAPA", "C172/G 110", "GLL", Checked, ""),
        ("KFNL KAPA", "C172/G 110", "YELLO5 GLL", Checked, DEN),
        ("KBKF KFNL", "C56X/L", "GLL", Checked, DEN),
        // Buckley: no rule for RNAV jets, and no RNAV SID
        ("KBKF KDRO", "C56X/L", "HBU", Checked, DEN),
        ("KBKF KDRO", "C56X/L", "ROCKI7 HBU", Checked, ""),
        ("KBKF KDRO", "C56X/L", "BKF5 HBU", Checked, ""),
        ("KBKF KDRO", "C56X/L", "WNGSS1 HBU", Invalid, "*ROCKI7* HBU"),
        // no tower, so nothing is said of a flight without a SID
        ("KGXY KDRO", "C172/G 110", "HBU", CouldNotValidate, ""),
        ("KGXY KDRO", "C172/G 110", "ROCKI7 HBU", Checked, ""),
        (
            "KGXY KDRO",
            "C172/A 110",
            "WNGSS1 HBU",
            Invalid,
            "*ROCKI7* HBU",
        ),
        (
            "KLMO KDRO",
            "C172/G 110",
            "ROCKI7 HBU",
            Invalid,
            "*WNGSS1* HBU",
        ),
        (
            "KLMO KDRO",
            "C172/A 110",
            "ROCKI7 HBU",
            CouldNotValidate,
            "",
        ),
        (
            "KEIK KDRO",
            "C172/G 110",
            "ROCKI7 HBU",
            CouldNotValidate,
            "",
        ),
        // other agreements have the way there
        ("KAPA KCOS", "C56X/L", "ADANE", CouldNotValidate, DEN),
        ("KFNL KCOS", "C56X/L", "ADANE", CouldNotValidate, ""),
        ("KAPA KFMM", "C56X/L", "AKO", Checked, DEN),
        // no equipment filed
        ("KAPA KDRO", "C56X", "HBU", CouldNotValidate, ""),
        // a gate of KDEN's SIDs: the RNAV SID that passes the same gate
        (
            "KAPA KDRO",
            "C56X/L",
            "DVC",
            Invalid,
            "*WNGSS1* *TEHRU* DVC",
        ),
        (
            "KAPA KDRO",
            "C56X/L",
            "ROCKI7 DVC",
            Invalid,
            "*WNGSS1* *TEHRU* DVC",
        ),
        (
            "KAPA KDRO",
            "C56X/L",
            "EKR",
            Invalid,
            "*WNGSS1* *WNGSS* EKR",
        ),
        (
            "KAPA KDRO",
            "C56X/L",
            "PLAIN2 AKO",
            Invalid,
            "*ECHOO1* *ECHOO* AKO",
        ),
        (
            "KAPA KDRO",
            "C56X/L",
            "ALS",
            Invalid,
            "*SKYEE1* *SKYEE* ALS",
        ),
        (
            "KAPA KDRO",
            "C56X/L",
            "RAP",
            Invalid,
            "*MRSHH2* *MRSHH* RAP",
        ),
        ("KAPA KDRO", "C56X/L", "ZZZZZ", Invalid, "none: 4 SIDs fit"),
        // both the filed name's own SID and the one of its gate would do
        (
            "KAPA KDRO",
            "C172/G 110",
            "CONNR8 DBL",
            Invalid,
            "*ROCKI7* DBL",
        ),
        ("KAPA KDRO", "C56X/L", "MRSHH2 DDRTH", Checked, direct_timeh),
        ("KAPA KDRO", "C56X/L", "MRSHH2 SAABR", Checked, ""),
    ];
    for (legs, aircraft, route, level, expected) in table {
        let plan = plan_of(legs, aircraft, route);
        let verdict = checker.check_once(&plan);
        print(&plan, &verdict);
        let row = format!("{legs} {aircraft}: {route}: {verdict:#?}");
        assert_eq!(verdict.level, level, "{row}");
        let shown = match level {
            Invalid => suggested(&verdict),
            _ => verdict.findings.iter().map(|f| &f.reason).join(" "),
        };
        let is_as_expected = match expected {
            DEN => shown.starts_with(DEN),
            _ => shown == expected,
        };
        assert!(is_as_expected, "{expected}, but {shown}: {row}");
    }
}

/// Plans of the VATSIM feed between airports in the US, to or from one of the
/// rules: once as they were and once from KDEN.
fn plans_of_a_feed() -> Vec<Plan> {
    let plans = include_str!("../../testdata/vatsim-plans-2026-12-27.json");
    let plans: Vec<[String; 7]> = serde_json::from_str(plans).unwrap();
    let plan = |[from, to, aircraft_type, suffix, altitude, rules, route]: &[String; 7]| Plan {
        departure: from.clone(),
        arrival: to.clone(),
        route: route.clone(),
        altitude: altitude.clone(),
        flight_rules: rules.clone(),
        aircraft_type: aircraft_type.clone(),
        equipment_suffix: suffix.clone(),
        ..Default::default()
    };
    let from_kden = |plan: Plan| Plan {
        departure: "KDEN".to_string(),
        ..plan
    };
    let as_filed = plans.iter().map(plan);
    as_filed
        .chain(plans.iter().map(plan).map(from_kden))
        .collect()
}

/// Plans that break a rule: the flights of the two tables and of a feed.
fn plans() -> Vec<Plan> {
    let table = TABLE
        .iter()
        .map(|[legs, aircraft, route, _]| plan_of(legs, aircraft, route));
    let from_kcos_and_kpub = FROM_KCOS_AND_KPUB
        .iter()
        .map(|[legs, aircraft, _, route, _]| plan_of(legs, aircraft, route));
    let from_the_others = FROM_THE_OTHER_AIRPORTS
        .iter()
        .map(|(legs, aircraft, route, ..)| plan_of(legs, aircraft, route));
    let table = table.chain(from_kcos_and_kpub).chain(from_the_others);
    let rules = a_flight_for_each_rule().into_values();
    let rules = rules.map(|[legs, aircraft, route]| plan_of(legs, aircraft, route));
    table.chain(rules).chain(plans_of_a_feed()).collect()
}

/// A route is only offered when a check of it, filed by the same flight, comes
/// out as Checked; and each flight that breaks a rule has a route, or what fits.
#[test]
fn every_suggested_route_is_checked() {
    let checker = shipped();
    let (mut broken, mut offered) = (0, 0);
    for plan in plans() {
        let verdict = checker.check_once(&plan);
        let row = format!("{plan:?}: {verdict:#?}");
        let is_broken = verdict.level < VerdictLevel::Info;
        let has_either = verdict.suggestion.is_some() || verdict.no_suggestion.is_some();
        assert_eq!(is_broken, has_either, "{row}");
        if !is_broken {
            continue;
        }
        print(&plan, &verdict);
        broken += 1;
        let Some(suggestion) = &verdict.suggestion else {
            assert_ne!(verdict.no_suggestion.as_deref(), Some(""), "{row}");
            continue;
        };
        offered += 1;
        let shown = suggestion.parts.iter().map(|part| &part.text).join(" ");
        for piece in shown.split(LEFT_OUT) {
            assert!(suggestion.route.contains(piece.trim()), "{row}");
        }
        if !shown.contains(LEFT_OUT) {
            assert_eq!(suggestion.route, shown, "{row}");
        }
        assert!(suggestion.revision_known, "{row}");
        assert!(
            !suggestion.route.starts_with("DCT ") && !suggestion.route.ends_with(" DCT"),
            "{row}"
        );
        let again = checker.check_once(&Plan {
            route: suggestion.route.clone(),
            ..plan
        });
        assert_eq!(again.level, VerdictLevel::Checked, "{row}");
    }
    println!("{broken} plans break a rule, {offered} have a route to offer");
    assert!(broken >= 50 && offered >= 50, "{broken}, {offered}");
}

/// The fix after a SID that isn't the filed one is where the SID ends or one of
/// its transitions: for the flights above, and for each point of KDEN's SIDs as
/// the first fix, after the SID or without it.
#[test]
fn a_new_sid_is_followed_by_its_end_or_a_transition() {
    let checker = shipped();
    let departures = procedures().unwrap().departures;
    let sid_of = |route: &str| {
        let first = route.split([' ', '.']).next().unwrap();
        let name = first.trim_end_matches(|c: char| c.is_ascii_digit());
        departures.contains_key(name).then(|| name.to_string())
    };
    let mut from_each_point = Vec::new();
    for (name, sid) in &departures {
        let points = sid.path.iter().chain(sid.transitions.values().flatten());
        for point in points.unique() {
            for (rest, legs) in [
                ("ZZZZZ", "KDEN KDRO"),
                ("J60 HEC", "KDEN KDRO"),
                ("ISHEE2", "KDEN KLAS"),
            ] {
                let alone = format!("{point} {rest}");
                let with_sid = format!("{name}{} {alone}", sid.revision);
                for route in [alone, with_sid] {
                    for aircraft in ["B738/L", "B738/A", "B350/G 280", "B350/A 280"] {
                        from_each_point.push(plan_of(legs, aircraft, &route));
                    }
                }
            }
        }
    }

    let count = |plans: Vec<Plan>| {
        let mut new = 0;
        for plan in plans {
            let Some(suggestion) = checker.check_once(&plan).suggestion else {
                continue;
            };
            let sid = sid_of(&suggestion.route);
            let Some(name) = sid.filter(|name| Some(name) != sid_of(&plan.route).as_ref()) else {
                continue;
            };
            let sid = &departures[&name];
            // one of radar vectors leads to the first fix, wherever that is
            if sid.is_vectors() {
                continue;
            }
            new += 1;
            let row = format!("{plan:?}: {}", suggestion.route);
            let next = suggestion.route.split(' ').nth(1).expect(&row);
            let next = next.split('/').next().unwrap().to_string();
            assert!(
                sid.path.last() == Some(&next) || sid.transitions.contains_key(&next),
                "{row}"
            );
        }
        new
    };
    let (of_plans, of_points) = (count(plans()), count(from_each_point));
    println!("new SIDs: {of_plans} for the plans, {of_points} for the points");
    assert!(
        of_plans >= 40 && of_points >= 500,
        "{of_plans}, {of_points}"
    );
}

/// A rule's own route breaks the other rule, so it isn't offered.
#[test]
fn a_route_that_breaks_another_rule_is_not_offered() {
    let mut start = confirmed("x/start", route_rule("start", json!([["CONNR#"]])));
    start["suggest"] = json!(["CONNR#", "DBL"]);
    let end = confirmed("x/end", route_rule("end", json!([["HBU"]])));
    let alone = checker_of(&[file("x", "SOP", &[start.clone()])]);
    let both = checker_of(&[file("x", "SOP", &[start, end])]);
    let of = |checker: &Checker, route| {
        suggested(&checker.check_once(&plan_of("KDEN KDRO", "B738/L", route)))
    };
    assert_eq!(of(&alone, "MTJ HBU"), "*CONNR8* *DBL*");
    assert_eq!(of(&both, "MTJ HBU"), "none: CONNR8 first");
    // the mended route, which meets both
    assert_eq!(of(&both, "CONNR HBU"), "*CONNR8* CONNR HBU");
}

fn route_rule(at: &str, one_of: Value) -> Value {
    json!({"route": {"at": at, "one_of": one_of}})
}

/// What stays of a filed route is as it was filed.
#[test]
fn a_mended_route_keeps_the_rest_as_filed() {
    let checker = shipped();
    for [legs, route, expected] in [
        // the airports go and nothing is direct to them
        [
            "KDEN KDRO",
            "KDEN DCT DVC DCT ABQ/N0450F350 DCT KDRO",
            "*BAYLR6* *TEHRU* DVC DCT ABQ/N0450F350",
        ],
        [
            "KDEN KDRO",
            "+DVC+ XX9Y9 J60 HEC",
            "*BAYLR6* *TEHRU* DVC XX9Y9 J60 HEC",
        ],
        ["KDEN KDRO", "SMMUR2.DVC", "*BAYLR6* *TEHRU* DVC"],
        // the fixes of the SID that goes, and those the new one passes
        [
            "KDEN KDRO",
            "ROCKI7 BOBBA TEHRU DCT MTJ DVC",
            "*BAYLR6* TEHRU DCT MTJ DVC",
        ],
        [
            "KDEN KDRO",
            "WAKIR HLTON BAYLR TEHRU DVC",
            "*BAYLR6* TEHRU DVC",
        ],
        ["KDEN KDRO", "BAYLR TEHRU DVC", "*BAYLR6* TEHRU DVC"],
        // two rules are broken, the start first
        ["KDEN KSLC", "ZZZZZ", "none: 20 SIDs fit"],
        // no airway may lose its end
        [
            "KDEN KPHX",
            "BAYLR6 HBU J60 GUP PXR",
            "none: GUP EAGUL6 last",
        ],
        [
            "KDEN KPHX",
            "BAYLR6 HBU J60 GUP J61 PXR",
            "none: GUP EAGUL6 last",
        ],
        // only the arrival is a new one
        [
            "KDEN KOKC",
            "EEONS8 HCT DCT LANTK DCT WINTR2",
            "EEONS8 HCT *ROLLS* *CAMET3*",
        ],
    ] {
        let verdict = checker.check_once(&plan_of(legs, "B738/L FL350", route));
        assert_eq!(suggested(&verdict), expected, "{legs}: {route}");
    }
}

/// Of a long route only what differs is shown, with the names around it; the route
/// itself is whole.
#[test]
fn a_long_route_is_shown_in_part() {
    let checker = shipped();
    for [legs, route, whole, shown] in [
        [
            "KDEN KDRO",
            "ROCKI7 DVC J60 HEC J9 AAAAA DCT BBBBB DCT CCCCC/N0450F360 DCT DDDDD DCT EEEEE DCT FFFFF",
            "BAYLR6 TEHRU DVC J60 HEC J9 AAAAA DCT BBBBB DCT CCCCC/N0450F360 DCT DDDDD DCT EEEEE DCT FFFFF",
            "*BAYLR6* *TEHRU* DVC J60 HEC J9 AAAAA …",
        ],
        // both ends are new
        [
            "KDEN KPHX",
            "DVC J1 AAAAA J2 BBBBB J3 CCCCC J4 DDDDD J5 EEEEE DCT GUP DCT PXR",
            "BAYLR6 TEHRU DVC J1 AAAAA J2 BBBBB J3 CCCCC J4 DDDDD J5 EEEEE GUP EAGUL6",
            "*BAYLR6* *TEHRU* DVC J1 AAAAA J2 BBBBB … J4 DDDDD J5 EEEEE GUP *EAGUL6*",
        ],
        // a filed name is only taken out, so nothing is new
        [
            "KDEN KPHX",
            "BAYLR6 TEHRU DVC J1 AAAAA J2 BBBBB J3 CCCCC DCT GUP ZZZZZ EAGUL6",
            "BAYLR6 TEHRU DVC J1 AAAAA J2 BBBBB J3 CCCCC GUP EAGUL6",
            "… BBBBB J3 CCCCC GUP EAGUL6",
        ],
    ] {
        let verdict = checker.check_once(&plan_of(legs, "B738/L FL350", route));
        let Some(suggestion) = &verdict.suggestion else {
            panic!("{route}: {verdict:?}");
        };
        assert_eq!(suggestion.route, whole, "{legs}: {route}");
        assert_eq!(suggested(&verdict), shown, "{legs}: {route}");
    }
}

/// A route changed in flight has flown its start.
#[test]
fn a_route_changed_in_flight_gets_a_new_end_only() {
    let checker = shipped();
    for [legs, route, expected] in [
        [
            "KDEN KORD",
            "BRL245009 IRK WYNDE SHAIN2",
            "BRL245009 IRK SHAIN2",
        ],
        [
            "KDEN KCOS",
            "PUB010020 ZZZZZ",
            "none: V389 ADANE BRK or ADANE last",
        ],
    ] {
        let verdict = checker.check_once(&plan_of(legs, "B738/L FL350", route));
        assert_eq!(suggested(&verdict), expected, "{legs}: {route}");
    }
}

#[test]
fn without_the_procedures_every_level_is_the_same_and_no_number_is_known() {
    let checker = shipped();
    let without = Checker::new(checker.rules().clone(), aircraft(), None, &ids());
    // verdicts are not kept from one to the other
    assert_ne!(checker.version(), without.version());
    assert_eq!(without.version(), without.rules().version);
    for plan in plans() {
        let (with, without) = (checker.check_once(&plan), without.check_once(&plan));
        assert_eq!((with.level, with.checked), (without.level, without.checked));
        assert_eq!(with.findings, without.findings);
        if let Some(suggestion) = without.suggestion {
            let is_known = { suggestion.parts.iter() }.all(|part| !part.text.ends_with('#'));
            assert_eq!(suggestion.revision_known, is_known, "{suggestion:?}");
        }
    }
    let verdict = without.check_once(&plan_of("KDEN KASE", "B738/L", "DBL"));
    let suggestion = verdict.suggestion.unwrap();
    assert_eq!(suggestion.route, "CONNR# CONNR MMARY MMARY#");
    assert!(!suggestion.revision_known);
    // nor is a transition known
    let verdict = without.check_once(&plan_of("KDEN KDRO", "B738/L", "DVC"));
    assert_eq!(suggested(&verdict), "none: BAYLR# first");
}

/// Of a preference and a required rule that no route can both meet, the required
/// one judges; but a rule for the way a flight filed isn't one for the preferred
/// route.
#[test]
fn a_preference_gives_way_to_a_required_rule_it_contradicts() {
    let checker = shipped();
    let (kase, klas) = (
        "zdv-preferred-routes/kden-kase",
        "zdv-preferred-routes/kden-klas",
    );
    let props = "den-atct/2-1-2-a-2/props";
    let (dbl, jets) = (
        "ase-zdv/6-a/kase-without-rnav",
        "den-atct/2-1-2-a-2/jets-without-rnav",
    );
    for (legs, aircraft, route, level, aside) in [
        (
            "KDEN KASE",
            "DH8D/G",
            "ROCKI7 DBL",
            VerdictLevel::Checked,
            Some((kase, props)),
        ),
        (
            "KDEN KASE",
            "B738/A",
            "ROCKI7 DBL",
            VerdictLevel::Checked,
            Some((kase, dbl)),
        ),
        (
            "KDEN KLAS",
            "B738/A",
            "ROCKI7 PGS ISHEE2",
            VerdictLevel::Checked,
            Some((klas, jets)),
        ),
        (
            "KDEN KASE",
            "CRJ7/L",
            "CONNR8 DBL",
            VerdictLevel::PreferredRoute,
            None,
        ),
        // south, with a rule of its own on the SID
        (
            "KDEN KLAS",
            "B738/L",
            "SMMUR2 ALS TYEGR CHOWW4",
            VerdictLevel::PreferredRoute,
            None,
        ),
    ] {
        let verdict = checker.check_once(&plan_of(legs, aircraft, route));
        assert_eq!(verdict.level, level, "{legs} {aircraft}: {route}");
        let set_aside: Vec<_> = { verdict.set_aside.iter() }
            .map(|s| (&*s.rule, &*s.by))
            .collect();
        assert_eq!(set_aside, Vec::from_iter(aside), "{legs} {aircraft}");
    }
    // for one place, when nothing fits both
    let rule = |level: &str, sids: Value| {
        let mut rule = confirmed(&format!("x/{level}"), route_rule("start", sids));
        rule["level"] = json!(level);
        rule
    };
    let required = rule("required", json!([["BAYLR#"], ["CONNR#"]]));
    for (sids, route, expected) in [
        // a preference among them narrows the choice, and one that leaves none doesn't
        (json!([["CONNR#"]]), "DVC", "none: CONNR8 first"),
        (
            json!([["CONNR#"], ["ZIMMR#"]]),
            "DBL",
            "*CONNR8* *CONNR* DBL",
        ),
        (json!([["SLEEK#"]]), "DVC", "*BAYLR6* *TEHRU* DVC"),
    ] {
        let checker = checker_of(&[file(
            "x",
            "SOP",
            &[required.clone(), rule("preferred", sids)],
        )]);
        let verdict = checker.check_once(&plan_of("KDEN KDRO", "B738/L", route));
        assert_eq!(suggested(&verdict), expected);
    }
}

/// Neither a route nor what fits where nothing is broken, or two rules disagree.
#[test]
fn a_flight_without_a_broken_rule_gets_no_suggestion() {
    let checker = shipped();
    for (route, level) in [
        ("BAYLR6 TEHRU DVC", VerdictLevel::Checked),
        ("", VerdictLevel::CouldNotValidate),
    ] {
        let verdict = checker.check_once(&plan_of("KDEN KDRO", "B738/L", route));
        assert_eq!((verdict.level, suggested(&verdict)), (level, String::new()));
    }
    let start = |id: &str, sid: &str| confirmed(id, route_rule("start", json!([[sid]])));
    let end = confirmed("x/end", route_rule("end", json!([["HBU"]])));
    let rules = [start("x/1", "BAYLR#"), start("x/2", "CONNR#"), end];
    let checker = checker_of(&[file("x", "SOP", &rules)]);
    // the third is broken beside the two
    let verdict = checker.check_once(&plan_of("KDEN KDRO", "B738/L", "BAYLR6 DVC"));
    assert_eq!(verdict.level, VerdictLevel::Invalid);
    assert_eq!(suggested(&verdict), "");
}
