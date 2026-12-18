//! Data about KDEN.

use crate::{
    GENERAL_HTTP_CLIENT,
    aviation::{WeatherConditions, wind_between},
};
use anyhow::{Result, bail};
use scraper::{Html, Selector};
use serde::Serialize;

/// KDEN runway configurations, named and chosen from the wind as in the IDS
/// (`ids.json`).
#[derive(Debug, PartialEq)]
pub enum DenverConfig {
    NorthCalm,
    SouthCalm,
    NorthEast,
    NorthWest,
    SouthEast,
    SouthWest,
    NorthAll,
    SouthAll,
    EastAll,
    WestAll,
}

impl DenverConfig {
    pub fn name(&self) -> &'static str {
        match self {
            DenverConfig::NorthCalm => "North Calm",
            DenverConfig::SouthCalm => "South Calm",
            DenverConfig::NorthEast => "North East",
            DenverConfig::NorthWest => "North West",
            DenverConfig::SouthEast => "South East",
            DenverConfig::SouthWest => "South West",
            DenverConfig::NorthAll => "North All",
            DenverConfig::SouthAll => "South All",
            DenverConfig::EastAll => "East All",
            DenverConfig::WestAll => "West All",
        }
    }

    /// Departing runways in visual conditions, as the IDS (`ids.json`) has them.
    pub fn departing(&self) -> &'static str {
        match self {
            DenverConfig::NorthCalm => "8, 25, 34L",
            DenverConfig::SouthCalm => "8, 17L, 25",
            DenverConfig::NorthEast => "8, 34L",
            DenverConfig::NorthWest => "25, 34L",
            DenverConfig::SouthEast => "8, 17L",
            DenverConfig::SouthWest => "17L, 17R, 25",
            DenverConfig::NorthAll => "34L, 34R",
            DenverConfig::SouthAll => "16L, 17L",
            DenverConfig::EastAll => "8",
            DenverConfig::WestAll => "25",
        }
    }

    /// Landing runways in visual conditions, as the IDS (`ids.json`) has them.
    /// The converging configs land on some of these, by the wind's direction:
    /// see [`Self::runways`].
    pub fn landing(&self) -> &'static str {
        match self {
            DenverConfig::NorthCalm => "34R, 35L, 35R",
            DenverConfig::SouthCalm => "16L, 16R, 17R",
            DenverConfig::NorthEast => "7, 34R, 35L, 35R",
            DenverConfig::NorthWest => "26, 34R, 35L, 35R",
            DenverConfig::SouthEast => "7, 16L, 16R, 17R",
            DenverConfig::SouthWest => "16L, 16R, 26",
            DenverConfig::NorthAll => "34R, 35L, 35R",
            DenverConfig::SouthAll => "16L, 16R, 17R",
            DenverConfig::EastAll => "7, 8",
            DenverConfig::WestAll => "25, 26",
        }
    }

    /// Departing and landing runways in these flight rules, with the wind from
    /// `dir` degrees, as the IDS (`ids.json`) has them. Some change in instrument
    /// conditions. The converging configs land on other runways in each half of
    /// their wind band, the halves split at the diagonal between the two directions
    /// they are named after (the variants of their arrival flows). South East lands
    /// on visual approaches in VFR and on instrument approaches in MVFR.
    pub fn runways(&self, conditions: WeatherConditions, dir: u16) -> (&'static str, &'static str) {
        use WeatherConditions::{IFR, LIFR, MVFR, VFR};
        let departing = match (self, conditions) {
            (DenverConfig::SouthWest, IFR | LIFR) => "16L, 25",
            _ => self.departing(),
        };
        let landing = match (self, conditions) {
            (DenverConfig::NorthEast, VFR | MVFR) if wind_between(dir, 45, 79) => "7, 35L, 35R",
            (DenverConfig::NorthEast, VFR | MVFR) => "34R, 35L, 35R",
            (DenverConfig::NorthWest, VFR | MVFR) if wind_between(dir, 260, 314) => {
                "26, 34R, 35L, 35R"
            }
            (DenverConfig::NorthWest, VFR | MVFR) => "34R, 35L, 35R",
            (DenverConfig::SouthEast, VFR) if wind_between(dir, 80, 134) => "7, 16L, 16R, 17R",
            (DenverConfig::SouthEast, VFR) => "16L, 16R, 17R",
            (DenverConfig::SouthEast, MVFR) if wind_between(dir, 80, 134) => "7, 16R, 17R",
            (DenverConfig::SouthEast, MVFR) => "16R, 17R",
            (DenverConfig::SouthWest, VFR | MVFR) if wind_between(dir, 225, 259) => "16L, 16R, 26",
            (DenverConfig::SouthWest, VFR | MVFR) => "16L, 16R",
            (_, VFR | MVFR) => self.landing(),
            (
                DenverConfig::SouthCalm
                | DenverConfig::SouthEast
                | DenverConfig::SouthWest
                | DenverConfig::SouthAll,
                IFR | LIFR,
            ) => "16R, 17L, 17R",
            (
                DenverConfig::NorthCalm
                | DenverConfig::NorthEast
                | DenverConfig::NorthWest
                | DenverConfig::NorthAll,
                IFR | LIFR,
            ) => "34R, 35L, 35R",
            (DenverConfig::EastAll | DenverConfig::WestAll, IFR | LIFR) => self.landing(),
        };
        (departing, landing)
    }
}

/// Determine the likiest KDEN runway configuration from the METAR's wind
/// (direction, speed, gust).
pub fn determine_runway_config(wind: (u16, u8, u8)) -> DenverConfig {
    let dir = wind.0;
    let mag = std::cmp::max(wind.1, wind.2); // use gust if present

    if wind_between(dir, 260, 79) && mag <= 10 {
        DenverConfig::NorthCalm
    } else if wind_between(dir, 80, 295) && mag <= 10 {
        DenverConfig::SouthCalm
    } else if wind_between(dir, 350, 79) && (11..=25).contains(&mag) {
        DenverConfig::NorthEast
    } else if wind_between(dir, 260, 349) && (11..=25).contains(&mag) {
        DenverConfig::NorthWest
    } else if wind_between(dir, 80, 169) && (11..=25).contains(&mag) {
        DenverConfig::SouthEast
    } else if wind_between(dir, 170, 259) && (11..=25).contains(&mag) {
        DenverConfig::SouthWest
    } else if wind_between(dir, 300, 39) && mag > 25 {
        DenverConfig::NorthAll
    } else if wind_between(dir, 120, 219) && mag > 25 {
        DenverConfig::SouthAll
    } else if wind_between(dir, 40, 119) && mag > 25 {
        DenverConfig::EastAll
    } else if wind_between(dir, 220, 299) && mag > 25 {
        DenverConfig::WestAll
    } else {
        DenverConfig::NorthCalm // fallback
    }
}

#[derive(Debug, Serialize)]
pub struct WindComponent {
    pub runway: String,
    pub head: u8,
    pub tail: u8,
    pub cross: u8,
}

impl From<(&'static str, f32, f32, f32)> for WindComponent {
    fn from(value: (&'static str, f32, f32, f32)) -> Self {
        WindComponent {
            runway: value.0.to_owned(),
            head: value.1 as u8,
            tail: value.2 as u8,
            cross: value.3 as u8,
        }
    }
}

static RUNWAYS: [(&str, f32); 12] = [
    ("07", 83.0),
    ("25", 263.0),
    ("34L", 353.0),
    ("34R", 353.0),
    ("16R", 173.0),
    ("16L", 173.0),
    ("08", 83.0),
    ("26", 263.1),
    ("35L", 353.0),
    ("35R", 353.0),
    ("17R", 173.0),
    ("17L", 173.0),
];

/// Determine the wind components for all the runways from the METAR's wind
/// (direction, speed, gust).
pub fn wind_components(wind: (u16, u8, u8)) -> Vec<WindComponent> {
    let dir = wind.0 as f32;
    let mag = std::cmp::max(wind.1, wind.2) as f32; // use gust if present

    RUNWAYS
        .iter()
        .map(|(name, heading)| {
            let angle = (dir - heading).to_radians();
            let cross = mag * angle.sin();
            let head = mag * angle.cos();
            let tail = if head < 0.0 { -head } else { 0.0 };
            let head = if head > 0.0 { head } else { 0.0 };
            (*name, head, tail, cross).into()
        })
        .collect()
}

/// Using a third-party site, fetch and parse the runway assignments
/// by SID.
pub async fn fetch_runway_assignments() -> Result<Vec<Vec<String>>> {
    let resp = GENERAL_HTTP_CLIENT
        .get("https://den.aerobahn.com/ids4.html")
        .send()
        .await?;
    if !resp.status().is_success() {
        bail!(
            "HTTP {} from runway assignment page",
            resp.status().as_u16()
        );
    }
    let document = Html::parse_document(&resp.text().await?);
    let rows: Vec<_> = document
        .select(&Selector::parse("tr").unwrap())
        .skip(1)
        .map(|row| {
            let cells: Vec<_> = row
                .select(&Selector::parse("td").unwrap())
                .take(3)
                .map(|cell| cell.inner_html())
                .collect();
            cells
        })
        .collect();
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::{DenverConfig, determine_runway_config};
    use crate::{
        aviation::{AirportWeather, NO_CEILING, WeatherConditions, is_variable_wind, parse_metar},
        config::ConfigIDS,
        ids::sorted_rwy_names,
    };
    use std::collections::{BTreeSet, HashMap};

    #[test]
    fn test_determine_runway_config() {
        let weather = parse_metar("KDEN 030253Z 00000KT 10SM SCT100 BKN160 13/M12 A2943 RMK AO2 PK WND 21036/0211 SLP924 T01331117 58005").unwrap();
        assert_eq!(
            determine_runway_config(weather.wind.unwrap()),
            DenverConfig::NorthCalm
        );
        assert_eq!(
            determine_runway_config((250, 10, 0)),
            DenverConfig::SouthCalm
        );
        assert_eq!(
            determine_runway_config((189, 11, 22)),
            DenverConfig::SouthWest
        );
        assert_eq!(
            determine_runway_config((210, 20, 35)),
            DenverConfig::SouthAll
        );
    }

    /// `/airspace/KDEN` shows the same runways as the IDS for the same weather.
    #[test]
    fn kden_page_and_ids_show_same_runways() {
        let ids: ConfigIDS =
            serde_json::from_str(&std::fs::read_to_string("../ids.json").unwrap()).unwrap();
        let kden = &ids.0["KDEN"];
        let sorted = |rwys: &str| {
            let mut rwys: Vec<String> = rwys.split(", ").map(String::from).collect();
            rwys.sort();
            rwys
        };
        let mut disagreements = BTreeSet::new();
        for conditions in [WeatherConditions::VFR, WeatherConditions::MVFR] {
            for kts in 0..=40 {
                for gust in [0, kts + 10] {
                    for dir in 0..=360 {
                        let wind = (dir, kts, gust);
                        // 0° with any speed is a variable (VRB) wind, which has no
                        // direction to compare; north is 360°
                        if is_variable_wind(wind) {
                            continue;
                        }
                        let weather = AirportWeather {
                            name: "DEN".into(),
                            conditions: Some(conditions),
                            visibility: Some(10),
                            ceiling: Some(NO_CEILING),
                            wind: Some(wind),
                            altimeter: None,
                            raw: String::new(),
                        };
                        let flow = kden.resolve("KDEN", Some(&weather), &[], &HashMap::new());
                        let (Some(dep), Some(arr)) = (flow.dep, flow.arr) else {
                            panic!(
                                "the IDS has no KDEN flow for {weather:?}: {:?}",
                                flow.issues
                            );
                        };
                        let page = determine_runway_config(wind);
                        let (departing, landing) = page.runways(conditions, dir);
                        let page_rwys = (sorted(departing), sorted(landing));
                        let ids_rwys = (sorted_rwy_names(&dep.rwys), sorted_rwy_names(&arr.rwys));
                        if page_rwys != ids_rwys {
                            disagreements.insert(format!(
                                "{} / IDS {} + {} ({conditions:?}): page departs {:?} lands {:?}, IDS departs {:?} lands {:?}",
                                page.name(),
                                dep.name,
                                arr.shown_flow(),
                                page_rwys.0,
                                page_rwys.1,
                                ids_rwys.0,
                                ids_rwys.1
                            ));
                        }
                    }
                }
            }
        }
        assert!(
            disagreements.is_empty(),
            "/airspace/KDEN and the IDS show different runways:\n{}",
            disagreements.into_iter().collect::<Vec<_>>().join("\n")
        );
    }

    /// The runways `/airspace/KDEN` shows in each flight category, including
    /// instrument conditions, are the IDS's.
    #[test]
    fn kden_page_runways_follow_flight_rules() {
        let ids: ConfigIDS =
            serde_json::from_str(&std::fs::read_to_string("../ids.json").unwrap()).unwrap();
        let sorted = |rwys: &str| {
            let mut rwys: Vec<String> = rwys.split(", ").map(String::from).collect();
            rwys.sort();
            rwys
        };
        for conditions in [
            WeatherConditions::VFR,
            WeatherConditions::MVFR,
            WeatherConditions::IFR,
            WeatherConditions::LIFR,
        ] {
            for kts in 0..=40 {
                for dir in 0..=360 {
                    // 0° with any speed is a variable (VRB) wind, which has no
                    // direction to compare; north is 360°
                    if is_variable_wind((dir, kts, 0)) {
                        continue;
                    }
                    let weather = AirportWeather {
                        name: "DEN".into(),
                        conditions: Some(conditions),
                        visibility: Some(10),
                        ceiling: Some(NO_CEILING),
                        wind: Some((dir, kts, 0)),
                        altimeter: None,
                        raw: String::new(),
                    };
                    let flow = ids.0["KDEN"].resolve("KDEN", Some(&weather), &[], &HashMap::new());
                    let (dep, arr) = (flow.dep.unwrap(), flow.arr.unwrap());
                    let config = determine_runway_config((dir, kts, 0));
                    let (departing, landing) = config.runways(conditions, dir);
                    assert_eq!(
                        (sorted(departing), sorted(landing)),
                        (sorted_rwy_names(&dep.rwys), sorted_rwy_names(&arr.rwys)),
                        "{} in {conditions:?} with wind {dir:03}{kts:02}KT, IDS {} + {}",
                        config.name(),
                        dep.name,
                        arr.shown_flow()
                    );
                }
            }
        }
    }
}
