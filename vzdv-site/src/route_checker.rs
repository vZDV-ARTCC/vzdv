//! The checker of filed routes, loaded at start-up.
//!
//! A build with the feature `bundled` has the rules (`ids_routes/`) and the
//! aircraft list (`aircraft_types.json`) inside, put there by `build.rs`. Any
//! other build reads both from the directory of `ids.json`. Without them the
//! site still runs: no route can be validated without the rules, and no rule
//! about engines is applied without the list.

use log::{error, info, warn};
use std::path::Path;
use vzdv::{
    config::ConfigIDS,
    ids_documents::IdsDocuments,
    routes::{
        aircraft::{AircraftTypes, DEFAULT_AIRCRAFT_TYPES_FILE_NAME},
        check::Checker,
        rules::{DEFAULT_IDS_ROUTES_DIR_NAME, RouteRules, Status},
    },
};

#[cfg(feature = "bundled")]
mod bundled {
    include!(concat!(env!("OUT_DIR"), "/route_rules.rs"));
}

/// Load the rules and the aircraft list, and log each problem and what the rules
/// are.
pub fn load(ids_config_path: &Path, ids: &ConfigIDS, documents: &IdsDocuments) -> Checker {
    let dir = ids_config_path.with_file_name(DEFAULT_IDS_ROUTES_DIR_NAME);
    let list = ids_config_path.with_file_name(DEFAULT_AIRCRAFT_TYPES_FILE_NAME);

    #[cfg(feature = "bundled")]
    let (rules, aircraft) = {
        let rules = RouteRules::load(bundled::RULE_FILES, ids, documents);
        rules.log_problems();
        let aircraft = AircraftTypes::from_json(bundled::AIRCRAFT_TYPES).map(Some);
        (rules, aircraft)
    };
    #[cfg(not(feature = "bundled"))]
    let (rules, aircraft) = (
        RouteRules::load_from_dir(&dir, ids, documents),
        AircraftTypes::load_from_disk(&list),
    );

    if rules.files.is_empty() {
        warn!(
            "No IDS route rules from \"{}\", so no filed route can be validated",
            dir.display()
        );
    } else {
        info!("IDS route rules: {}", summary(&rules));
    }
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
    Checker::new(rules, aircraft, ids)
}

/// `3 files, 24 rules (2 of them drafts), version 0123456789ab`.
fn summary(rules: &RouteRules) -> String {
    let drafts = rules.rules.iter().filter(|r| r.status == Status::Draft);
    format!(
        "{} files, {} rules ({} of them drafts), version {}",
        rules.files.len(),
        rules.rules.len(),
        drafts.count(),
        rules.version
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
    fn the_shipped_rules_and_aircraft_types_load_without_a_problem() {
        let checker = loaded("../ids.json");
        let rules = checker.rules();
        assert_eq!(rules.problems, []);
        let summary = summary(rules);
        assert!(summary.starts_with("11 files, "), "{summary}");
        assert!(summary.ends_with(&rules.version), "{summary}");
        let verdict = verdict(&checker);
        assert_eq!(verdict.level, VerdictLevel::Invalid);
        assert_eq!(verdict.not_applied, []);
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
        // whatever is beside ids.json
        let checker = loaded("no-such-directory/ids.json");
        assert_eq!(verdict(&checker).level, VerdictLevel::Invalid);
    }
}
