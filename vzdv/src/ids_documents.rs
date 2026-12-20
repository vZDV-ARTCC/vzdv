//! The SOPs and LOAs that apply to each IDS airport.
//!
//! `ids_documents.json` at the repository root, next to `ids.json`, lists for
//! each IDS airport the titles of its documents as the resources page names
//! them, without their order number: `BJC ATCT` stands for `BJC ATCT -
//! 7110.10A`, so a new revision keeps matching. The documents themselves are
//! the `resource` table's rows (see [`title_without_revision`]).

use crate::{config::ConfigIDS, sql::Resource};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io::ErrorKind, path::Path};

/// Default place to look for the mapping, beside `ids.json`.
pub const DEFAULT_IDS_DOCUMENTS_FILE_NAME: &str = "ids_documents.json";

/// The contents of `ids_documents.json`: by airport, its documents' titles
/// without their order numbers, in the order they're listed.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(transparent)]
pub struct IdsDocuments(pub BTreeMap<String, Vec<String>>);

/// An airport's documents found in the resources.
#[derive(Debug, Default)]
pub struct AirportDocuments<'a> {
    /// In the mapping's order; several resources for one title by name.
    pub found: Vec<&'a Resource>,
    /// The mapping's titles that match no resource.
    pub unknown: Vec<&'a str>,
}

/// Where the mapping and `ids.json` disagree.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct CoverageGaps {
    /// Airports in the mapping that aren't in `ids.json`.
    pub not_in_ids: Vec<String>,
    /// Airports in `ids.json` without an entry in the mapping.
    pub without_entry: Vec<String>,
}

impl IdsDocuments {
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

    /// The airport's documents among the resources. An airport without an
    /// entry has none.
    pub fn documents_for<'a>(
        &'a self,
        icao: &str,
        resources: &'a [Resource],
    ) -> AirportDocuments<'a> {
        let mut documents = AirportDocuments::default();
        for title in self.0.get(icao).into_iter().flatten() {
            let wanted = title.trim().to_lowercase();
            let mut matches: Vec<&Resource> = resources
                .iter()
                .filter(|resource| title_without_revision(&resource.name).to_lowercase() == wanted)
                .collect();
            if matches.is_empty() {
                documents.unknown.push(title);
            }
            // each resource once, where it was first listed
            matches.retain(|resource| !documents.found.iter().any(|found| found.id == resource.id));
            matches.sort_by(|a, b| a.name.cmp(&b.name));
            documents.found.extend(matches);
        }
        documents
    }

    /// The airports that are in one of the mapping and `ids.json` but not the
    /// other, each sorted.
    pub fn coverage_gaps(&self, ids: &ConfigIDS) -> CoverageGaps {
        let mut without_entry: Vec<String> = ids
            .0
            .keys()
            .filter(|icao| !self.0.contains_key(*icao))
            .cloned()
            .collect();
        without_entry.sort_unstable();
        CoverageGaps {
            not_in_ids: self
                .0
                .keys()
                .filter(|icao| !ids.0.contains_key(*icao))
                .cloned()
                .collect(),
            without_entry,
        }
    }
}

/// A resource's name without its order number at the end, trimmed: an
/// optional ` - `, then a number like `7110.10A` (four digits, a dot, digits,
/// any letters), then optionally ` CHG <n>`. `ZDV Facility Policy - 7210.1F
/// CHG 1` is `ZDV Facility Policy`; a name without a number is kept whole.
pub fn title_without_revision(name: &str) -> &str {
    let name = name.trim();
    let mut rest = name;
    // ` CHG <n>`
    if let Some((before, number)) = rest.rsplit_once(char::is_whitespace)
        && !number.is_empty()
        && number.chars().all(|c| c.is_ascii_digit())
        && let Some((before, chg)) = before.trim_end().rsplit_once(char::is_whitespace)
        && chg.eq_ignore_ascii_case("CHG")
    {
        rest = before;
    }
    let Some((before, number)) = rest.trim_end().rsplit_once(char::is_whitespace) else {
        return name;
    };
    if !is_order_number(number) {
        return name;
    }
    let before = before.trim_end();
    let before = before.strip_suffix(" -").unwrap_or(before).trim_end();
    if before.is_empty() { name } else { before }
}

/// Like `7110.10A`: four digits, a dot, at least one digit, then any letters.
fn is_order_number(token: &str) -> bool {
    let Some((series, revision)) = token.split_once('.') else {
        return false;
    };
    let letters = revision.trim_start_matches(|c: char| c.is_ascii_digit());
    series.len() == 4
        && series.chars().all(|c| c.is_ascii_digit())
        && letters.len() < revision.len()
        && letters.chars().all(|c| c.is_ascii_alphabetic())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{NaiveDate, TimeZone, Utc};

    /// The SOPs and LOAs on the facility's resources page, as the `resource`
    /// table holds them.
    fn facility_documents() -> Vec<Resource> {
        include_str!("../tests/data/facility_documents.tsv")
            .lines()
            .zip(1..)
            .map(|(line, id)| {
                let [category, name, file_name, updated] =
                    line.split('\t').collect::<Vec<_>>().try_into().unwrap();
                let date = NaiveDate::parse_from_str(updated, "%Y-%m-%d").unwrap();
                Resource {
                    id,
                    category: category.to_string(),
                    name: name.to_string(),
                    file_name: Some(file_name.to_string()),
                    link: None,
                    updated: Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0).unwrap()),
                    initials_since: None,
                }
            })
            .collect()
    }

    fn shipped() -> IdsDocuments {
        IdsDocuments::from_json(&fs::read_to_string("../ids_documents.json").unwrap()).unwrap()
    }

    fn resource(id: u32, name: &str) -> Resource {
        Resource {
            id,
            category: "SOPs".to_string(),
            name: name.to_string(),
            ..Default::default()
        }
    }

    fn names<'a>(documents: &AirportDocuments<'a>) -> Vec<&'a str> {
        documents.found.iter().map(|r| r.name.as_str()).collect()
    }

    #[test]
    fn shipped_mapping_covers_exactly_the_ids_airports() {
        let ids: ConfigIDS =
            serde_json::from_str(&fs::read_to_string("../ids.json").unwrap()).unwrap();
        let mapping = shipped();
        assert_eq!(mapping.0.len(), 15);
        assert_eq!(mapping.coverage_gaps(&ids), CoverageGaps::default());
        assert!(mapping.0.values().all(|titles| !titles.is_empty()));
    }

    #[test]
    fn coverage_gaps_name_the_airports_on_one_side_only() {
        let ids: ConfigIDS =
            serde_json::from_str(&fs::read_to_string("../ids.json").unwrap()).unwrap();
        let mut mapping = shipped();
        mapping.0.remove("KGUR");
        mapping.0.remove("KAPA");
        mapping
            .0
            .insert("KDRO".to_string(), vec!["DRO ATCT".to_string()]);
        assert_eq!(
            mapping.coverage_gaps(&ids),
            CoverageGaps {
                not_in_ids: vec!["KDRO".to_string()],
                without_entry: vec!["KAPA".to_string(), "KGUR".to_string()],
            }
        );
    }

    #[test]
    fn titles_drop_the_order_number_only() {
        for (name, title) in [
            ("BJC ATCT - 7110.10A", "BJC ATCT"),
            ("CYS FCT/RAPCON 7110.10A", "CYS FCT/RAPCON"),
            ("ZDV - 7110.65D", "ZDV"),
            ("ZDV Facility Policy - 7210.1F CHG 1", "ZDV Facility Policy"),
            ("D01 TRACON - 7110.1E", "D01 TRACON"),
            ("  APA ATCT - 7110.10D  ", "APA ATCT"),
            ("D01-ZDV (GJT Sector)", "D01-ZDV (GJT Sector)"),
            ("RAP/RCA ATCT/RAPCON", "RAP/RCA ATCT/RAPCON"),
            ("ZLA-ZDV", "ZLA-ZDV"),
            // not an order number: kept whole
            ("Something - 711.10A", "Something - 711.10A"),
            ("Something - 7110.", "Something - 7110."),
            ("Something - 7110.A", "Something - 7110.A"),
            ("Something CHG 1", "Something CHG 1"),
            ("7110.10A", "7110.10A"),
        ] {
            assert_eq!(title_without_revision(name), title, "{name}");
        }
    }

    #[test]
    fn titles_match_whatever_the_case_and_revision() {
        let resources = [
            resource(1, "bjc atct - 7110.10B"),
            resource(2, "D01-ZDV (GJT Sector)"),
        ];
        let mapping = IdsDocuments(BTreeMap::from([(
            "KBJC".to_string(),
            vec!["BJC ATCT".to_string(), "d01-zdv".to_string()],
        )]));
        let documents = mapping.documents_for("KBJC", &resources);
        assert_eq!(names(&documents), ["bjc atct - 7110.10B"]);
        // `D01-ZDV` isn't `D01-ZDV (GJT Sector)`
        assert_eq!(documents.unknown, ["d01-zdv"]);
    }

    #[test]
    fn several_matches_are_listed_by_name_in_the_mapping_order() {
        let resources = [
            resource(1, "ZDV-ZLC"),
            resource(2, "ZDV - 7110.65E"),
            resource(3, "BJC ATCT"),
            resource(4, "ZDV - 7110.65D"),
        ];
        let mapping = IdsDocuments(BTreeMap::from([(
            "KGUR".to_string(),
            vec!["ZDV".to_string(), "BJC ATCT".to_string(), "zdv".to_string()],
        )]));
        let documents = mapping.documents_for("KGUR", &resources);
        // the second `zdv` finds nothing new, and isn't unknown
        assert_eq!(
            names(&documents),
            ["ZDV - 7110.65D", "ZDV - 7110.65E", "BJC ATCT"]
        );
        assert!(documents.unknown.is_empty());
    }

    #[test]
    fn unknown_documents_are_left_out_and_reported() {
        let resources = facility_documents();
        let mapping = IdsDocuments(BTreeMap::from([(
            "KBJC".to_string(),
            vec![
                "BJC ATCT".to_string(),
                "BJC-D01".to_string(),
                "D01-ZDV".to_string(),
            ],
        )]));
        let documents = mapping.documents_for("KBJC", &resources);
        assert_eq!(names(&documents), ["BJC ATCT - 7110.10A", "D01-ZDV"]);
        assert_eq!(documents.unknown, ["BJC-D01"]);
    }

    #[test]
    fn an_airport_without_an_entry_has_no_documents() {
        let resources = facility_documents();
        let mapping = shipped();
        let documents = mapping.documents_for("KGXY", &resources);
        assert!(documents.found.is_empty());
        assert!(documents.unknown.is_empty());
    }

    #[test]
    fn every_shipped_title_matches_one_facility_document() {
        let resources = facility_documents();
        assert_eq!(resources.len(), 40);
        let mapping = shipped();
        for (icao, titles) in &mapping.0 {
            for title in titles {
                let single = IdsDocuments(BTreeMap::from([(icao.clone(), vec![title.clone()])]));
                let documents = single.documents_for(icao, &resources);
                assert_eq!(documents.found.len(), 1, "{icao} {title}");
                assert!(documents.unknown.is_empty(), "{icao} {title}");
            }
        }
        assert_eq!(
            names(&mapping.documents_for("KBJC", &resources)),
            [
                "BJC ATCT - 7110.10A",
                "D01 TRACON - 7110.1E",
                "Satellite-D01",
                "D01-ZDV"
            ]
        );
    }

    #[test]
    fn a_missing_file_is_none_and_invalid_json_an_error() {
        let dir = std::env::temp_dir().join(format!("vzdv-ids-documents-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(DEFAULT_IDS_DOCUMENTS_FILE_NAME);
        let _ = fs::remove_file(&path);
        assert!(IdsDocuments::load_from_disk(&path).unwrap().is_none());
        fs::write(&path, r#"{"KBJC": ["BJC ATCT"]}"#).unwrap();
        let loaded = IdsDocuments::load_from_disk(&path).unwrap().unwrap();
        assert_eq!(loaded.0["KBJC"], ["BJC ATCT"]);
        fs::write(&path, r#"{"KBJC": "BJC ATCT"}"#).unwrap();
        assert!(IdsDocuments::load_from_disk(&path).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}
