//! The airport groups the IDS list can be filtered to, one per TRACON, as
//! the facility's SOPs give them. Codes are as in the config's `[airports]`.

/// One group of airports in the IDS list's filter.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Preset {
    pub name: &'static str,
    pub codes: &'static [&'static str],
}

pub(crate) const TRACON_PRESETS: [Preset; 8] = [
    // D01 TRACON SOP 7110.1E: 2-2-3 (Class D APA, BJC, BKF, CFO; FNL FCT/Class E),
    // DEN; Table 3-4-3 and Appendix 6 (GXY, BDU, LMO, EIK)
    Preset {
        name: "D01",
        codes: &[
            "DEN", "APA", "BJC", "BKF", "CFO", "FNL", "GXY", "BDU", "LMO", "EIK",
        ],
    },
    // D01 SOP 2-3-5 "D01 Combined (DEN, GJT, PUB)"; GJT area: chapter 4 (GJT);
    // PUB area: chapter 5 (PUB, Fremont County 1V6)
    Preset {
        name: "D01 Combined",
        codes: &[
            "DEN", "APA", "BJC", "BKF", "CFO", "FNL", "GXY", "BDU", "LMO", "EIK", "GJT", "PUB",
            "1V6",
        ],
    },
    // COS ATCT/TRACON SOP 7110.10E: Appendix 1I (COS Class C, AFF and FCS
    // Class D), 2-4-3 d and 2-4-4 e (Meadow Lake FLY)
    Preset {
        name: "COS",
        codes: &["COS", "AFF", "FCS", "FLY"],
    },
    // RAP/RCA ATCT/RAPCON SOP
    Preset {
        name: "RAP",
        codes: &["RAP", "RCA"],
    },
    // CYS FCT/RAPCON SOP 7110.10A (names no other airport)
    Preset {
        name: "CYS",
        codes: &["CYS"],
    },
    // GJT area of D01, Junction RADAR (JR): D01 TRACON SOP 7110.1E chapter 4
    // and the D01-ZDV (GJT Sector) LOA, whose delegated airspace (points A to J)
    // holds no other airport of the config; GJT FCT SOP 7110.5A, GJT-D01 LOA
    Preset {
        name: "GJT",
        codes: &["GJT"],
    },
    // PUB ATCT SOP 7110.6A; D01 SOP chapter 5 (1V6)
    Preset {
        name: "PUB",
        codes: &["PUB", "1V6"],
    },
    // ASE ATCT/TRACAB SOP 7110.10D, 6-5-1 "Rifle/Eagle Co. Arrivals"
    Preset {
        name: "ASE",
        codes: &["ASE", "EGE", "RIL"],
    },
];

#[cfg(test)]
mod tests {
    use super::TRACON_PRESETS;
    use crate::endpoints::ids::tests::example_config;
    use std::collections::HashSet;

    #[test]
    fn every_preset_airport_is_a_config_airport() {
        let airports = example_config().airports;
        let codes: HashSet<&str> = airports.all.iter().map(|a| a.code.as_str()).collect();
        let mut names = HashSet::new();
        for preset in TRACON_PRESETS {
            assert!(names.insert(preset.name), "{} twice", preset.name);
            let unique: HashSet<_> = preset.codes.iter().collect();
            assert_eq!(unique.len(), preset.codes.len(), "{}", preset.name);
            for code in preset.codes {
                assert!(codes.contains(code), "{} lists {code}", preset.name);
            }
        }
        let preset = |name: &str| -> HashSet<&'static str> {
            TRACON_PRESETS
                .iter()
                .find(|preset| preset.name == name)
                .unwrap_or_else(|| panic!("no {name} preset"))
                .codes
                .iter()
                .copied()
                .collect()
        };
        // D01 Combined is D01 with the GJT and PUB areas (D01 SOP 2-3-5,
        // chapters 4 and 5)
        let areas: HashSet<&str> = ["D01", "GJT", "PUB"].into_iter().flat_map(preset).collect();
        assert_eq!(preset("D01 Combined"), areas);
        // the GJT area holds no other airport of the config (vzdv-work#89)
        assert_eq!(preset("GJT"), HashSet::from(["GJT"]));
    }
}
