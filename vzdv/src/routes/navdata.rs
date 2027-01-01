//! Where the points of a route are: fixes, navaids and airports in and around ZDV,
//! and the points that airways, SIDs and STARs pass.
//!
//! `navdata.json` at the repository root is made by
//! `scripts/navdata/make_navdata.py`, whose docstring says what is in it and where
//! it comes from. It is for drawing a route, and for [`super::suggest`] to choose
//! between the ways one can go. No level of a verdict depends on it.

use super::procedures::Cycle;
use anyhow::Result;
use chrono::NaiveDate;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::ErrorKind,
    path::Path,
};
use vatsim_utils::distance::haversine;

/// Default place to look for the file, beside `ids.json`.
pub const DEFAULT_NAVDATA_FILE_NAME: &str = "navdata.json";

/// The contents of `navdata.json`. Names are as in a flight plan, in capitals.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NavData {
    pub source: NavDataSource,
    pub cycle: Cycle,
    pub area: Area,
    fixes: HashMap<String, Position>,
    navaids: HashMap<String, Vec<Navaid>>,
    /// Points of a procedure outside the area, and unpublished points.
    other_points: HashMap<String, Vec<Position>>,
    airports: HashMap<String, Position>,
    /// The points in the area; several lists where the airway isn't continuous.
    airways: HashMap<String, Vec<Vec<String>>>,
    /// By name without the revision, like the arrivals.
    departures: HashMap<String, ChartedProcedure>,
    arrivals: HashMap<String, ChartedProcedure>,
}

/// Where the file comes from.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NavDataSource {
    pub name: String,
    pub url: String,
    /// By the name of the FAA's data group, like `FIX`.
    pub archives_sha256: BTreeMap<String, String>,
    pub airports_url: String,
    pub airports_csv_sha256: String,
}

/// The part of the country the file has.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Area {
    /// South, north, west and east, the margin included.
    #[serde(rename = "box")]
    pub sides: [f64; 4],
    /// Around ZDV's sectors.
    pub margin_nm: f64,
}

/// Degrees, north and east positive. `[39.5533,-105.6183]` in the file.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Position {
    pub lat: f64,
    pub lon: f64,
}

/// `[41.211,-104.7729,"VORTAC"]` in the file.
#[derive(Debug, Clone, PartialEq, Deserialize)]
struct Navaid(f64, f64, String);

/// A SID or STAR.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChartedProcedure {
    pub revision: u8,
    /// The config's airports it serves, by config code.
    pub airports: Vec<String>,
    /// Its ways from or to the runways, each in the order it is flown.
    pub bodies: Vec<Vec<String>>,
    /// By the fix a SID's ends at or a STAR's starts at, in the order flown, with
    /// the point it shares with the bodies.
    pub transitions: BTreeMap<String, Vec<String>>,
}

impl Position {
    pub(super) fn distance(self, to: Self) -> f64 {
        haversine(self.lat, self.lon, to.lat, to.lon)
    }

    /// The true course of the great circle to another place, where it starts.
    pub(super) fn course_to(self, to: Self) -> f64 {
        let (lat, to_lat) = (self.lat.to_radians(), to.lat.to_radians());
        let east = (to.lon - self.lon).to_radians();
        let y = east.sin() * to_lat.cos();
        let x = lat.cos() * to_lat.sin() - lat.sin() * to_lat.cos() * east.cos();
        y.atan2(x).to_degrees()
    }
}

impl NavData {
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

    /// Where a fix or navaid is. Of two with the same name, the one nearest to the
    /// route's previous point (the departure airport before the first).
    pub fn position(&self, name: &str, previous: Option<Position>) -> Option<Position> {
        let navaids = self.navaids.get(name).into_iter().flatten();
        let navaids = navaids.map(|&Navaid(lat, lon, _)| Position { lat, lon });
        let others = self.other_points.get(name).into_iter().flatten().copied();
        let fix = self.fixes.get(name).copied().into_iter();
        let mut places = fix.chain(navaids).chain(others);
        match previous {
            Some(previous) => {
                places.min_by(|a, b| previous.distance(*a).total_cmp(&previous.distance(*b)))
            }
            None => places.next(),
        }
    }

    /// Where an airport is, by its ICAO or FAA code as filed: `KDEN`, `DEN`, `1V6`.
    pub fn airport(&self, code: &str) -> Option<Position> {
        let faa = code.strip_prefix('K').filter(|_| code.len() == 4);
        let position = self.airports.get(code);
        position.or_else(|| self.airports.get(faa?)).copied()
    }

    /// The points of an airway between two of its points, in that direction and
    /// without the two. What it passes outside the area is not among them.
    pub fn airway(&self, name: &str, from: &str, to: &str) -> Option<Vec<&str>> {
        let points = self.airways.get(name)?.iter().flatten();
        let points: Vec<&str> = points.map(String::as_str).collect();
        let place = |point| points.iter().position(|own| *own == point);
        let (from, to) = (place(from)?, place(to)?);
        let mut between = points
            .get(from.min(to) + 1..from.max(to))
            .unwrap_or_default()
            .to_vec();
        if to < from {
            between.reverse();
        }
        Some(between)
    }

    /// The points of a SID, by its name without the revision: those that its ways
    /// from all runways to the transition have in common, then the transition's.
    pub fn departure(&self, name: &str, transition: Option<&str>) -> Option<Vec<&str>> {
        self.departures.get(name)?.points(transition, true)
    }

    /// The points of a STAR, by its name without the revision: the transition's,
    /// then those that its ways to all runways have in common.
    pub fn arrival(&self, name: &str, transition: Option<&str>) -> Option<Vec<&str>> {
        self.arrivals.get(name)?.points(transition, false)
    }

    /// Its cycle, once that has ended by this day. The file is then out of date and
    /// still works.
    pub fn out_of_date(&self, today: NaiveDate) -> Option<Cycle> {
        self.cycle.has_ended(today).then_some(self.cycle)
    }
}

impl ChartedProcedure {
    /// The transition and what follows it on every body, for a STAR. A SID is the
    /// same from its end.
    fn points(&self, transition: Option<&str>, is_sid: bool) -> Option<Vec<&str>> {
        fn turned(points: &[String], is_sid: bool) -> Vec<&str> {
            let points = points.iter().map(String::as_str);
            if is_sid {
                points.rev().collect()
            } else {
                points.collect()
            }
        }
        let mut path = match transition {
            Some(name) => turned(self.transitions.get(name)?, is_sid),
            None => Vec::new(),
        };
        let shared = path.pop();
        let bodies = self.bodies.iter().map(|body| turned(body, is_sid));
        let common = bodies
            .filter(|body| shared.is_none() || body.first() == shared.as_ref())
            .reduce(|a, b| {
                let same = a.into_iter().zip(b).take_while(|(a, b)| a == b);
                same.map(|(point, _)| point).collect()
            });
        // a SID without a body starts at the airport's navaid, like PLAIN at DEN
        path.extend(common.unwrap_or_else(|| shared.into_iter().collect()));
        if is_sid {
            path.reverse();
        }
        Some(path)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::{
            check_tests::{procedures, shipped as shipped_checker},
            parse::{Token, parse_route},
            procedures::Procedures,
            rules::{Condition, Effect, Name, Requirement, Rule},
        },
        *,
    };
    use crate::{config::DEFAULT_RUNWAYS_FILE_NAME, runways::RunwayData};
    use std::collections::BTreeSet;

    fn shipped() -> NavData {
        let path = Path::new("..").join(DEFAULT_NAVDATA_FILE_NAME);
        let navdata = NavData::load_from_disk(&path).unwrap();
        navdata.expect("navdata.json is shipped")
    }

    /// To about a mile.
    fn assert_near(position: Option<Position>, lat: f64, lon: f64) {
        let position = position.expect("a position");
        let off = (position.lat - lat).abs().max((position.lon - lon).abs());
        assert!(off < 0.02, "{position:?} is not {lat}, {lon}");
    }

    #[test]
    fn a_fix_a_navaid_and_an_airport_have_their_coordinates() {
        let navdata = shipped();
        assert_near(navdata.position("BAYLR", None), 39.553, -105.618);
        assert_near(navdata.position("CYS", None), 41.211, -104.773);
        // a point of the navigation reference system
        assert!(navdata.position("KD54U", None).is_some());
        for code in ["KDEN", "DEN"] {
            assert_near(navdata.airport(code), 39.862, -104.673);
        }
        assert!(navdata.airport("1V6").is_some());
    }

    #[test]
    fn an_airway_gives_the_points_between_two_in_either_direction() {
        let navdata = shipped();
        let j60 = |from, to| navdata.airway("J60", from, to);
        assert_eq!(j60("HVE", "HCT"), Some(vec!["DBL", "DVV"]));
        assert_eq!(j60("HCT", "HVE"), Some(vec!["DVV", "DBL"]));
        assert_eq!(j60("HVE", "DBL"), Some(vec![]));
        assert_eq!(j60("DBL", "DBL"), Some(vec![]));
        // in two parts, with a gap between CIM and ICT
        assert_eq!(navdata.airways["J134"].len(), 2);
        assert_eq!(
            navdata.airway("J134", "GUP", "ROKNE").unwrap(),
            ["CIM", "ICT"]
        );
    }

    #[test]
    fn a_procedure_with_a_transition_gives_its_points_in_the_order_flown() {
        let navdata = shipped();
        let shared = ["WAKIR", "TUULO", "HLTON", "MTSUI", "BAYLR"];
        assert_eq!(navdata.departure("BAYLR", None).unwrap(), shared);
        assert_eq!(
            navdata.departure("BAYLR", Some("TEHRU")).unwrap(),
            [&shared[..], &["BOBBA", "TEHRU"]].concat()
        );
        // a SID without a way of its own from the runways
        assert_eq!(navdata.departure("ROCKI", None).unwrap(), [""; 0]);
        assert_eq!(
            navdata.departure("ROCKI", Some("DBL")).unwrap(),
            ["DEN", "CONNR", "DBL"]
        );
        // its ways to the runways part after WOLPH
        assert_eq!(navdata.arrival("CHOWW", None).unwrap(), ["CHOWW", "WOLPH"]);
        assert_eq!(
            navdata.arrival("CHOWW", Some("STEWW")).unwrap(),
            ["STEWW", "RIGLL", "AALAN", "CHOWW", "WOLPH"]
        );
    }

    #[test]
    fn an_unknown_name_gives_nothing() {
        let navdata = shipped();
        let denver = navdata.airport("KDEN");
        assert_eq!(navdata.position("XXXXX", None), None);
        assert_eq!(navdata.position("XXXXX", denver), None);
        assert_eq!(navdata.airport("KXXX"), None);
        assert_eq!(navdata.airway("J999", "HVE", "DBL"), None);
        assert_eq!(navdata.airway("J60", "HVE", "BAYLR"), None);
        assert_eq!(navdata.departure("XXXXX", None), None);
        assert_eq!(navdata.departure("BAYLR", Some("DBL")), None);
        // a STAR is no SID
        assert_eq!(navdata.departure("CHOWW", None), None);
        assert_eq!(navdata.arrival("BAYLR", None), None);
    }

    #[test]
    fn of_two_points_with_one_name_the_nearest_to_the_previous_point_is_taken() {
        let navdata = shipped();
        // the NDBs of Great Bend, Kansas and Marshall, Minnesota
        assert_eq!(navdata.navaids["GB"].len(), 2);
        let after = |previous| navdata.position("GB", navdata.position(previous, None));
        assert_near(after("ICT"), 38.252, -98.856);
        assert_near(after("FSD"), 44.502, -95.911);
    }

    #[test]
    fn data_of_a_cycle_that_has_ended_is_out_of_date_and_still_works() {
        let navdata = shipped();
        let Cycle { from, to } = navdata.cycle;
        assert_eq!((to - from).num_days(), 27);
        assert_eq!(navdata.out_of_date(from), None);
        assert_eq!(navdata.out_of_date(to), None);
        let after = to.succ_opt().unwrap();
        assert_eq!(navdata.out_of_date(after), Some(navdata.cycle));
        assert!(navdata.position("BAYLR", None).is_some());
    }

    #[test]
    fn missing_data_is_none_and_broken_data_an_error() {
        let path = std::env::temp_dir().join(format!("vzdv-navdata-{}", std::process::id()));
        let _ = fs::remove_file(&path);
        assert_eq!(NavData::load_from_disk(&path).unwrap(), None);
        fs::write(&path, r#"{"fixes": {}}"#).unwrap();
        assert!(NavData::load_from_disk(&path).is_err());
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn every_point_of_an_airway_or_a_procedure_has_a_position() {
        let navdata = shipped();
        let airways = navdata.airways.values().flatten();
        let charted = navdata.departures.values().chain(navdata.arrivals.values());
        let charted = charted.flat_map(|one| one.bodies.iter().chain(one.transitions.values()));
        for point in airways.chain(charted).flatten() {
            assert!(navdata.position(point, None).is_some(), "{point}");
        }
    }

    #[test]
    fn every_config_airport_has_a_position() {
        let navdata = shipped();
        let runways = Path::new("..").join(DEFAULT_RUNWAYS_FILE_NAME);
        for code in RunwayData::load_from_disk(&runways)
            .unwrap()
            .airports
            .keys()
        {
            assert!(navdata.airport(code).is_some(), "{code}");
        }
    }

    /// The SIDs and STARs of `procedures.json` that the navigation data has not, or
    /// has with another revision or other transitions.
    fn differences<'a>(navdata: &NavData, procedures: &'a Procedures) -> Vec<&'a str> {
        let differs = |charted: Option<&ChartedProcedure>, revision, transitions: Vec<&String>| {
            charted.is_none_or(|charted| {
                charted.revision != revision || !charted.transitions.keys().eq(transitions)
            })
        };
        let sids = procedures.departures.iter().filter(|(name, sid)| {
            let transitions = sid.transitions.keys().collect();
            differs(navdata.departures.get(*name), sid.revision, transitions)
        });
        let stars = procedures.arrivals.iter().filter(|(name, star)| {
            let transitions = star.transitions.iter().collect();
            differs(navdata.arrivals.get(*name), star.revision, transitions)
        });
        let sids = sids.map(|(name, _)| name.as_str());
        sids.chain(stars.map(|(name, _)| name.as_str())).collect()
    }

    /// One command writes both files, so neither is renewed without the other.
    #[test]
    fn the_procedures_are_of_the_same_cycle_and_revisions() {
        let navdata = shipped();
        let mut procedures = procedures().unwrap();
        assert_eq!(navdata.cycle, procedures.cycle);
        assert_eq!(differences(&navdata, &procedures), [""; 0]);
        procedures.departures.get_mut("BAYLR").unwrap().revision += 1;
        procedures.arrivals.get_mut("CHOWW").unwrap().revision += 1;
        assert_eq!(differences(&navdata, &procedures), ["BAYLR", "CHOWW"]);
    }

    /// The names a rule writes out or refers to.
    fn names(rule: &Rule) -> Vec<&Name> {
        fn of_conditions(conditions: &[Condition]) -> Vec<&Name> {
            let names = conditions.iter().flat_map(|condition| match condition {
                Condition::FirstNamesIn(names)
                | Condition::FirstFixesNotIn(names)
                | Condition::LastNamesIn(names) => names.iter().collect(),
                Condition::Group(group) => {
                    let sets = group.any.iter();
                    sets.flat_map(|set| of_conditions(set)).collect()
                }
                _ => Vec::new(),
            });
            names.collect()
        }
        let mut names = of_conditions(&rule.applies);
        match &rule.effect {
            Effect::Requires(Requirement::Route { one_of, .. }) => {
                names.extend(one_of.iter().flatten());
            }
            Effect::Expects(expected) => names.extend(expected.direct.iter().chain(&expected.sid)),
            _ => {}
        }
        names.extend(rule.suggest.iter().flatten());
        names.extend(rule.fallback.iter().flatten());
        names
    }

    #[test]
    fn the_names_of_the_rules_are_in_the_data() {
        let navdata = shipped();
        let checker = shipped_checker();
        let rules = checker.rules();
        let listed = rules.files.iter().flat_map(|file| &file.procedures);
        let listed = listed.cloned().map(Name::Procedure);
        let used = rules.rules.iter().flat_map(names).cloned();
        let missing: BTreeSet<String> = listed
            .chain(used)
            .filter_map(|name| match name {
                Name::Exact(name) => {
                    let is_there = navdata.position(&name, None).is_some()
                        || navdata.airways.contains_key(&name);
                    (!is_there).then_some(name)
                }
                Name::Procedure(name) => {
                    let is_there = navdata.departures.contains_key(&name)
                        || navdata.arrivals.contains_key(&name);
                    (!is_there).then(|| format!("{name}#"))
                }
            })
            .collect();
        // DEN#: the DENVER departure, radar vectors only, isn't in the FAA's data.
        // BKF#: nor is Buckley's own departure. APRES#: nor is Eagle's unpublished one.
        // OAL, a gate of ids.json: the VORTAC of Coaldale, Nevada is outside the area.
        // COS, another: only a VOR test facility has that name in the FAA's data.
        // DCT is a direct flight.
        let expected = ["APRES#", "BKF#", "COS", "DCT", "DEN#", "OAL"];
        assert_eq!(missing, expected.map(String::from).into());
    }

    /// A `fallback` is chosen by the way to the arrival, which can be far from ZDV.
    #[test]
    fn the_arrivals_the_rules_name_are_in_the_data() {
        let navdata = shipped();
        let checker = shipped_checker();
        let conditions = checker.rules().rules.iter().flat_map(|rule| &rule.applies);
        let arrivals = conditions.filter_map(|condition| match condition {
            Condition::Arrival(airports) => Some(airports),
            _ => None,
        });
        let missing: BTreeSet<&String> = arrivals
            .flatten()
            .filter(|icao| navdata.airport(icao).is_none())
            .collect();
        assert_eq!(missing, BTreeSet::new());
    }

    /// 100 IFR routes of the VATSIM feed to, from or over the area. What isn't found
    /// is mostly outside it, or a coordinate: run with `--nocapture` for the names.
    #[test]
    fn names_of_filed_routes_are_found() {
        let navdata = shipped();
        let routes = include_str!("../../testdata/vatsim-routes-2026-12-27.json");
        let routes: Vec<[String; 3]> = serde_json::from_str(routes).unwrap();
        assert_eq!(routes.len(), 100);
        let (mut all, mut missing) = (0, Vec::new());
        for [departure, arrival, route] in &routes {
            let parsed = parse_route(route, departure, arrival);
            let mut previous = navdata.airport(departure);
            for (index, token) in parsed.tokens.iter().enumerate() {
                let point = |index: Option<usize>| match parsed.tokens.get(index?)? {
                    Token::Point(name) => Some(name.as_str()),
                    Token::Sid(filed) | Token::Star(filed) => filed.transition.as_deref(),
                    _ => None,
                };
                let is_found = match token {
                    Token::Point(name) => {
                        let position = navdata.position(name, previous);
                        previous = position.or(previous);
                        position.is_some()
                    }
                    Token::Airway(name) => point(index.checked_sub(1))
                        .zip(point(Some(index + 1)))
                        .is_some_and(|(from, to)| navdata.airway(name, from, to).is_some()),
                    Token::Sid(filed) | Token::Star(filed) | Token::Procedure(filed) => {
                        let transition = filed.transition.as_deref();
                        let sid = navdata.departure(&filed.name, transition);
                        sid.or_else(|| navdata.arrival(&filed.name, transition))
                            .is_some()
                    }
                    Token::Coordinate(_) | Token::Unknown(_) => false,
                };
                all += 1;
                if !is_found {
                    missing.push(format!("{token:?}"));
                }
            }
        }
        let found = all - missing.len();
        println!("{found} of {all} found, not:\n{}", missing.join("\n"));
        assert!(found * 100 >= all * 35, "{found} of {all}");
    }
}
