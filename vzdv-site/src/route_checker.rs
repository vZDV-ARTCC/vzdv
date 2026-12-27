//! The checker of filed routes, loaded at start-up.
//!
//! A build with the feature `bundled` has the rules (`ids_routes/`), the aircraft
//! list (`aircraft_types.json`) and the SIDs and STARs (`procedures.json`)
//! inside, put there by `build.rs`. Any other build reads them from the directory
//! of `ids.json`. Without them the site still runs: no route can be validated
//! without the rules, no rule about engines is applied without the list, and no
//! suggested route has the numbers of its SID and STAR without the last.

use itertools::Itertools;
use log::{error, info, warn};
use std::path::Path;
use vzdv::{
    config::ConfigIDS,
    ids_documents::IdsDocuments,
    routes::{
        aircraft::{AircraftTypes, DEFAULT_AIRCRAFT_TYPES_FILE_NAME},
        check::Checker,
        procedures::{DEFAULT_PROCEDURES_FILE_NAME, Procedures},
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
        assert!(summary.starts_with("11 files, "), "{summary}");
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
        // whatever is beside ids.json
        let verdict = verdict(&loaded("no-such-directory/ids.json"));
        assert_eq!(verdict.level, VerdictLevel::Invalid);
        assert!(verdict.suggestion.unwrap().revision_known);
    }
}
