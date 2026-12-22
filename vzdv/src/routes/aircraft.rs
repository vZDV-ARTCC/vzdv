//! The engine class of each aircraft type.
//!
//! `aircraft_types.json` at the repository root is made from the FAA's Aircraft
//! Characteristics Database by `scripts/aircraft_types/make_aircraft_types.py`.
//! It names its source. Of a type that isn't in it, nothing is known.

use super::rules::Engine;
use anyhow::Result;
use serde::Deserialize;
use std::{collections::HashMap, fs, io::ErrorKind, path::Path};

/// Default place to look for the list, beside `ids.json`.
pub const DEFAULT_AIRCRAFT_TYPES_FILE_NAME: &str = "aircraft_types.json";

/// The contents of `aircraft_types.json`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AircraftTypes {
    pub source: AircraftSource,
    /// By ICAO type designator.
    pub types: HashMap<String, Engine>,
}

/// Where the list comes from.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AircraftSource {
    pub name: String,
    /// The month of the FAA's file: `October 2024`.
    pub date: String,
    pub url: String,
    /// Of the FAA's file.
    pub sha256: String,
}

impl AircraftTypes {
    /// Read the file at the path; `None` if there isn't one.
    pub fn load_from_disk(path: &Path) -> Result<Option<Self>> {
        match fs::read_to_string(path) {
            Ok(text) => Ok(Some(Self::from_json(&text)?)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn from_json(text: &str) -> Result<Self> {
        Ok(serde_json::from_str(text)?)
    }

    /// The type's engine class. The designator is in capitals.
    pub fn engine(&self, designator: &str) -> Option<Engine> {
        self.types.get(designator).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shipped_list_loads_with_every_engine_class() {
        let list = AircraftTypes::load_from_disk(&Path::new("..").join("aircraft_types.json"));
        let list = list.unwrap().expect("aircraft_types.json is shipped");
        let count = |engine| list.types.values().filter(|e| **e == engine).count();
        assert_eq!(
            [Engine::Jet, Engine::Turboprop, Engine::Piston].map(count),
            [185, 73, 129]
        );
        assert_eq!(list.source.date, "October 2024");
        for (designator, engine) in [
            ("B738", Some(Engine::Jet)),
            ("SF50", Some(Engine::Jet)),
            ("PC12", Some(Engine::Turboprop)),
            ("C172", Some(Engine::Piston)),
            ("ZZZZ", None),
            // a tiltrotor, left out by the script
            ("V22", None),
        ] {
            assert_eq!(list.engine(designator), engine, "{designator}");
        }
    }

    #[test]
    fn a_missing_list_is_none_and_a_broken_one_an_error() {
        let path = std::env::temp_dir().join(format!("vzdv-aircraft-{}", std::process::id()));
        let _ = fs::remove_file(&path);
        assert_eq!(AircraftTypes::load_from_disk(&path).unwrap(), None);
        fs::write(&path, r#"{"types": {"V22": "turboshaft"}}"#).unwrap();
        assert!(AircraftTypes::load_from_disk(&path).is_err());
        fs::remove_file(&path).unwrap();
    }
}
