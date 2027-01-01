//! The cruise altitude for the direction of flight.
//!
//! FAA Order JO 7110.65, paragraph 4-5-2, table 4-5-1 ([`URL`], read 2026-12-28), by the
//! magnetic course:
//!
//! | | 0 through 179 | 180 through 359 |
//! |---|---|---|
//! | Below 3,000 ft above the surface | any altitude | any altitude |
//! | At and below FL410 | odd thousands: 3,000, FL330 | even thousands: 4,000, FL320 |
//! | Above FL410 | FL450, FL490, FL530 | FL430, FL470, FL510 |
//!
//! 14 CFR 91.179 (<https://www.ecfr.gov/current/title-14/section-91.179>) has the same up to
//! FL410, for a flight outside controlled airspace. The table's rows for one-way routes,
//! altitude reservations and refueling tracks are not looked at.
//!
//! The course is that of the great circle between the two airports, at the flight's end in
//! ZDV: where it leaves the departure airport or, when only the arrival is one of ZDV's, where
//! it comes to that. The surface is that airport's elevation. On a course within
//! [`MARGIN_DEG`] of magnetic north or south nothing is said, because the route itself may go
//! either way.
//!
//! `airports.json` at the repository root, made by `scripts/airports/make_airports.py`, says
//! where airports are, and has the elevation of ZDV's and the magnetic variation there. Its
//! script's docstring says from what.

use super::navdata::Position;
use anyhow::Result;
use serde::Deserialize;
use std::{collections::HashMap, fs, io::ErrorKind, path::Path};

/// Default place to look for the file, beside `ids.json`.
pub const DEFAULT_AIRPORTS_FILE_NAME: &str = "airports.json";

/// What the check is called where the others have a rule's id.
pub const RULE: &str = "jo-7110.65/4-5-2";
pub const DOCUMENT: &str = "FAA JO 7110.65";
pub const SECTION: &str = "4-5-2; TBL 4-5-1";
pub const URL: &str =
    "https://www.faa.gov/air_traffic/publications/atpubs/atc_html/chap4_section_5.html#4-5-2";

/// How close to magnetic north or south a course is too close to tell, in degrees.
pub const MARGIN_DEG: f64 = 10.0;
/// Below this height above the surface any altitude will do.
const FREE_BELOW_FT: u32 = 3_000;

/// The contents of `airports.json`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Airports {
    pub source: AirportsSource,
    /// By the code as the IDS writes it: `KDEN`, `1V6`, `EGLL`.
    airports: HashMap<String, Position>,
    /// Those of the config.
    zdv: HashMap<String, ZdvAirport>,
    /// The file's text.
    #[serde(skip)]
    pub(super) text: String,
}

/// Where the file comes from.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AirportsSource {
    pub airports_url: String,
    pub airports_license: String,
    pub airports_csv_sha256: String,
    pub variation_name: String,
    pub variation_url: String,
    /// The day the variation is worked out for, as a decimal year.
    pub variation_year: f64,
    pub variation_zip_sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct ZdvAirport {
    elevation_ft: u32,
    /// From true to magnetic north, east positive.
    variation_deg: f64,
}

/// The half of the compass a course is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// 0 through 179 degrees.
    East,
    /// 180 through 359 degrees.
    West,
}

/// An altitude that is wrong for the direction of flight.
#[derive(Debug, Clone, PartialEq)]
pub struct WrongAltitude {
    /// In degrees magnetic.
    pub course: f64,
    /// The nearest right altitudes, in feet: the one below, then the one above.
    pub instead_ft: Vec<u32>,
}

impl Direction {
    pub fn of(course: f64) -> Self {
        if course < 180.0 {
            Self::East
        } else {
            Self::West
        }
    }

    /// The table's altitudes from 3,000 ft above the surface up, in feet and in order.
    fn altitudes_ft(self) -> impl Iterator<Item = u32> {
        let (low, high) = match self {
            Self::East => (1..=41, 45..100),
            Self::West => (2..=40, 43..100),
        };
        let thousands = low.step_by(2).chain(high.step_by(4));
        thousands.map(|thousands| thousands * 1_000)
    }

    /// The nearest right altitudes below and above, or none if this one is right.
    pub fn instead_of(self, filed_ft: u32) -> Vec<u32> {
        if self.altitudes_ft().any(|feet| feet == filed_ft) {
            return Vec::new();
        }
        let below = self
            .altitudes_ft()
            .take_while(|feet| *feet < filed_ft)
            .last();
        let above = self.altitudes_ft().find(|feet| *feet > filed_ft);
        below.into_iter().chain(above).collect()
    }

    /// The altitudes in words, for a finding.
    pub(super) fn altitudes_text(self) -> &'static str {
        match self {
            Self::East => "an odd thousand up to FL410, then FL450, FL490 and so on",
            Self::West => "an even thousand up to FL400, then FL430, FL470 and so on",
        }
    }
}

impl Airports {
    /// Read the file at the path; `None` if there isn't one.
    pub fn load_from_disk(path: &Path) -> Result<Option<Self>> {
        match fs::read_to_string(path) {
            Ok(text) => Ok(Some(Self::from_json(&text)?)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn from_json(text: &str) -> Result<Self> {
        let airports: Self = serde_json::from_str(text)?;
        Ok(Self {
            text: text.to_string(),
            ..airports
        })
    }

    pub fn len(&self) -> usize {
        self.airports.len()
    }

    pub fn is_empty(&self) -> bool {
        self.airports.is_empty()
    }

    /// What is wrong with a filed altitude for the flight's direction, if anything is. The
    /// error says why that can't be told.
    pub(super) fn wrong_altitude(
        &self,
        departure: &str,
        arrival: &str,
        filed_ft: u32,
    ) -> Result<Option<WrongAltitude>, String> {
        let (course, end) = self.course(departure, arrival)?;
        if filed_ft < end.elevation_ft + FREE_BELOW_FT {
            return Ok(None);
        }
        let from_north_or_south = (course % 180.0).min(180.0 - course % 180.0);
        if from_north_or_south <= MARGIN_DEG {
            return Err(format!(
                "the course of {course:.0} degrees magnetic is within {MARGIN_DEG} degrees of north or south"
            ));
        }
        let instead_ft = Direction::of(course).instead_of(filed_ft);
        Ok((!instead_ft.is_empty()).then_some(WrongAltitude { course, instead_ft }))
    }

    /// The magnetic course at the flight's end in ZDV, and that end.
    fn course(&self, departure: &str, arrival: &str) -> Result<(f64, ZdvAirport), String> {
        let place = |code: &str, end: &str| match code {
            "" => Err(format!("no {end} filed")),
            _ => by_code(&self.airports, code)
                .ok_or_else(|| format!("{code} is not in the list of airports")),
        };
        let (from, to) = (place(departure, "departure")?, place(arrival, "arrival")?);
        if from == to {
            return Err("the flight ends where it starts".to_string());
        }
        let (end, true_course) = if let Some(end) = by_code(&self.zdv, departure) {
            (end, from.course_to(to))
        } else if let Some(end) = by_code(&self.zdv, arrival) {
            (end, to.course_to(from) + 180.0)
        } else {
            return Err(format!("neither {departure} nor {arrival} is one of ZDV's"));
        };
        Ok(((true_course - end.variation_deg).rem_euclid(360.0), end))
    }
}

/// What a map has of an airport, by its ICAO or FAA code as filed: `KDEN`, `1V6`, `K1V6`.
fn by_code<T: Copy>(map: &HashMap<String, T>, code: &str) -> Option<T> {
    let faa = code.strip_prefix('K').filter(|_| code.len() == 4);
    map.get(code).or_else(|| map.get(faa?)).copied()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(crate) fn shipped() -> Airports {
        let path = Path::new("..").join(DEFAULT_AIRPORTS_FILE_NAME);
        let airports = Airports::load_from_disk(&path).unwrap();
        airports.expect("airports.json is shipped")
    }

    /// Table 4-5-1, with its own examples.
    #[test]
    fn the_right_altitudes_are_those_of_the_faas_table() {
        let right: &[u32] = &[];
        // course, filed, what to file instead: all in hundreds of feet
        let table: &[(f64, u32, &[u32])] = &[
            // 0 through 179, at and below FL410: odd
            (0.0, 30, right),
            (45.0, 50, right),
            (95.0, 40, &[30, 50]),
            (179.0, 90, right),
            (179.0, 100, &[90, 110]),
            (120.0, 170, right),
            (120.0, 180, &[170, 190]),
            (30.0, 190, right),
            (89.0, 280, &[270, 290]),
            (91.0, 310, right),
            (91.0, 330, right),
            (91.0, 360, &[350, 370]),
            (91.0, 400, &[390, 410]),
            (150.0, 410, right),
            // 180 through 359: even
            (180.0, 40, right),
            (181.0, 60, right),
            (225.0, 50, &[40, 60]),
            (225.0, 170, &[160, 180]),
            (270.0, 180, right),
            (300.0, 290, &[280, 300]),
            (300.0, 320, right),
            (300.0, 340, right),
            (359.0, 350, &[340, 360]),
            (359.0, 400, right),
            (200.0, 410, &[400, 430]),
            // above FL410: every 4,000 ft
            (10.0, 420, &[410, 450]),
            (80.0, 430, &[410, 450]),
            (80.0, 450, right),
            (80.0, 470, &[450, 490]),
            (170.0, 490, right),
            (170.0, 530, right),
            (190.0, 420, &[400, 430]),
            (190.0, 430, right),
            (280.0, 450, &[430, 470]),
            (280.0, 470, right),
            (350.0, 510, right),
            // no whole thousand is neither
            (91.0, 345, &[330, 350]),
            (270.0, 95, &[80, 100]),
            (270.0, 405, &[400, 430]),
            // the last that three digits can be
            (91.0, 999, &[970]),
        ];
        for (course, filed, instead) in table {
            let instead: Vec<u32> = instead.iter().map(|hundreds| hundreds * 100).collect();
            let found = Direction::of(*course).instead_of(filed * 100);
            assert_eq!(found, instead, "{course} at {filed}");
        }
    }

    /// The courses were worked out apart from this code, with vectors.
    #[test]
    fn a_course_is_magnetic_and_at_the_end_in_zdv() {
        let airports = shipped();
        for (departure, arrival, expected) in [
            ("KDEN", "KLAS", 241.4),
            ("KDEN", "KORD", 67.8),
            ("KDEN", "KSLC", 274.5),
            ("KDEN", "KDFW", 128.9),
            ("KDEN", "KCOS", 173.8),
            ("KCOS", "KDEN", 353.9),
            ("KPUB", "KDEN", 348.0),
            // far away it is another one at the other end: over Greenland
            ("KDEN", "EGLL", 33.5),
            ("EGLL", "KDEN", 213.5),
            ("KLAX", "KCOS", 63.2),
            // by either code
            ("KDEN", "1V6", 186.1),
            ("KDEN", "K1V6", 186.1),
        ] {
            let (course, _) = airports.course(departure, arrival).unwrap();
            assert!(
                (course - expected).abs() < 0.1,
                "{departure} to {arrival}: {course}"
            );
        }
    }

    #[test]
    fn it_says_why_a_direction_cannot_be_told() {
        let airports = shipped();
        let judged = |departure, arrival, filed| airports.wrong_altitude(departure, arrival, filed);
        for (departure, arrival, reason) in [
            ("", "KDEN", "no departure filed"),
            ("KDEN", "", "no arrival filed"),
            ("KDEN", "ZZZZ", "ZZZZ is not in the list of airports"),
            ("KDEN", "é", "é is not in the list of airports"),
            ("KDEN", "KDEN", "the flight ends where it starts"),
            ("KLAX", "KJFK", "neither KLAX nor KJFK is one of ZDV's"),
            (
                "KDEN",
                "KCOS",
                "the course of 174 degrees magnetic is within 10 degrees of north or south",
            ),
        ] {
            assert_eq!(judged(departure, arrival, 34_000), Err(reason.to_string()));
        }
    }

    /// KDEN is at 5,431 ft.
    #[test]
    fn any_altitude_is_right_under_3000_ft_above_the_airport() {
        let airports = shipped();
        let instead = |filed| {
            let wrong = airports.wrong_altitude("KDEN", "KLAS", filed).unwrap();
            wrong.map(|wrong| wrong.instead_ft)
        };
        assert_eq!(instead(7_000), None);
        assert_eq!(instead(8_400), None);
        assert_eq!(instead(8_500), Some(vec![8_000, 10_000]));
        assert_eq!(instead(9_000), Some(vec![8_000, 10_000]));
        assert_eq!(instead(10_000), None);
    }

    /// The config's airports, which `runways.json` has too, are all in the file.
    #[test]
    fn the_shipped_file_has_every_airport_of_the_config() {
        let airports = shipped();
        let config = crate::runways::RunwayData::load_from_disk(Path::new("../runways.json"));
        for code in config.unwrap().airports.keys() {
            let code = crate::ids::ids_ident(code);
            assert!(by_code(&airports.zdv, &code).is_some(), "{code}");
            assert!(by_code(&airports.airports, &code).is_some(), "{code}");
        }
        assert!(airports.len() > 10_000);
        let variations = airports.zdv.values().map(|airport| airport.variation_deg);
        assert!({ variations }.all(|degrees| (3.0..11.0).contains(&degrees)));
    }
}
