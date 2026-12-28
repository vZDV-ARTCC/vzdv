//! The current SIDs and STARs, for the routes the check suggests.
//!
//! `procedures.json` at the repository root is made from the FAA's NASR
//! subscription by `scripts/navdata/make_navdata.py`, together with the navigation
//! data ([`super::navdata`]). It names its source and the 28 days it is for.
//! Nothing is known of a procedure that isn't in it.

use super::rules::{Effect, Name, Requirement, RouteRules};
use crate::ids::ids_ident;
use anyhow::Result;
use chrono::NaiveDate;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::ErrorKind,
    path::Path,
};

/// Default place to look for the file, beside `ids.json`.
pub const DEFAULT_PROCEDURES_FILE_NAME: &str = "procedures.json";

/// The contents of `procedures.json`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Procedures {
    pub source: ProcedureSource,
    pub cycle: Cycle,
    /// KDEN's SIDs, and those the rules files name, by the name a flight plan files,
    /// without the revision.
    pub departures: BTreeMap<String, Departure>,
    pub arrivals: BTreeMap<String, Arrival>,
    /// The file's text.
    #[serde(skip)]
    pub(super) text: String,
}

/// Where the file comes from: the FAA's two archives.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcedureSource {
    pub name: String,
    pub url: String,
    pub dp_sha256: String,
    pub star_sha256: String,
}

/// The first and the last day the data is in force.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cycle {
    pub from: NaiveDate,
    pub to: NaiveDate,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Departure {
    /// Every airport it serves, by its FAA code: `APA`.
    pub airports: Vec<String>,
    pub revision: u8,
    /// The points that the routes from every runway end with. None for a SID
    /// that starts at DEN, and for one of radar vectors only.
    pub path: Vec<String>,
    /// By name, the fix it ends at: its points, from the path's last on.
    pub transitions: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Arrival {
    pub revision: u8,
    /// The fixes its transitions start at.
    pub transitions: Vec<String>,
}

impl Cycle {
    pub fn has_ended(self, today: NaiveDate) -> bool {
        today > self.to
    }
}

impl Procedures {
    /// Read the file at the path; `None` if there isn't one.
    pub fn load_from_disk(path: &Path) -> Result<Option<Self>> {
        match fs::read_to_string(path) {
            Ok(text) => Ok(Some(Self::from_json(&text)?)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn from_json(text: &str) -> Result<Self> {
        let procedures: Self = serde_json::from_str(text)?;
        Ok(Self {
            text: text.to_string(),
            ..procedures
        })
    }

    /// The current revision of a SID or STAR.
    pub fn revision(&self, name: &str) -> Option<u8> {
        let departure = self.departures.get(name).map(|sid| sid.revision);
        departure.or_else(|| self.arrivals.get(name).map(|star| star.revision))
    }

    /// The SIDs and STARs that the rules files list or their rules ask for, and
    /// that are not here. `DEN`, `BKF` and `APRES` are left out: no such SID is in the FAA's
    /// data.
    pub fn missing<'a>(&self, rules: &'a RouteRules) -> BTreeSet<&'a str> {
        let listed = rules.files.iter().flat_map(|file| &file.procedures);
        let sequences = rules.rules.iter().filter_map(|rule| match &rule.effect {
            Effect::Requires(Requirement::Route { one_of, .. }) => Some(one_of),
            _ => None,
        });
        let asked = sequences.flatten().flatten().filter_map(|name| match name {
            Name::Procedure(name) => Some(name),
            Name::Exact(_) => None,
        });
        let names = listed.chain(asked).map(String::as_str);
        names
            .filter(|name| !["DEN", "BKF", "APRES"].contains(name) && self.revision(name).is_none())
            .collect()
    }
}

impl Departure {
    /// Whether it serves the airport with this ICAO code.
    pub(super) fn serves(&self, icao: &str) -> bool {
        self.airports.iter().any(|faa| ids_ident(faa) == icao)
    }

    /// Whether it is flown on radar vectors: it leads over no point, so the filed
    /// route follows it as it is.
    pub(super) fn is_vectors(&self) -> bool {
        self.path.is_empty() && self.transitions.is_empty()
    }

    /// Whether it leads over this point, on its path or on a transition.
    pub(super) fn has_point(&self, point: &str) -> bool {
        let mut points = self.path.iter().chain(self.transitions.values().flatten());
        points.any(|own| own == point)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::ConfigIDS, ids_documents::IdsDocuments};
    use std::collections::BTreeMap;

    fn shipped() -> Procedures {
        let path = Path::new("..").join(DEFAULT_PROCEDURES_FILE_NAME);
        Procedures::load_from_disk(&path)
            .unwrap()
            .expect("procedures.json is shipped")
    }

    #[test]
    fn the_shipped_procedures_load_with_their_cycle_and_numbers() {
        let procedures = shipped();
        let counts = (procedures.departures.len(), procedures.arrivals.len());
        assert_eq!(counts, (32, 31));
        // 28 days with the first and the last
        let Cycle { from, to } = procedures.cycle;
        assert_eq!((to - from).num_days(), 27);
        for (name, revision) in [
            ("BAYLR", Some(6)),
            ("CHOWW", Some(4)),
            ("GRAND", Some(2)),
            // no SID of the FAA's data, and a fix
            ("DEN", None),
            ("TEHRU", None),
        ] {
            assert_eq!(procedures.revision(name), revision, "{name}");
        }
        let serving = |icao: &str| {
            let sids = procedures.departures.values();
            sids.filter(|sid| sid.serves(icao)).count()
        };
        for (icao, count) in [
            ("KDEN", 20),
            ("KAPA", 8),
            ("KBKF", 4),
            ("KLMO", 4),
            ("KEIK", 0),
            // its own, not the one at the Grand Canyon
            ("KGJT", 1),
            ("KEGE", 3),
        ] {
            assert_eq!(serving(icao), count, "{icao}");
        }
        for (name, sid) in &procedures.departures {
            for (transition, points) in &sid.transitions {
                assert_eq!(points.last(), Some(transition), "{name}");
                let start = sid.path.last().map_or("DEN", String::as_str);
                assert_eq!(points[0], start, "{name}.{transition}");
            }
        }
    }

    #[test]
    fn missing_procedures_are_none_and_broken_ones_an_error() {
        let path = std::env::temp_dir().join(format!("vzdv-procedures-{}", std::process::id()));
        let _ = fs::remove_file(&path);
        assert_eq!(Procedures::load_from_disk(&path).unwrap(), None);
        fs::write(&path, r#"{"departures": {}}"#).unwrap();
        assert!(Procedures::load_from_disk(&path).is_err());
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_procedure_of_the_rules_that_is_not_here_is_missing() {
        let ids = ConfigIDS::load_from_disk(Path::new("../ids.json")).unwrap();
        let (files, _) = super::super::rules::read_rule_files(Path::new("../ids_routes"));
        let rules = RouteRules::load(&files, &ids, &IdsDocuments(BTreeMap::new()));
        let mut procedures = shipped();
        // DEN, BKF and APRES are known not to be there
        assert_eq!(procedures.missing(&rules), BTreeSet::new());
        procedures.departures.remove("BAYLR");
        procedures.arrivals.remove("CHOWW");
        assert_eq!(procedures.missing(&rules), ["BAYLR", "CHOWW"].into());
    }
}
