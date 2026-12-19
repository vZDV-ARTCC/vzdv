//! Runways of the facility's airports, and the runway the wind favors.
//!
//! The data is `runways.json` at the repository root, made by
//! `scripts/runways/make_runways.py` from OurAirports (public domain). Its
//! headings are true degrees, the reference of a METAR's wind; a heading taken
//! from a runway number is magnetic, and is left unconverted.

use anyhow::{Result, bail};
use itertools::Itertools;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::Path};

/// A wind this strong or lighter keeps the longest runway.
pub const CALM_MAX_KT: u8 = 3;

/// Headwinds closer than this are a tie.
const HEADWIND_TIE_KT: f64 = 0.05;

/// The contents of `runways.json`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunwayData {
    /// By config airport code: the FAA identifier without the K, like "DEN".
    pub airports: BTreeMap<String, AirportRunways>,
    /// Config airport codes that have no runway data.
    pub missing: Vec<String>,
    pub source: RunwaySource,
}

/// Where the data came from.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunwaySource {
    pub url: String,
    pub license: String,
    pub airports_csv_sha256: String,
    pub runways_csv_sha256: String,
}

/// One airport's runways.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AirportRunways {
    /// The OurAirports identifier the config code matched, like "K00C".
    pub ident: String,
    pub runways: Vec<Runway>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Runway {
    /// Usually two; a helipad can have one.
    pub ends: Vec<RunwayEnd>,
    pub length_ft: Option<u32>,
    pub width_ft: Option<u32>,
    /// As OurAirports gives it, like "ASP", "TURF-G" or "WATER".
    pub surface: String,
    pub closed: bool,
    pub kind: RunwayKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RunwayKind {
    Land,
    Water,
    Helipad,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunwayEnd {
    /// Like "08", "16L" or "H1".
    pub ident: String,
    /// Degrees true, in (0, 360]. `None` if nothing gave one.
    pub heading_true: Option<f64>,
    pub heading_source: Option<HeadingSource>,
}

/// Where an end's heading came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum HeadingSource {
    /// OurAirports' true heading of the end, or of the other end plus 180.
    File,
    /// The bearing from this end's threshold to the other end's.
    Thresholds,
    /// The runway number times 10: magnetic, not converted to true.
    RunwayNumber,
}

/// The wind as the runway choice reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Wind {
    Calm,
    Variable { speed_kt: u8 },
    From { direction_true: u16, speed_kt: u8 },
}

impl Wind {
    /// From the wind of [`crate::aviation::AirportWeather`]: (direction true,
    /// speed, gust), `None` when the METAR reports no wind. Today the parser
    /// gives a variable wind ("VRB05KT") a direction of 0, and calm
    /// ("00000KT") is (0, 0, 0); a north wind is 360. Adapt this one function
    /// if that representation changes.
    ///
    /// The gust is dropped: the choice uses the sustained speed.
    pub fn from_metar(wind: Option<(u16, u8, u8)>) -> Option<Self> {
        let (direction, speed_kt, _gust) = wind?;
        Some(match (direction, speed_kt) {
            (_, 0) => Self::Calm,
            (0, speed_kt) => Self::Variable { speed_kt },
            (direction_true, speed_kt) => Self::From {
                direction_true,
                speed_kt,
            },
        })
    }
}

/// Why a runway was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ChoiceReason {
    /// The end with the most headwind.
    Headwind,
    /// The runway with the most headwind is straight across the wind, so
    /// neither of its ends is favored: the whole runway.
    Crosswind,
    /// A wind of [`CALM_MAX_KT`] or less: the longest runway, and its end
    /// into the wind when one is favored.
    Light,
    /// Calm: the longest runway.
    Calm,
    /// A variable wind: the longest runway.
    Variable,
}

/// The runway the wind favors, from [`AirportRunways::runway_in_use`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunwayInUse {
    /// The end into the wind, like "26", or, when the wind favors no end, the
    /// whole runway, like "08/26".
    pub runway: String,
    pub reason: ChoiceReason,
    /// The wind the choice was made from.
    pub wind: Wind,
    /// The wind on the chosen end; `None` when a whole runway was chosen.
    pub end: Option<EndWind>,
}

/// The wind on a runway end.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct EndWind {
    pub heading_true: f64,
    pub heading_source: HeadingSource,
    /// Negative for a tailwind.
    pub headwind_kt: f64,
    /// From either side.
    pub crosswind_kt: f64,
}

impl RunwayData {
    /// Read and parse the JSON file at the given path.
    pub fn load_from_disk(path: &Path) -> Result<Self> {
        if !path.exists() {
            bail!("Runway data file \"{}\" not found", path.display());
        }
        let text = fs::read_to_string(path)?;
        Ok(serde_json::from_str(&text)?)
    }
}

impl Runway {
    /// Open, and not a helipad or water runway.
    pub fn is_usable(&self) -> bool {
        !self.closed && self.kind == RunwayKind::Land
    }

    /// The ends' idents, like "08/26".
    pub fn name(&self) -> String {
        self.ends.iter().map(|end| end.ident.as_str()).join("/")
    }
}

impl AirportRunways {
    /// An estimate of the runway in use from the wind alone. It is never an
    /// ATC assignment: a controller, the ATIS, noise rules, traffic or
    /// closures can all decide otherwise.
    ///
    /// Only open land runways count; with none, there is no estimate. A calm
    /// or variable wind gives the longest runway as a whole (ties: the wider,
    /// then the name in ascending order). A wind of [`CALM_MAX_KT`] or less
    /// keeps that runway and takes its end with the most headwind. A stronger
    /// wind takes the end with the most headwind of any runway (headwinds
    /// within 0.05 kt tie: the longer runway, then the end's ident in
    /// ascending order); ends without a heading are skipped, and with no
    /// heading at all there is no estimate.
    ///
    /// The end is named only when it is favored: its headwind is above zero
    /// and at least 0.05 kt more than every other end of its runway has.
    /// Otherwise, as with a wind straight across the runway, or a light wind
    /// on a runway without headings, the whole runway is given.
    pub fn runway_in_use(&self, wind: Wind) -> Option<RunwayInUse> {
        let (direction_true, speed_kt) = match wind {
            Wind::Calm => return Some(whole(self.longest()?, wind, ChoiceReason::Calm)),
            Wind::Variable { .. } => {
                return Some(whole(self.longest()?, wind, ChoiceReason::Variable));
            }
            Wind::From {
                direction_true,
                speed_kt,
            } => (f64::from(direction_true), f64::from(speed_kt)),
        };
        let longest = self.longest()?;
        let light = speed_kt <= f64::from(CALM_MAX_KT);
        // a light wind keeps the longest runway; a stronger one may take any
        let runways: Vec<&Runway> = if light {
            vec![longest]
        } else {
            self.usable().collect()
        };

        let ends: Vec<(&Runway, &RunwayEnd, EndWind)> = runways
            .into_iter()
            .flat_map(|runway| runway.ends.iter().map(move |end| (runway, end)))
            .filter_map(|(runway, end)| {
                let heading_true = end.heading_true?;
                let angle = (direction_true - heading_true).to_radians();
                let wind = EndWind {
                    heading_true,
                    heading_source: end.heading_source?,
                    headwind_kt: speed_kt * angle.cos(),
                    crosswind_kt: (speed_kt * angle.sin()).abs(),
                };
                Some((runway, end, wind))
            })
            .collect();
        let Some(most) = ends
            .iter()
            .map(|(_, _, wind)| wind.headwind_kt)
            .max_by(f64::total_cmp)
        else {
            // no heading to tell the ends apart
            return light.then(|| whole(longest, wind, ChoiceReason::Light));
        };
        let (runway, end, end_wind) = ends
            .iter()
            .filter(|(_, _, wind)| most - wind.headwind_kt < HEADWIND_TIE_KT)
            .min_by(|(a_runway, a_end, _), (b_runway, b_end, _)| {
                b_runway
                    .length_ft
                    .cmp(&a_runway.length_ft)
                    .then_with(|| a_end.ident.cmp(&b_end.ident))
            })
            .copied()?;
        let favored = end_wind.headwind_kt > 0.0
            && ends
                .iter()
                .filter(|(other_runway, other, _)| {
                    std::ptr::eq(*other_runway, runway) && !std::ptr::eq(*other, end)
                })
                .all(|(_, _, other)| end_wind.headwind_kt - other.headwind_kt >= HEADWIND_TIE_KT);
        Some(match (favored, light) {
            (true, light) => RunwayInUse {
                runway: end.ident.clone(),
                reason: if light {
                    ChoiceReason::Light
                } else {
                    ChoiceReason::Headwind
                },
                wind,
                end: Some(end_wind),
            },
            (false, true) => whole(runway, wind, ChoiceReason::Light),
            (false, false) => whole(runway, wind, ChoiceReason::Crosswind),
        })
    }

    /// [`Self::runway_in_use`] from the METAR's wind; `None` without one.
    pub fn runway_in_use_from_metar(&self, wind: Option<(u16, u8, u8)>) -> Option<RunwayInUse> {
        self.runway_in_use(Wind::from_metar(wind)?)
    }

    fn usable(&self) -> impl Iterator<Item = &Runway> {
        self.runways.iter().filter(|runway| runway.is_usable())
    }

    /// The longest usable runway.
    fn longest(&self) -> Option<&Runway> {
        self.usable().min_by(|a, b| {
            b.length_ft
                .cmp(&a.length_ft)
                .then_with(|| b.width_ft.cmp(&a.width_ft))
                .then_with(|| a.name().cmp(&b.name()))
        })
    }
}

/// A whole runway, like "08/26", when the wind favors none of its ends.
fn whole(runway: &Runway, wind: Wind, reason: ChoiceReason) -> RunwayInUse {
    RunwayInUse {
        runway: runway.name(),
        reason,
        wind,
        end: None,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AirportRunways, ChoiceReason, HeadingSource, Runway, RunwayData, RunwayEnd, RunwayKind,
        Wind,
    };
    use crate::{aviation::parse_metar, config::ConfigAirports};
    use std::{collections::BTreeSet, path::Path};

    fn end(ident: &str, heading: f64) -> RunwayEnd {
        RunwayEnd {
            ident: ident.to_string(),
            heading_true: Some(heading),
            heading_source: Some(HeadingSource::File),
        }
    }

    /// An open, 75 ft wide asphalt runway like "08/26" with these true headings.
    fn runway(name: &str, headings: (f64, f64), length_ft: u32) -> Runway {
        let (a, b) = name.split_once('/').unwrap();
        Runway {
            ends: vec![end(a, headings.0), end(b, headings.1)],
            length_ft: Some(length_ft),
            width_ft: Some(75),
            surface: "ASP".to_string(),
            closed: false,
            kind: RunwayKind::Land,
        }
    }

    fn airport(runways: Vec<Runway>) -> AirportRunways {
        AirportRunways {
            ident: "KTST".to_string(),
            runways,
        }
    }

    fn from(direction_true: u16, speed_kt: u8) -> Wind {
        Wind::From {
            direction_true,
            speed_kt,
        }
    }

    /// The chosen runway's name, or "-" for none.
    fn chosen(airport: &AirportRunways, wind: Wind) -> String {
        airport
            .runway_in_use(wind)
            .map_or_else(|| "-".to_string(), |choice| choice.runway)
    }

    fn metar_wind(wind_group: &str) -> Option<(u16, u8, u8)> {
        parse_metar(&format!("KTST 111853Z {wind_group} 10SM CLR 24/07 A3034"))
            .unwrap()
            .wind
    }

    /// 08/26 and 17/35, the second one longer.
    fn crossing() -> AirportRunways {
        airport(vec![
            runway("08/26", (83.0, 263.0), 5_000),
            runway("17/35", (173.0, 353.0), 8_000),
        ])
    }

    #[test]
    fn wind_from_metar() {
        assert_eq!(Wind::from_metar(None), None);
        assert_eq!(Wind::from_metar(metar_wind("/////KT")), None);
        assert_eq!(Wind::from_metar(metar_wind("00000KT")), Some(Wind::Calm));
        assert_eq!(
            Wind::from_metar(metar_wind("VRB05KT")),
            Some(Wind::Variable { speed_kt: 5 })
        );
        assert_eq!(
            Wind::from_metar(metar_wind("36012G20KT")),
            Some(from(360, 12))
        );
        assert_eq!(Wind::from_metar(Some((270, 0, 0))), Some(Wind::Calm));
    }

    #[test]
    fn headwind_picks_each_end_of_crossing_runways() {
        let airport = crossing();
        assert_eq!(chosen(&airport, from(80, 15)), "08");
        assert_eq!(chosen(&airport, from(260, 15)), "26");
        assert_eq!(chosen(&airport, from(170, 15)), "17");
        assert_eq!(chosen(&airport, from(350, 15)), "35");
        // a north wind is 360: 35 at 353 has more headwind than 08 at 83
        assert_eq!(chosen(&airport, from(360, 15)), "35");
    }

    #[test]
    fn headwind_choice_carries_its_components() {
        let choice = crossing().runway_in_use(from(80, 15)).unwrap();
        assert_eq!(choice.reason, ChoiceReason::Headwind);
        assert_eq!(choice.wind, from(80, 15));
        let end = choice.end.unwrap();
        assert_eq!(end.heading_true, 83.0);
        assert_eq!(end.heading_source, HeadingSource::File);
        // 3 degrees off the nose
        assert!((end.headwind_kt - 14.979).abs() < 0.001, "{end:?}");
        assert!((end.crosswind_kt - 0.785).abs() < 0.001, "{end:?}");
    }

    #[test]
    fn nearly_perpendicular_wind_picks_the_end_with_the_small_headwind() {
        let airport = airport(vec![runway("09/27", (90.0, 270.0), 5_000)]);
        let choice = airport.runway_in_use(from(10, 10)).unwrap();
        assert_eq!(choice.runway, "09");
        let end = choice.end.unwrap();
        assert!((end.headwind_kt - 1.736).abs() < 0.001, "{end:?}");
        assert!((end.crosswind_kt - 9.848).abs() < 0.001, "{end:?}");
        assert_eq!(chosen(&airport, from(170, 10)), "09");
        assert_eq!(chosen(&airport, from(190, 10)), "27");
    }

    #[test]
    fn perpendicular_wind_ties_break_on_length_then_ident() {
        // both ends of one runway: no headwind either way, so no end is
        // favored and the runway is given as a whole
        let one = airport(vec![runway("09/27", (90.0, 270.0), 5_000)]);
        assert_eq!(chosen(&one, from(360, 10)), "09/27");
        assert_eq!(chosen(&one, from(180, 10)), "09/27");
        let across = one.runway_in_use(from(360, 10)).unwrap();
        assert_eq!(across.reason, ChoiceReason::Crosswind);
        assert_eq!(across.end, None);
        // 45 degrees between 09 and 18: the longer runway
        let two = airport(vec![
            runway("09/27", (90.0, 270.0), 5_000),
            runway("18/36", (180.0, 360.0), 6_000),
        ]);
        assert_eq!(chosen(&two, from(135, 10)), "18");
        // same length: the lower ident
        let same = airport(vec![
            runway("18/36", (180.0, 360.0), 5_000),
            runway("09/27", (90.0, 270.0), 5_000),
        ]);
        assert_eq!(chosen(&same, from(135, 10)), "09");
        // headwinds within 0.05 kt tie too
        let close = airport(vec![
            runway("09/27", (90.0, 270.0), 5_000),
            runway("10/28", (90.1, 270.1), 6_000),
        ]);
        assert_eq!(chosen(&close, from(90, 10)), "10");
    }

    #[test]
    fn calm_wind_picks_the_longest_runway_and_a_light_one_its_end_into_the_wind() {
        let airport = crossing();
        let calm = airport
            .runway_in_use_from_metar(metar_wind("00000KT"))
            .unwrap();
        assert_eq!(calm.runway, "17/35");
        assert_eq!(calm.reason, ChoiceReason::Calm);
        assert_eq!(calm.wind, Wind::Calm);
        assert_eq!(calm.end, None);
        // a light wind keeps the longest runway, not 08 with more headwind
        let light = airport
            .runway_in_use_from_metar(metar_wind("08003KT"))
            .unwrap();
        assert_eq!(light.runway, "35");
        assert_eq!(light.reason, ChoiceReason::Light);
        assert_eq!(light.wind, from(80, 3));
        let end = light.end.unwrap();
        assert_eq!(end.heading_true, 353.0);
        assert!((end.headwind_kt - 0.157).abs() < 0.001, "{end:?}");
        // 4 kt may pick an end of any runway
        assert_eq!(chosen(&airport, from(80, 4)), "08");
    }

    #[test]
    fn light_wind_names_the_end_into_the_wind() {
        // Durango's 03/21 (true headings 037 and 217)
        let durango = airport(vec![runway("03/21", (37.0, 217.0), 9_201)]);
        let choice = durango.runway_in_use(from(80, 3)).unwrap();
        assert_eq!(choice.runway, "03");
        assert_eq!(choice.reason, ChoiceReason::Light);
        let end = choice.end.unwrap();
        assert!((end.headwind_kt - 2.194).abs() < 0.001, "{end:?}");
        assert!((end.crosswind_kt - 2.046).abs() < 0.001, "{end:?}");
        assert_eq!(chosen(&durango, from(260, 3)), "21");
        assert_eq!(chosen(&durango, from(80, 1)), "03");
        // the pair when no end is favored: calm, variable, or straight across
        assert_eq!(chosen(&durango, Wind::Calm), "03/21");
        assert_eq!(chosen(&durango, Wind::Variable { speed_kt: 3 }), "03/21");
        assert_eq!(chosen(&durango, from(127, 3)), "03/21");
        assert_eq!(chosen(&durango, from(307, 3)), "03/21");
        assert_eq!(chosen(&durango, from(127, 10)), "03/21");
        let across = durango.runway_in_use(from(127, 3)).unwrap();
        assert_eq!((across.reason, across.end), (ChoiceReason::Light, None));
        // a different pair, both ways, light and stronger
        let other = airport(vec![runway("16/34", (163.0, 343.0), 6_000)]);
        assert_eq!(chosen(&other, from(160, 3)), "16");
        assert_eq!(chosen(&other, from(340, 3)), "34");
        assert_eq!(chosen(&other, from(160, 15)), "16");
        assert_eq!(chosen(&other, from(340, 15)), "34");
        assert_eq!(chosen(&other, Wind::Calm), "16/34");
    }

    #[test]
    fn longest_runway_ties_break_on_width_then_name() {
        let mut wide = runway("08/26", (83.0, 263.0), 8_000);
        wide.width_ft = Some(150);
        let airport = airport(vec![runway("17/35", (173.0, 353.0), 8_000), wide]);
        assert_eq!(chosen(&airport, Wind::Calm), "08/26");
        let same = self::airport(vec![
            runway("17/35", (173.0, 353.0), 8_000),
            runway("08/26", (83.0, 263.0), 8_000),
        ]);
        assert_eq!(chosen(&same, Wind::Calm), "08/26");
    }

    #[test]
    fn variable_wind_picks_the_longest_runway() {
        let airport = crossing();
        for group in ["VRB02KT", "VRB05KT", "VRB15G25KT"] {
            let choice = airport.runway_in_use_from_metar(metar_wind(group)).unwrap();
            assert_eq!(choice.runway, "17/35", "{group}");
            assert_eq!(choice.reason, ChoiceReason::Variable, "{group}");
            assert_eq!(choice.end, None, "{group}");
        }
    }

    #[test]
    fn gust_is_ignored() {
        let airport = crossing();
        let gusty_light = airport.runway_in_use_from_metar(Some((80, 3, 25))).unwrap();
        assert_eq!(gusty_light.runway, "35");
        assert_eq!(gusty_light.reason, ChoiceReason::Light);
        let gusty = airport
            .runway_in_use_from_metar(Some((80, 10, 30)))
            .unwrap();
        assert_eq!(gusty.runway, "08");
        assert!((gusty.end.unwrap().headwind_kt - 9.986).abs() < 0.001);
    }

    #[test]
    fn closed_helipad_and_water_runways_are_never_chosen() {
        let mut closed = runway("27/09", (270.0, 90.0), 10_000);
        closed.closed = true;
        let mut water = runway("27W/09W", (270.0, 90.0), 12_000);
        water.kind = RunwayKind::Water;
        let helipad = Runway {
            ends: vec![end("H1", 270.0)],
            length_ft: Some(60),
            width_ft: Some(60),
            surface: "CON".to_string(),
            closed: false,
            kind: RunwayKind::Helipad,
        };
        let airport = airport(vec![
            closed,
            water,
            helipad,
            runway("03/21", (30.0, 210.0), 3_000),
        ]);
        assert_eq!(chosen(&airport, from(270, 20)), "21");
        assert_eq!(chosen(&airport, from(90, 20)), "03");
        assert_eq!(chosen(&airport, Wind::Calm), "03/21");
        assert_eq!(chosen(&airport, Wind::Variable { speed_kt: 8 }), "03/21");
    }

    #[test]
    fn airport_with_only_unusable_runways_has_no_choice() {
        let mut closed = runway("27/09", (270.0, 90.0), 10_000);
        closed.closed = true;
        let mut water = runway("27W/09W", (270.0, 90.0), 12_000);
        water.kind = RunwayKind::Water;
        let mut helipad = runway("H1/H2", (270.0, 90.0), 100);
        helipad.kind = RunwayKind::Helipad;
        let airport = airport(vec![closed, water, helipad]);
        assert_eq!(chosen(&airport, from(270, 20)), "-");
        assert_eq!(chosen(&airport, Wind::Calm), "-");
        assert_eq!(chosen(&airport, Wind::Variable { speed_kt: 8 }), "-");
        assert_eq!(chosen(&self::airport(Vec::new()), Wind::Calm), "-");
    }

    #[test]
    fn no_wind_gives_no_choice() {
        let airport = crossing();
        assert_eq!(airport.runway_in_use_from_metar(None), None);
        assert_eq!(
            airport.runway_in_use_from_metar(metar_wind("/////KT")),
            None
        );
    }

    #[test]
    fn ends_without_a_heading_are_skipped() {
        let mut unknown = runway("E/W", (90.0, 270.0), 9_000);
        for end in &mut unknown.ends {
            end.heading_true = None;
            end.heading_source = None;
        }
        let both = airport(vec![
            unknown.clone(),
            runway("17/35", (173.0, 353.0), 2_000),
        ]);
        assert_eq!(chosen(&both, from(90, 15)), "17");
        assert_eq!(chosen(&both, Wind::Calm), "E/W");
        // a light wind keeps the longest runway, whose ends can't be told apart
        assert_eq!(chosen(&both, from(90, 3)), "E/W");
        let only = airport(vec![unknown]);
        assert_eq!(chosen(&only, from(90, 15)), "-");
        assert_eq!(chosen(&only, Wind::Calm), "E/W");
        assert_eq!(chosen(&only, from(90, 3)), "E/W");
    }

    fn committed() -> RunwayData {
        RunwayData::load_from_disk(Path::new("../runways.json")).unwrap()
    }

    #[test]
    fn committed_runway_data_loads() {
        let data = committed();
        assert!(!data.airports.is_empty());
        for (code, airport) in &data.airports {
            assert!(!airport.runways.is_empty(), "{code}");
            for runway in &airport.runways {
                assert!(!runway.ends.is_empty(), "{code}");
                for end in &runway.ends {
                    assert_eq!(
                        end.heading_true.is_some(),
                        end.heading_source.is_some(),
                        "{code} {}",
                        end.ident
                    );
                    if let Some(heading) = end.heading_true {
                        assert!(heading > 0.0 && heading <= 360.0, "{code} {}", end.ident);
                    }
                }
            }
            let usable = airport.runways.iter().any(Runway::is_usable);
            assert_eq!(
                airport.runway_in_use(Wind::Calm).is_some(),
                usable,
                "{code}"
            );
        }
        assert_eq!(data.source.url, "https://ourairports.com/data/");
    }

    #[test]
    fn committed_runway_data_covers_the_example_config_airports() {
        let text = std::fs::read_to_string("../vzdv.example.toml").unwrap();
        let table: toml::Table = toml::from_str(&text).unwrap();
        let airports: ConfigAirports = table["airports"].clone().try_into().unwrap();
        let codes: BTreeSet<&str> = airports.all.iter().map(|a| a.code.as_str()).collect();
        assert_eq!(codes.len(), airports.all.len(), "duplicate config codes");

        let data = committed();
        let missing: BTreeSet<&str> = data.missing.iter().map(String::as_str).collect();
        assert_eq!(missing.len(), data.missing.len(), "duplicate missing codes");
        assert!(data.missing.is_sorted(), "missing isn't sorted");
        let listed: BTreeSet<&str> = data.airports.keys().map(String::as_str).collect();
        assert!(listed.is_disjoint(&missing), "listed and missing");
        let covered: BTreeSet<&str> = listed.union(&missing).copied().collect();
        assert_eq!(covered, codes);
    }
}
