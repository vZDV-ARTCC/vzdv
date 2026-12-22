//! Whether an aircraft can fly RNAV SIDs and STARs, from its filed equipment.
//!
//! The FAA equipment suffix comes first: FAA Order JO 7110.65, TBL 2-3-10
//! (<https://www.faa.gov/air_traffic/publications/atpubs/atc_html/chap2_section_3.html>).
//! `/H` and `/O` say that the transponder has failed and leave the navigation
//! open.
//!
//! Without a suffix, item 10a of the ICAO form tells: FAA AIM Appendix 4,
//! TBL 4-2 (the codes), 4-7 and 4-13 (what an RNAV SID or STAR needs)
//! (<https://www.faa.gov/air_traffic/publications/atpubs/aim_html/appendix_4.html>).
//! It takes `R` (PBN approved) with `G` (GNSS), or `R` with `D` (DME) and `I`
//! (inertial).

/// Whether the aircraft can fly RNAV SIDs and STARs. The error says why that
/// isn't known.
///
/// The suffix is one letter (`L`). The codes are what the ICAO form has after
/// the aircraft type: `M-SDE2E3FGHIRWXY/LB1`.
pub fn rnav(suffix: &str, codes: &str) -> Result<bool, String> {
    let suffix = suffix.trim().to_uppercase();
    if !suffix.is_empty() {
        return match suffix.as_str() {
            "L" | "Z" | "G" | "S" | "V" | "I" | "C" | "Y" => Ok(true),
            "W" | "X" | "T" | "U" | "D" | "B" | "A" | "M" | "N" | "P" => Ok(false),
            _ => Err(format!("equipment suffix /{suffix} does not tell RNAV")),
        };
    }

    let codes = codes.trim().to_uppercase();
    if codes.is_empty() {
        return Err("no equipment filed".to_string());
    }
    let not_known = || {
        let codes = codes.trim_start_matches('-');
        Err(format!("equipment {codes} does not tell RNAV"))
    };
    // the wake category goes; the transponder's codes are after the slash
    let Some((_, after_wake)) = codes.split_once('-') else {
        return not_known();
    };
    let item_10a = after_wake.split('/').next().unwrap_or_default();
    if item_10a.is_empty() {
        return Err("no equipment filed".to_string());
    }
    let has = |code: &str| equipment_codes(item_10a).contains(&code);
    if has("R") && (has("G") || (has("D") && has("I"))) {
        Ok(true)
    } else if !has("R") && !has("G") && !has("I") {
        Ok(false)
    } else {
        not_known()
    }
}

/// The codes of item 10a: a letter, with its digit if it has one (`E2`, `J1`).
fn equipment_codes(item_10a: &str) -> Vec<&str> {
    let mut starts: Vec<usize> = item_10a
        .char_indices()
        .filter(|(_, c)| !c.is_ascii_digit())
        .map(|(index, _)| index)
        .collect();
    starts.push(item_10a.len());
    starts
        .windows(2)
        .filter_map(|ends| item_10a.get(ends[0]..ends[1]))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_faa_suffix_letter_reads_as_the_table_has_it() {
        for letter in 'A'..='Z' {
            // TBL 2-3-10: RNAV or GNSS; neither; "any" with a failed
            // transponder or Mode C; no such suffix
            let expected = match letter {
                'L' | 'Z' | 'G' | 'S' | 'V' | 'I' | 'C' | 'Y' => Some(true),
                'W' | 'X' | 'T' | 'U' | 'D' | 'B' | 'A' | 'M' | 'N' | 'P' => Some(false),
                'H' | 'O' | 'E' | 'F' | 'J' | 'K' | 'Q' | 'R' => None,
                _ => unreachable!("{letter} is in the table"),
            };
            // whatever the ICAO codes say
            for codes in ["", "M-SDGIR/S", "L-S/C"] {
                let suffix = letter.to_string();
                assert_eq!(rnav(&suffix, codes).ok(), expected, "/{letter} {codes}");
            }
        }
        assert_eq!(rnav("l", ""), Ok(true));
        assert!(rnav("LL", "").is_err());
        assert_eq!(
            rnav("H", ""),
            Err("equipment suffix /H does not tell RNAV".to_string())
        );
    }

    #[test]
    fn without_a_suffix_the_icao_codes_tell() {
        for (codes, expected) in [
            // R with G; R with D and I
            ("M-SDE2E3FGHIRWXY/LB1", Some(true)),
            ("L-GR/S", Some(true)),
            ("H-DIR/S", Some(true)),
            ("m-sgr/c", Some(true)),
            // none of G, I and R
            ("L-S/C", Some(false)),
            ("L-SDF/C", Some(false)),
            ("L-N/N", Some(false)),
            // not enough of either
            ("L-SG/C", None),
            ("L-SGDI/C", None),
            ("L-SI/C", None),
            ("L-SR/C", None),
            ("L-SDR/C", None),
            ("L-SIR/C", None),
            // a letter with a digit is another code
            ("L-SG1R1/C", Some(false)),
            ("L-SE2J1M1P2/C", Some(false)),
            // what comes after the slash is the transponder
            ("L-S/GR", Some(false)),
            // not the ICAO form
            ("L", None),
            ("", None),
            ("M-", None),
            ("M-/C", None),
        ] {
            assert_eq!(rnav("", codes).ok(), expected, "{codes}");
        }
        assert_eq!(rnav(" ", ""), Err("no equipment filed".to_string()));
        assert_eq!(rnav("", "é-é1/é").ok(), Some(false));
    }

    #[test]
    fn a_letter_and_its_digit_are_one_code() {
        assert_eq!(
            equipment_codes("SDE2E3FGJ1P2Y"),
            ["S", "D", "E2", "E3", "F", "G", "J1", "P2", "Y"]
        );
        assert!(equipment_codes("").is_empty());
    }
}
