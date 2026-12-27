//! The IDS list's filter presets; their airports are in [`vzdv::ids_presets`].

pub(crate) use vzdv::ids_presets::TRACON_PRESETS;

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
