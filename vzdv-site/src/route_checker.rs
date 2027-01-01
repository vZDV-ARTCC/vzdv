//! The checker of filed routes and the navigation data, loaded at start-up.
//!
//! A build with the feature `bundled` has the rules (`ids_routes/`), the aircraft
//! list (`aircraft_types.json`), the SIDs and STARs (`procedures.json`), the
//! navigation data (`navdata.json`) and the places of airports (`airports.json`)
//! inside, put there by `build.rs`. Any other build reads them from the directory of
//! `ids.json`. Without them the site still runs: no route can be validated without the
//! rules, no rule about engines is applied without the list, no suggested route has the
//! numbers of its SID and STAR without the third, without the fourth no route can be
//! drawn and no suggested one goes over a departure gate, and without the last no cruise
//! altitude is checked.

use chrono::NaiveDate;
use itertools::Itertools;
use log::{error, info, warn};
use std::path::Path;
use vzdv::{
    config::ConfigIDS,
    ids_documents::IdsDocuments,
    routes::{
        aircraft::{AircraftTypes, DEFAULT_AIRCRAFT_TYPES_FILE_NAME},
        altitude::{Airports, DEFAULT_AIRPORTS_FILE_NAME},
        check::Checker,
        navdata::{DEFAULT_NAVDATA_FILE_NAME, NavData},
        procedures::{Cycle, DEFAULT_PROCEDURES_FILE_NAME, Procedures},
        rules::{DEFAULT_IDS_ROUTES_DIR_NAME, RouteRules, Status},
    },
};

#[cfg(feature = "bundled")]
mod bundled {
    include!(concat!(env!("OUT_DIR"), "/route_rules.rs"));
}

/// Load the rules, the aircraft list and the SIDs and STARs, and log each problem
/// and what the rules are.
pub fn load(ids_config_path: &Path, ids: &ConfigIDS, documents: &IdsDocuments) -> Checker {
    let dir = ids_config_path.with_file_name(DEFAULT_IDS_ROUTES_DIR_NAME);
    let list = ids_config_path.with_file_name(DEFAULT_AIRCRAFT_TYPES_FILE_NAME);
    let charted = ids_config_path.with_file_name(DEFAULT_PROCEDURES_FILE_NAME);

    #[cfg(feature = "bundled")]
    let (rules, aircraft, procedures) = {
        let rules = RouteRules::load(bundled::RULE_FILES, ids, documents);
        rules.log_problems();
        let aircraft = AircraftTypes::from_json(bundled::AIRCRAFT_TYPES).map(Some);
        let procedures = Procedures::from_json(bundled::PROCEDURES).map(Some);
        (rules, aircraft, procedures)
    };
    #[cfg(not(feature = "bundled"))]
    let (rules, aircraft, procedures) = (
        RouteRules::load_from_dir(&dir, ids, documents),
        AircraftTypes::load_from_disk(&list),
        Procedures::load_from_disk(&charted),
    );

    let aircraft = aircraft.unwrap_or_else(|e| {
        error!("Could not load the aircraft types: {e}");
        None
    });
    if aircraft.is_none() {
        warn!(
            "No aircraft types from \"{}\", so route rules about engines are not applied",
            list.display()
        );
    }
    let procedures = match procedures {
        Ok(Some(procedures)) => {
            let missing = procedures.missing(&rules);
            if !missing.is_empty() {
                let missing = missing.iter().join(", ");
                warn!("The route rules name SIDs or STARs that the procedures lack: {missing}");
            }
            Some(procedures)
        }
        found => {
            let fault = found
                .err()
                .map_or("there is no such file".into(), |e| e.to_string());
            warn!(
                "No procedures from \"{}\", so suggested routes have no revision numbers: {fault}",
                charted.display()
            );
            None
        }
    };
    let checker = Checker::new(rules, aircraft, procedures, ids);
    if checker.rules().files.is_empty() {
        warn!(
            "No IDS route rules from \"{}\", so no filed route can be validated",
            dir.display()
        );
    } else {
        info!("IDS route rules: {}", summary(&checker));
    }
    checker
}

/// Load the navigation data, and log one line about it. The checker gets it with
/// [`Checker::with_navdata`].
pub fn load_navdata(ids_config_path: &Path, today: NaiveDate) -> Option<NavData> {
    let path = ids_config_path.with_file_name(DEFAULT_NAVDATA_FILE_NAME);

    #[cfg(feature = "bundled")]
    let navdata = NavData::from_json(bundled::NAVDATA).map(Some);
    #[cfg(not(feature = "bundled"))]
    let navdata = NavData::load_from_disk(&path);

    match navdata {
        Ok(Some(navdata)) => {
            let Cycle { from, to } = navdata.cycle;
            match navdata.out_of_date(today) {
                None => info!("Navigation data: the cycle from {from} to {to}"),
                Some(_) => {
                    warn!(
                        "The navigation data is out of date: its cycle, from {from}, ended on {to}"
                    );
                }
            }
            Some(navdata)
        }
        found => {
            let fault = found
                .err()
                .map_or("there is no such file".into(), |e| e.to_string());
            warn!(
                "No navigation data from \"{}\", so no route can be drawn or led over a departure gate: {fault}",
                path.display()
            );
            None
        }
    }
}

/// Load the places of airports, and log one line about them. The checker gets them with
/// [`Checker::with_airports`].
pub fn load_airports(ids_config_path: &Path) -> Option<Airports> {
    let path = ids_config_path.with_file_name(DEFAULT_AIRPORTS_FILE_NAME);

    #[cfg(feature = "bundled")]
    let airports = Airports::from_json(bundled::AIRPORTS).map(Some);
    #[cfg(not(feature = "bundled"))]
    let airports = Airports::load_from_disk(&path);

    match airports {
        Ok(Some(airports)) => {
            info!("Places of {} airports", airports.len());
            Some(airports)
        }
        found => {
            let fault = found
                .err()
                .map_or("there is no such file".into(), |e| e.to_string());
            warn!(
                "No places of airports from \"{}\", so no cruise altitude is checked: {fault}",
                path.display()
            );
            None
        }
    }
}

/// `3 files, 24 rules (2 of them drafts), version 0123456789ab`.
fn summary(checker: &Checker) -> String {
    let rules = checker.rules();
    let drafts = rules.rules.iter().filter(|r| r.status == Status::Draft);
    format!(
        "{} files, {} rules ({} of them drafts), version {}",
        rules.files.len(),
        rules.rules.len(),
        drafts.count(),
        checker.version()
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use vzdv::{
        ids_documents::DEFAULT_IDS_DOCUMENTS_FILE_NAME,
        routes::check::{Plan, Verdict, VerdictLevel},
    };

    pub(crate) fn loaded(ids_config_path: &str) -> Checker {
        let root = Path::new("..");
        let ids = ConfigIDS::load_from_disk(&root.join("ids.json")).unwrap();
        let documents = root.join(DEFAULT_IDS_DOCUMENTS_FILE_NAME);
        let documents = IdsDocuments::load_from_disk(&documents).unwrap().unwrap();
        load(Path::new(ids_config_path), &ids, &documents)
    }

    /// A jet that leaves KDEN without a SID.
    fn verdict(checker: &Checker) -> Verdict {
        checker.check_once(&Plan {
            departure: "KDEN".to_string(),
            arrival: "KLAS".to_string(),
            route: "DVC J60 HEC".to_string(),
            flight_rules: "IFR".to_string(),
            aircraft_type: "B738".to_string(),
            equipment_suffix: "L".to_string(),
            ..Default::default()
        })
    }

    #[test]
    fn the_shipped_files_load_without_a_problem() {
        let checker = loaded("../ids.json");
        assert_eq!(checker.rules().problems, []);
        let summary = summary(&checker);
        assert!(summary.starts_with("25 files, "), "{summary}");
        assert!(summary.ends_with(checker.version()), "{summary}");
        let verdict = verdict(&checker);
        assert_eq!(verdict.level, VerdictLevel::Invalid);
        assert_eq!(verdict.not_applied, []);
        assert!(verdict.suggestion.unwrap().revision_known);
    }

    #[cfg(not(feature = "bundled"))]
    #[test]
    fn without_the_files_the_site_has_a_checker_that_validates_nothing() {
        let checker = loaded("no-such-directory/ids.json");
        assert_eq!(checker.rules().problems, []);
        let verdict = verdict(&checker);
        assert_eq!(verdict.level, VerdictLevel::CouldNotValidate);
        assert_eq!(verdict.reason.as_deref(), Some("No rules loaded."));
    }

    /// Beside the shipped rules, aircraft list and procedures: the shipped navigation
    /// data, none, and a broken file.
    #[cfg(not(feature = "bundled"))]
    #[test]
    fn missing_or_broken_navigation_data_loads_as_none_and_changes_no_verdict() {
        use std::fs;

        let (root, name) = (Path::new(".."), DEFAULT_NAVDATA_FILE_NAME);
        let dir = std::env::temp_dir().join(format!("vzdv-navdata-site-{}", std::process::id()));
        let rules = dir.join(DEFAULT_IDS_ROUTES_DIR_NAME);
        fs::create_dir_all(&rules).unwrap();
        for file in fs::read_dir(root.join(DEFAULT_IDS_ROUTES_DIR_NAME)).unwrap() {
            let file = file.unwrap();
            fs::copy(file.path(), rules.join(file.file_name())).unwrap();
        }
        for file in [
            DEFAULT_AIRCRAFT_TYPES_FILE_NAME,
            DEFAULT_PROCEDURES_FILE_NAME,
        ] {
            fs::copy(root.join(file), dir.join(file)).unwrap();
        }
        let plans = include_str!("../../vzdv/testdata/vatsim-plans-2026-12-27.json");
        let plans: Vec<[String; 7]> = serde_json::from_str(plans).unwrap();
        let plans: Vec<Plan> = plans
            .into_iter()
            .map(
                |[_, arrival, aircraft, suffix, altitude, rules, route]| Plan {
                    // so that every one has rules
                    departure: "KDEN".to_string(),
                    arrival,
                    route,
                    altitude,
                    flight_rules: rules,
                    aircraft_type: aircraft,
                    equipment_suffix: suffix,
                    ..Default::default()
                },
            )
            .collect();
        let shipped = fs::read_to_string(root.join(name)).unwrap();
        let ids = dir.join("ids.json");
        let loaded_with = |text: Option<&str>| {
            let _ = fs::remove_file(dir.join(name));
            if let Some(text) = text {
                fs::write(dir.join(name), text).unwrap();
            }
            let navdata = load_navdata(&ids, NaiveDate::default());
            let checker = loaded(ids.to_str().unwrap());
            (navdata.is_some(), checker.check_all(&plans))
        };
        let (is_there, verdicts) = loaded_with(Some(&shipped));
        assert!(is_there);
        let found = verdicts
            .iter()
            .filter(|verdict| !verdict.findings.is_empty());
        assert!(found.count() > 10);
        for text in [None, Some("{\"fixes\":")] {
            let (is_there, same) = loaded_with(text);
            assert!(!is_there);
            assert_eq!(same, verdicts);
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Run with `--features vzdv-site/bundled`.
    #[cfg(feature = "bundled")]
    #[test]
    fn a_bundled_build_carries_the_files_as_they_are_on_disk() {
        let root = Path::new("..");
        let dir = root.join(DEFAULT_IDS_ROUTES_DIR_NAME);
        let (files, problems) = vzdv::routes::rules::read_rule_files(&dir);
        assert_eq!(problems, []);
        let bundled = bundled::RULE_FILES.iter();
        let bundled: Vec<_> = bundled
            .map(|(name, text)| (name.to_string(), text.to_string()))
            .collect();
        assert_eq!(bundled, files);
        let list = std::fs::read_to_string(root.join(DEFAULT_AIRCRAFT_TYPES_FILE_NAME)).unwrap();
        assert_eq!(bundled::AIRCRAFT_TYPES, list);
        let procedures = std::fs::read_to_string(root.join(DEFAULT_PROCEDURES_FILE_NAME)).unwrap();
        assert_eq!(bundled::PROCEDURES, procedures);
        let navdata = std::fs::read_to_string(root.join(DEFAULT_NAVDATA_FILE_NAME)).unwrap();
        assert_eq!(bundled::NAVDATA, navdata);
        let airports = std::fs::read_to_string(root.join(DEFAULT_AIRPORTS_FILE_NAME)).unwrap();
        assert_eq!(bundled::AIRPORTS, airports);
        // whatever is beside ids.json
        let verdict = verdict(&loaded("no-such-directory/ids.json"));
        assert_eq!(verdict.level, VerdictLevel::Invalid);
        assert!(verdict.suggestion.unwrap().revision_known);
        let navdata = load_navdata(
            Path::new("no-such-directory/ids.json"),
            NaiveDate::default(),
        );
        assert!(navdata.is_some());
        assert!(load_airports(Path::new("no-such-directory/ids.json")).is_some());
    }
}
