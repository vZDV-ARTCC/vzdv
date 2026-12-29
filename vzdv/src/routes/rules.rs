//! The route rules in `ids_routes/`: their format, and the loader.
//!
//! Each file, next to `ids.json` at the repository root, holds the rules of
//! one document. A rule says in our own words what the document asks and where
//! it says so; no text of a document goes into a file. A rule is `confirmed`
//! when the owner merges the pull request that brings it; until then it is a
//! `draft`. [`RouteRules::load`] checks the files, and `cargo t` checks the
//! shipped ones.
//!
//! # A file
//!
//! - `document`: the title as in `ids_documents.json` (for kind `OWNER`, any text).
//! - `kind`: `SOP`, `LOA`, or `OWNER` for a preference that is in neither.
//! - `revision`: the order number; may be empty or left out.
//! - `effective`, `read_on`: dates (`2026-12-21`): the document's, and the day
//!   its rules were written from it.
//! - `groups` (optional): sets of conditions by name, for a rule's `group`. A
//!   group is one set, or `{"any": [sets]}`, of which one must hold. A set has
//!   the conditions of `applies`, without `group`.
//! - `procedures` (optional): SIDs and STARs that `ids.json` does not have,
//!   without `#`, for the rules of every file.
//! - `source`: for kind `OWNER`, always and only: `statement`, `by`, `on` (a
//!   date) and `where`.
//! - `rules`: the rules.
//!
//! # A rule
//!
//! - `id`: the file's name, a slash, and a name of its own. No two rules share one.
//! - `applies`: the flights the rule is for. Every condition named must hold:
//!   - `departure`, `arrival`, `departure_not`, `arrival_not`: airport lists.
//!   - `first_names_in`, `last_names_in`: name lists. One of the route's first
//!     (last) two names is in the list; so a rule knows the way a flight leaves
//!     or comes in.
//!   - `first_fixes_not_in`: a name list without SIDs and STARs. None of the
//!     route's first two names is a fix of the list; a filed procedure is not
//!     looked at. Beside `first_names_in` it makes the gate fix a route files
//!     its way out, and leaves the SID's own corridor for a route without one.
//!   - `engine`: a list of `jet`, `turboprop`, `piston`.
//!   - `type`, `type_not`: lists of ICAO type designators.
//!   - `tas_over`, `tas_max`: knots.
//!   - `filed_at_or_above_ft`, `filed_at_or_below_ft`: feet; the filed altitude is
//!     this or more, or this or less.
//!   - `group`: a name from the file's `groups`.
//!   - `rnav`: `true` or `false`.
//!   - `sid`: `true` or `false`: the route files a SID, any, or none.
//!   - `flow`: `{"dep_runway": [runways]}`: the runway that the airport's active
//!     departure flow gives the flight's SID is one of these; or `{"arr_runway":
//!     [runways]}`: the same with the arrival flow and the STAR.
//! - exactly one of:
//!   - `requires`: `{"route": {"at": .., "one_of": [name sequences]}}`, or
//!     `{"altitude": {"min_ft": .., "max_ft": ..}}` with at least one of the two.
//!     `at` is `start`, `end`, `anywhere` or `whole`. The sequence `["DCT"]` is a
//!     flight direct to its arrival, a route without names, wherever `at` is.
//!   - `expect`: at least one of `altitude_ft` (a number), `speed`, `where`,
//!     `instead_of` (texts), `direct` (a name) and `sid` (a `NAME#`: the SID a
//!     controller gives the flight).
//!   - `allows`: `{"route": {"at": ..}}`: the document accepts what is filed at
//!     this place. From an LOA it sets an SOP's route requirement there aside.
//!   - `cruise`: `{"one_of_ft": [11000]}`, `{"min_ft": 15000}` or `{"max_ft":
//!     12000}`: the cruise altitudes the document gives these flights. They take the
//!     place of those for the direction of flight ([`super::altitude`]), and say
//!     nothing of the route. An altitude in `requires` is a limit that a route is
//!     judged with, whatever the direction.
//! - `level`: `required`, `advised` or `preferred` with `requires`; `required` or
//!   `advised` with `cruise`; `info` with `expect` and `allows`.
//! - `reason`: one sentence for the controller.
//! - `short`, beside `requires` only: what the rule wants, in at most
//!   [`SHORT_LENGTH`] characters, for a list with one line per flight.
//! - `suggest` (optional), beside `requires` only: a list of names, one whole
//!   route to offer to a flight the rule is for. It meets the rule. `["DCT"]` is
//!   the direct flight.
//! - `fallback` (optional), beside a `requires` on the `start` or the `end`, or on a
//!   sequence `anywhere` if the rule names an `arrival`: lists of names, each a start
//!   or an end, or a way before the rest, to offer when the filed route doesn't say
//!   which of `one_of` fits: `[["EKR#", "EKR"], ["GYPSM#", "RLG"]]`. Each meets the
//!   rule. The one that makes the shortest route is offered.
//! - `section`, `page`: where the document says it. An `OWNER` file has neither
//!   (empty, 0 or left out).
//! - `status`: `draft`, or `confirmed` with `confirmed`: `by`, `on` (a date) and
//!   `story`.
//!
//! # Names and references
//!
//! A name ending in `#` is a SID or STAR in any revision: `CONNR#` is CONNR7
//! and CONNR8. Any other name is a fix, a navaid or an airway.
//!
//! A reference takes names from where they already are instead of copying them.
//! A name list or an airport list is one reference, or a list of names and
//! references. An entry of `one_of` is a sequence (a list of names), or a
//! reference, of which each name is a sequence of its own.
//!
//! - `{"ids": "KDEN.depCorridors", "take": "gates"}`: the `gates` of those
//!   entries of `ids.json`; `"take": "sids"`: the entries' own names, with `#`.
//!   LUFSE's entry has the name of a fix, so a rule about SIDs doesn't take it.
//!   `"direction": "West"` takes only that direction's entries, `"gate":
//!   "BAYLR"` only the entry of that name.
//! - `{"ids": "KDEN.arrGates", "take": "stars"}`: the gates' STARs, with `#`;
//!   `"gate": "NW"` takes only that gate's.
//! - `{"procedures_of": "d01-zdv"}`: that file's `procedures`, with `#`.
//! - `{"preset": "D01"}`, in an airport list: the airports of that filter preset
//!   of the IDS ([`TRACON_PRESETS`]), as the IDS names them (`KAPA`, `1V6`).
//! - `{"center": "ZDV"}`, in an airport list: ZDV's airports, which are those of
//!   `ids_documents.json` and of the presets D01 and COS.
//!
//! # What the loader does with a fault
//!
//! Each fault is a [`Problem`] that names the file and, if it is inside one,
//! the rule. The rest still loads.
//!
//! 1. A file that isn't valid JSON, or has an unknown field, a missing one or a
//!    value of the wrong type, anywhere, is left out.
//! 2. A `document` that isn't in `ids_documents.json` is only reported.
//! 3. A second rule with the same `id` is left out.
//! 4. A rule is left out when a reference in it finds nothing, or when it writes
//!    out a `NAME#` that is no SID or STAR of `ids.json` or of a file's
//!    `procedures`, or a `DCT` that isn't a sequence of its own.
//! 5. A `confirmed` rule without `by`, `on` and `story` counts as a draft.
//! 6. Without a `short`, or with one that is too long, a rule still works, and
//!    its `reason` stands in for it. A `suggest`, or a list of `fallback`, that is
//!    empty, doesn't meet its own rule or has a `NAME#` as in 4 is dropped, and so
//!    is either beside anything but `requires`. The rule still works.
//! 7. A rule that breaks the format in another way (two of `requires`, `expect`,
//!    `allows` and `cruise`, a level that doesn't fit, an unknown group, no section
//!    or page, an empty list) is left out. Without a fitting `source`, all of the
//!    file's rules are.

use super::conflict::is_met_by;
use crate::{
    config::ConfigIDS,
    ids::{AirportProcedure, SplitProcedure, ids_ident},
    ids_documents::{EXTERNAL_KEY, IdsDocuments},
    ids_presets::TRACON_PRESETS,
};
use chrono::NaiveDate;
use itertools::Itertools;
use log::warn;
use serde::{
    Deserialize, Deserializer,
    de::{
        Error as _, IgnoredAny, IntoDeserializer, MapAccess, SeqAccess, Visitor,
        value::{MapAccessDeserializer, SeqAccessDeserializer},
    },
};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fmt, fs,
    io::ErrorKind,
    marker::PhantomData,
    path::Path,
};

/// Default place to look for the rules files, beside `ids.json`.
pub const DEFAULT_IDS_ROUTES_DIR_NAME: &str = "ids_routes";

/// How a direct flight is filed, and how the files write it.
pub(super) const DIRECT: &str = "DCT";

/// Whether the sequence is a direct flight.
pub(super) fn is_direct(sequence: &[Name]) -> bool {
    matches!(sequence, [Name::Exact(name)] if name == DIRECT)
}

/// The most characters a rule's `short` has.
pub const SHORT_LENGTH: usize = 30;

/// The rules of every file, their references looked up.
#[derive(Debug, Clone, Default)]
pub struct RouteRules {
    pub files: Vec<RuleFile>,
    /// In the files' order.
    pub rules: Vec<Rule>,
    /// What's wrong with the files. The rules and files left out are only here.
    pub problems: Vec<Problem>,
    /// Tells one state of the files from another: the first 12 characters of the
    /// SHA-256 over the files that loaded, by name (each name, a zero byte, and
    /// the text).
    pub version: String,
}

/// A fault in a rules file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The file's name, without `.json`.
    pub file: String,
    /// The rule's id, if the fault is inside one that has an id.
    pub rule: Option<String>,
    /// The fault, and what the loader did about it.
    pub what: String,
}

/// What a file says about its document.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleFile {
    /// Without `.json`.
    pub name: String,
    pub document: String,
    pub kind: DocumentKind,
    pub revision: Option<String>,
    pub effective: NaiveDate,
    pub read_on: NaiveDate,
    /// SIDs and STARs that `ids.json` doesn't have, without `#`. The rules of
    /// every file can name them.
    pub procedures: Vec<String>,
    /// For [`DocumentKind::Owner`] only.
    pub source: Option<Source>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum DocumentKind {
    Sop,
    Loa,
    /// No document: a preference, with where it comes from in [`RuleFile::source`].
    Owner,
}

/// Where an `OWNER` file's rules come from.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub statement: String,
    pub by: String,
    pub on: NaiveDate,
    #[serde(rename = "where")]
    pub place: String,
}

/// One rule, its references looked up.
#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub id: String,
    /// The [`RuleFile::name`] of its file.
    pub file: String,
    /// The rule is for the flights every one of these holds for.
    pub applies: Vec<Condition>,
    pub effect: Effect,
    pub level: Level,
    pub reason: String,
    /// What it wants, in a few words. Only with [`Effect::Requires`], where every
    /// shipped rule has one.
    pub short: Option<String>,
    /// A whole route to offer, which meets the rule. Only with
    /// [`Effect::Requires`].
    pub suggest: Option<Vec<Name>>,
    /// What to offer at the start, at the end or on the way, whichever the rule is
    /// about, when the filed route singles out none of the accepted sequences. Each
    /// meets the rule.
    pub fallback: Vec<Vec<Name>>,
    /// Always there for an SOP or LOA, like the page.
    pub section: Option<String>,
    pub page: Option<u32>,
    pub status: Status,
}

/// Whether a rule with these conditions is for flights to certain airports.
pub(super) fn names_arrival(applies: &[Condition]) -> bool {
    let is_arrival = |condition: &Condition| matches!(condition, Condition::Arrival(_));
    applies.iter().any(is_arrival)
}

/// One condition on a flight. Its lists are never empty.
#[derive(Debug, Clone, PartialEq)]
pub enum Condition {
    /// ICAO codes (or `1V6`), as in every airport list here.
    Departure(Vec<String>),
    DepartureNot(Vec<String>),
    Arrival(Vec<String>),
    ArrivalNot(Vec<String>),
    /// One of the route's first two names is in the list.
    FirstNamesIn(Vec<Name>),
    /// None of the route's first two names is one of these fixes. There is no
    /// [`Name::Procedure`] in the list.
    FirstFixesNotIn(Vec<Name>),
    /// One of the route's last two names is in the list.
    LastNamesIn(Vec<Name>),
    Engine(Vec<Engine>),
    /// ICAO type designators.
    Type(Vec<String>),
    TypeNot(Vec<String>),
    /// Knots; more than this.
    TasOver(u32),
    /// Knots; this or less.
    TasMax(u32),
    /// The filed altitude, in feet, is this or more.
    FiledAtOrAboveFt(u32),
    /// It is this or less.
    FiledAtOrBelowFt(u32),
    Rnav(bool),
    /// Whether the route files a SID, be it one of the airport's or not.
    Sid(bool),
    /// The runway that the airport's active departure flow gives the flight's
    /// SID is one of these.
    DepRunway(Vec<String>),
    /// The runway that the airport's active arrival flow gives the flight's
    /// STAR is one of these.
    ArrRunway(Vec<String>),
    Group(Group),
}

/// A named group of flights: those for which every condition of at least one of
/// its sets holds.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub name: String,
    pub any: Vec<Vec<Condition>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Jet,
    Turboprop,
    Piston,
}

/// A name in a route.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Name {
    /// A fix, navaid or airway: this very name.
    Exact(String),
    /// A SID or STAR in any revision; the name has neither revision nor `#`.
    Procedure(String),
}

/// What a rule says about the flights it is for.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    Requires(Requirement),
    Expects(Expectation),
    /// The document accepts what is filed at this place. From an LOA it sets an
    /// SOP's route requirement there aside.
    AllowsRoute(At),
    Cruise(Cruise),
}

/// The cruise altitudes a document gives a flight, in feet.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cruise {
    /// Never empty.
    OneOfFt(Vec<u32>),
    MinFt(u32),
    MaxFt(u32),
}

impl Cruise {
    pub fn accepts(&self, filed_ft: u32) -> bool {
        match self {
            Self::OneOfFt(altitudes) => altitudes.contains(&filed_ft),
            Self::MinFt(min) => filed_ft >= *min,
            Self::MaxFt(max) => filed_ft <= *max,
        }
    }

    /// Those the document names, which are right in any direction.
    pub fn named_ft(&self) -> &[u32] {
        match self {
            Self::OneOfFt(altitudes) => altitudes,
            Self::MinFt(limit) | Self::MaxFt(limit) => std::slice::from_ref(limit),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Requirement {
    /// One of these sequences of names is at this place in the route. The one of
    /// `DCT` alone is a route without names.
    Route { at: At, one_of: Vec<Vec<Name>> },
    /// At least one of the two is there.
    Altitude {
        min_ft: Option<u32>,
        max_ft: Option<u32>,
    },
}

/// What the flight will get; at least one of these is there.
#[derive(Debug, Clone, PartialEq)]
pub struct Expectation {
    pub altitude_ft: Option<u32>,
    pub speed: Option<String>,
    /// The file's `where`.
    pub place: Option<String>,
    pub instead_of: Option<String>,
    pub direct: Option<Name>,
    /// The SID a controller gives the flight; a [`Name::Procedure`].
    pub sid: Option<Name>,
}

/// A place in the route.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum At {
    Start,
    End,
    Anywhere,
    Whole,
}

/// How much a rule asks: `Info` with [`Effect::Expects`] and
/// [`Effect::AllowsRoute`], one of the others with [`Effect::Requires`], and one of
/// the first two with [`Effect::Cruise`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Required,
    Advised,
    Preferred,
    Info,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Draft,
    Confirmed {
        by: String,
        on: NaiveDate,
        story: String,
    },
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.rule {
            Some(rule) => write!(f, "{}, rule {rule}: {}", self.file, self.what),
            None => write!(f, "{}: {}", self.file, self.what),
        }
    }
}

/// As the files write it.
impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exact(name) => f.write_str(name),
            Self::Procedure(name) => write!(f, "{name}#"),
        }
    }
}

impl RouteRules {
    /// Read the directory's files, load them and log the problems. A missing
    /// directory gives no rules.
    pub fn load_from_dir(dir: &Path, ids: &ConfigIDS, documents: &IdsDocuments) -> Self {
        let (files, problems) = read_rule_files(dir);
        let mut loaded = Self::load(&files, ids, documents);
        loaded.problems.splice(0..0, problems);
        loaded.log_problems();
        loaded
    }

    /// Load the files, given as their names without `.json` and their texts.
    pub fn load<N: AsRef<str>, T: AsRef<str>>(
        files: &[(N, T)],
        ids: &ConfigIDS,
        documents: &IdsDocuments,
    ) -> Self {
        let mut loaded = Self::default();
        let mut parsed = Vec::new();
        for (name, text) in files {
            match parse_file(name.as_ref(), text.as_ref()) {
                Ok(file) => parsed.push(file),
                Err(problems) => loaded.problems.extend(problems),
            }
        }
        let mut hash = Sha256::new();
        for (name, text) in files
            .iter()
            .map(|(name, text)| (name.as_ref(), text.as_ref()))
            .filter(|(name, _)| parsed.iter().any(|file| file.about.name == *name))
            .sorted()
        {
            hash.update(name);
            hash.update([0]);
            hash.update(text);
        }
        loaded.version = hash
            .finalize()
            .iter()
            .take(6)
            .map(|byte| format!("{byte:02x}"))
            .collect();

        // a rule can refer to the procedures of any file
        let procedures = parsed
            .iter()
            .map(|file| (file.about.name.clone(), file.about.procedures.clone()))
            .collect();
        let mut taken_ids = HashSet::new();
        for file in parsed {
            loaded.add_file(file, ids, &procedures, documents, &mut taken_ids);
        }
        loaded
    }

    /// The rule with this id.
    pub fn rule(&self, id: &str) -> Option<&Rule> {
        self.rules.iter().find(|rule| rule.id == id)
    }

    /// The file a [`Rule::file`] names.
    pub fn file(&self, name: &str) -> Option<&RuleFile> {
        self.files.iter().find(|file| file.name == name)
    }

    pub fn log_problems(&self) {
        for problem in &self.problems {
            warn!("IDS route rules: {problem}");
        }
    }

    fn add_file(
        &mut self,
        file: ParsedFile,
        ids: &ConfigIDS,
        procedures: &HashMap<String, Vec<String>>,
        documents: &IdsDocuments,
        taken_ids: &mut HashSet<String>,
    ) {
        let ParsedFile {
            about,
            groups,
            rules,
        } = file;
        let mut report = |rule: Option<&str>, what: String| {
            self.problems.push(Problem {
                file: about.name.clone(),
                rule: rule.map(str::to_string),
                what,
            });
        };

        let is_owner = about.kind == DocumentKind::Owner;
        if !is_owner && !has_title(documents, &about.document) {
            report(
                None,
                format!(
                    "the document `{}` is not in ids_documents.json; its rules still load",
                    about.document
                ),
            );
        }
        let source_fits = about.source.is_some() == is_owner;
        if !source_fits {
            report(
                None,
                "`source` is for kind OWNER, always and only; all rules of the file are left out"
                    .to_string(),
            );
        }

        let lookup = Lookup {
            ids,
            documents,
            procedures,
            file: &about.name,
        };
        let groups: HashMap<String, Result<Group, String>> = groups
            .into_iter()
            .map(|(name, sets)| (name.clone(), lookup.group(name, sets)))
            .collect();
        for (name, group) in groups.iter().sorted_by_key(|(name, _)| *name) {
            if let Err(fault) = group {
                report(
                    None,
                    format!("group `{name}`: {fault}; the rules that use it are left out"),
                );
            }
        }

        for raw in rules {
            let id = raw.id.clone();
            let is_own_id = id
                .strip_prefix(&about.name)
                .and_then(|rest| rest.strip_prefix('/'))
                .is_some_and(|own| !own.is_empty());
            if taken_ids.contains(&id) {
                report(
                    Some(&id),
                    "a second rule with this id; it is left out".to_string(),
                );
                continue;
            }
            if !is_own_id {
                report(
                    Some(&id),
                    format!(
                        "the id does not start with `{}/`; the rule is left out",
                        about.name
                    ),
                );
                continue;
            }
            taken_ids.insert(id.clone());
            match lookup.rule(raw, is_owner, &groups) {
                Ok((rule, faults)) => {
                    for fault in faults {
                        report(Some(&id), fault);
                    }
                    if source_fits {
                        self.rules.push(rule);
                    }
                }
                Err(fault) => report(Some(&id), format!("{fault}; the rule is left out")),
            }
        }
        self.files.push(about);
    }
}

/// The directory's `.json` files as [`RouteRules::load`] takes them, sorted by
/// name, and what couldn't be read. A missing directory gives neither.
pub fn read_rule_files(dir: &Path) -> (Vec<(String, String)>, Vec<Problem>) {
    let mut files = Vec::new();
    let mut problems = Vec::new();
    let mut report = |path: &Path, e: std::io::Error| {
        problems.push(Problem {
            file: file_name(path),
            rule: None,
            what: format!("cannot be read: {e}"),
        });
    };
    match fs::read_dir(dir) {
        Ok(entries) => {
            for entry in entries {
                let path = match entry {
                    Ok(entry) => entry.path(),
                    Err(e) => {
                        report(dir, e);
                        continue;
                    }
                };
                if path.extension().is_none_or(|extension| extension != "json") {
                    continue;
                }
                match fs::read_to_string(&path) {
                    Ok(text) => files.push((file_name(&path), text)),
                    Err(e) => report(&path, e),
                }
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => report(dir, e),
    }
    files.sort();
    problems.sort_by(|a, b| a.file.cmp(&b.file));
    (files, problems)
}

/// The path's last part, without `.json`.
fn file_name(path: &Path) -> String {
    path.file_stem()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// Whether any airport's list, or the neighbouring centers', has the title;
/// compared as [`IdsDocuments::documents_for`] does.
fn has_title(documents: &IdsDocuments, title: &str) -> bool {
    let wanted = title.trim().to_lowercase();
    documents
        .0
        .values()
        .flatten()
        .any(|title| title.trim().to_lowercase() == wanted)
}

// The files as written.

/// A file, with the parts of its groups and rules still to be read, so that a
/// fault in one can be told by its name.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile<'a> {
    document: String,
    kind: DocumentKind,
    revision: Option<String>,
    effective: NaiveDate,
    read_on: NaiveDate,
    #[serde(borrow, default, deserialize_with = "entries")]
    groups: Vec<(String, &'a RawValue)>,
    #[serde(default)]
    procedures: Vec<String>,
    source: Option<Source>,
    #[serde(borrow)]
    rules: Vec<&'a RawValue>,
}

/// A file all of which could be read.
struct ParsedFile {
    about: RuleFile,
    /// By name, their sets of conditions.
    groups: Vec<(String, Vec<RawConditions>)>,
    rules: Vec<RawRule>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRule {
    id: String,
    applies: RawConditions,
    requires: Option<RawRequires>,
    expect: Option<RawExpect>,
    allows: Option<RawAllows>,
    cruise: Option<Cruise>,
    level: Level,
    reason: String,
    short: Option<String>,
    suggest: Option<Vec<String>>,
    #[serde(default)]
    fallback: Vec<Vec<String>>,
    section: Option<String>,
    page: Option<i64>,
    status: RawStatus,
    confirmed: Option<RawConfirmed>,
}

/// Only a rule's id, to name one that can't be read.
#[derive(Deserialize)]
struct RuleId {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConditions {
    departure: Option<AirportList>,
    departure_not: Option<AirportList>,
    arrival: Option<AirportList>,
    arrival_not: Option<AirportList>,
    first_names_in: Option<NameList>,
    first_fixes_not_in: Option<NameList>,
    last_names_in: Option<NameList>,
    engine: Option<Vec<Engine>>,
    #[serde(rename = "type")]
    types: Option<Vec<String>>,
    #[serde(rename = "type_not")]
    types_not: Option<Vec<String>>,
    tas_over: Option<u32>,
    tas_max: Option<u32>,
    filed_at_or_above_ft: Option<u32>,
    filed_at_or_below_ft: Option<u32>,
    /// Only a rule's conditions can name a group.
    group: Option<String>,
    rnav: Option<bool>,
    sid: Option<bool>,
    flow: Option<RawFlow>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFlow {
    dep_runway: Option<Vec<String>>,
    arr_runway: Option<Vec<String>>,
}

/// Whether a group is an `any` of sets.
#[derive(Deserialize)]
struct HasAny {
    any: Option<IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAny {
    any: Vec<RawConditions>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRequires {
    route: Option<RawRoute>,
    altitude: Option<RawAltitude>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRoute {
    at: At,
    one_of: Vec<Entry<Vec<String>, NameRef>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAltitude {
    min_ft: Option<u32>,
    max_ft: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawExpect {
    altitude_ft: Option<u32>,
    speed: Option<String>,
    #[serde(rename = "where")]
    place: Option<String>,
    instead_of: Option<String>,
    direct: Option<String>,
    sid: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAllows {
    route: RawAllowedRoute,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAllowedRoute {
    at: At,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum RawStatus {
    Draft,
    Confirmed,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfirmed {
    by: Option<String>,
    on: Option<String>,
    story: Option<String>,
}

/// A value written out, or a reference: a JSON object.
enum Entry<T, R> {
    Own(T),
    Ref(R),
}

/// One reference, or a list of entries.
type ListOf<R> = Entry<Vec<Entry<String, R>>, R>;
type NameList = ListOf<NameRef>;
type AirportList = ListOf<AirportRef>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NameRef {
    ids: Option<String>,
    direction: Option<String>,
    gate: Option<String>,
    take: Option<Take>,
    procedures_of: Option<String>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Take {
    Gates,
    Sids,
    Stars,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AirportRef {
    preset: Option<String>,
    center: Option<String>,
}

impl<'de, T: Deserialize<'de>, R: Deserialize<'de>> Deserialize<'de> for Entry<T, R> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct EntryVisitor<T, R>(PhantomData<(T, R)>);

        impl<'de, T: Deserialize<'de>, R: Deserialize<'de>> Visitor<'de> for EntryVisitor<T, R> {
            type Value = Entry<T, R>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("names or a reference")
            }

            fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Self::Value, E> {
                T::deserialize(text.into_deserializer()).map(Entry::Own)
            }

            fn visit_seq<A: SeqAccess<'de>>(self, list: A) -> Result<Self::Value, A::Error> {
                T::deserialize(SeqAccessDeserializer::new(list)).map(Entry::Own)
            }

            fn visit_map<A: MapAccess<'de>>(self, object: A) -> Result<Self::Value, A::Error> {
                R::deserialize(MapAccessDeserializer::new(object)).map(Entry::Ref)
            }
        }

        deserializer.deserialize_any(EntryVisitor(PhantomData))
    }
}

/// An object's entries. A name that is there twice is a fault; a map would keep
/// the last one and say nothing.
fn entries<'de: 'a, 'a, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<(String, &'a RawValue)>, D::Error> {
    struct EntriesVisitor;

    impl<'de> Visitor<'de> for EntriesVisitor {
        type Value = Vec<(String, &'de RawValue)>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("an object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut object: A) -> Result<Self::Value, A::Error> {
            let mut entries: Self::Value = Vec::new();
            while let Some((name, value)) = object.next_entry::<String, _>()? {
                if entries.iter().any(|(other, _)| *other == name) {
                    return Err(A::Error::custom(format!("`{name}` is there twice")));
                }
                entries.push((name, value));
            }
            Ok(entries)
        }
    }

    deserializer.deserialize_map(EntriesVisitor)
}

/// Read a file whole, or say everything in it that can't be read.
fn parse_file(name: &str, text: &str) -> Result<ParsedFile, Vec<Problem>> {
    let problem = |rule: Option<String>, fault: String| Problem {
        file: name.to_string(),
        rule,
        what: format!("{fault}; the file is left out"),
    };
    let raw: RawFile = serde_json::from_str(text)
        .map_err(|e| vec![problem(None, fault_with_line(text, text, &e))])?;

    let mut problems = Vec::new();
    if let Some(procedure) = raw.procedures.iter().find(|name| name.contains('#')) {
        problems.push(problem(
            None,
            format!("`procedures` has `{procedure}`; names there have no `#`"),
        ));
    }
    let mut groups = Vec::new();
    for (group, part) in raw.groups {
        match parse_group(part.get()) {
            Ok(sets) if sets.iter().all(|set| set.group.is_none()) => groups.push((group, sets)),
            Ok(_) => problems.push(problem(
                None,
                format!("group `{group}` has a `group`; only a rule can"),
            )),
            Err(e) => problems.push(problem(
                None,
                format!("group `{group}`, {}", fault_with_line(text, part.get(), &e)),
            )),
        }
    }
    let mut rules = Vec::new();
    for (index, part) in raw.rules.into_iter().enumerate() {
        match serde_json::from_str::<RawRule>(part.get()) {
            Ok(rule) => rules.push(rule),
            Err(e) => {
                let fault = fault_with_line(text, part.get(), &e);
                problems.push(match serde_json::from_str::<RuleId>(part.get()) {
                    Ok(rule) => problem(Some(rule.id), fault),
                    Err(_) => problem(None, format!("rule number {}, {fault}", index + 1)),
                });
            }
        }
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    Ok(ParsedFile {
        about: RuleFile {
            name: name.to_string(),
            document: raw.document,
            kind: raw.kind,
            revision: raw.revision.and_then(filled_text),
            effective: raw.effective,
            read_on: raw.read_on,
            procedures: raw.procedures,
            source: raw.source,
        },
        groups,
        rules,
    })
}

/// A group's sets of conditions: those of its `any`, or the one it is.
fn parse_group(text: &str) -> serde_json::Result<Vec<RawConditions>> {
    if serde_json::from_str::<HasAny>(text)?.any.is_some() {
        Ok(serde_json::from_str::<RawAny>(text)?.any)
    } else {
        Ok(vec![serde_json::from_str(text)?])
    }
}

/// What serde says is wrong in a part (a slice) of the file's text, with the
/// line counted from the file's start.
fn fault_with_line(text: &str, part: &str, e: &serde_json::Error) -> String {
    let start = (part.as_ptr() as usize).saturating_sub(text.as_ptr() as usize);
    let lines_before = text
        .get(..start)
        .map_or(0, |before| before.matches('\n').count());
    let fault = e.to_string();
    let place = format!(" at line {} column {}", e.line(), e.column());
    format!(
        "line {}: {}",
        lines_before + e.line(),
        fault.strip_suffix(&place).unwrap_or(&fault)
    )
}

/// The text, unless it is blank.
fn filled_text(text: String) -> Option<String> {
    (!text.trim().is_empty()).then_some(text)
}

/// A list a rule can use: an empty one would hold for no flight, or for all.
fn filled<T>(field: &str, list: Vec<T>) -> Result<Vec<T>, String> {
    if list.is_empty() {
        Err(format!("`{field}` is empty"))
    } else {
        Ok(list)
    }
}

/// The airports of a filter preset of the IDS, as the IDS names them.
fn preset_airports(preset: &str) -> Result<Vec<String>, String> {
    let found = TRACON_PRESETS.iter().find(|known| known.name == preset);
    let found = found.ok_or_else(|| format!("there is no preset `{preset}`"))?;
    Ok(found.codes.iter().map(|code| ids_ident(code)).collect())
}

/// Where the names and references of one file's rules are looked up. Each
/// fault is the text of a [`Problem`], without what came of it.
struct Lookup<'a> {
    ids: &'a ConfigIDS,
    documents: &'a IdsDocuments,
    /// Every file's `procedures`, by the file's name.
    procedures: &'a HashMap<String, Vec<String>>,
    /// The file's own name.
    file: &'a str,
}

impl Lookup<'_> {
    /// The rule, and its faults that don't keep it from working: a confirmation
    /// that isn't one, a `short`, `suggest` or `fallback` that can't be used.
    fn rule(
        &self,
        raw: RawRule,
        is_owner: bool,
        groups: &HashMap<String, Result<Group, String>>,
    ) -> Result<(Rule, Vec<String>), String> {
        let mut raw_conditions = raw.applies;
        let group = raw_conditions.group.take();
        let mut applies = self.conditions(raw_conditions)?;
        if let Some(name) = group {
            match groups.get(&name) {
                Some(Ok(group)) => applies.push(Condition::Group(group.clone())),
                Some(Err(_)) => return Err(format!("its group `{name}` has a fault")),
                None => return Err(format!("the file has no group `{name}`")),
            }
        }

        let effect = match (raw.requires, raw.expect, raw.allows, raw.cruise) {
            (Some(requires), None, None, None) => Effect::Requires(self.requirement(requires)?),
            (None, Some(expect), None, None) => Effect::Expects(self.expectation(expect)?),
            (None, None, Some(allows), None) => Effect::AllowsRoute(allows.route.at),
            (None, None, None, Some(cruise)) if cruise.named_ft().is_empty() => {
                return Err("`one_of_ft` is empty".into());
            }
            (None, None, None, Some(cruise)) => Effect::Cruise(cruise),
            _ => {
                return Err(
                    "it needs exactly one of `requires`, `expect`, `allows` and `cruise`".into(),
                );
            }
        };
        let fits = match &effect {
            Effect::Requires(_) => raw.level != Level::Info,
            Effect::Expects(_) | Effect::AllowsRoute(_) => raw.level == Level::Info,
            Effect::Cruise(_) => matches!(raw.level, Level::Required | Level::Advised),
        };
        if !fits {
            return Err(
                "the level does not fit: `info` goes with `expect` and `allows`, the others with `requires`, `required` and `advised` with `cruise` too"
                    .into(),
            );
        }

        let section = raw.section.and_then(filled_text);
        let page = match raw.page {
            None | Some(0) => None,
            Some(page) => {
                Some(u32::try_from(page).map_err(|_| format!("there is no page {page}"))?)
            }
        };
        if !is_owner && (section.is_none() || page.is_none()) {
            return Err("a rule of an SOP or LOA needs its `section` and `page`".into());
        }

        let mut faults = Vec::new();
        let status = match raw.status {
            RawStatus::Draft => Status::Draft,
            RawStatus::Confirmed => {
                confirmation(raw.confirmed.unwrap_or_default()).unwrap_or_else(|| {
                    let fault =
                        "confirmed without `by`, `on` (a date) and `story`; it counts as a draft";
                    faults.push(fault.to_string());
                    Status::Draft
                })
            }
        };
        let short = short(raw.short, &effect).unwrap_or_else(|fault| {
            faults.push(fault);
            None
        });
        let mut usable = |names: Result<Vec<Name>, String>| {
            names
                .map_err(|fault| faults.push(format!("{fault}; it is dropped")))
                .ok()
        };
        let suggest = raw
            .suggest
            .and_then(|names| usable(self.offered("suggest", names, &effect)));
        let fallback = raw.fallback.into_iter();
        let fallback = fallback
            .filter_map(|names| usable(self.fallback(names, &effect, names_arrival(&applies))))
            .collect();
        let rule = Rule {
            id: raw.id,
            file: self.file.to_string(),
            applies,
            effect,
            level: raw.level,
            reason: raw.reason,
            short,
            suggest,
            fallback,
            section,
            page,
            status,
        };
        Ok((rule, faults))
    }

    fn group(&self, name: String, sets: Vec<RawConditions>) -> Result<Group, String> {
        let any = sets
            .into_iter()
            .map(|set| self.conditions(set))
            .collect::<Result<_, _>>()?;
        Ok(Group {
            name,
            any: filled("any", any)?,
        })
    }

    /// The conditions, but for `group`.
    fn conditions(&self, raw: RawConditions) -> Result<Vec<Condition>, String> {
        // each field by name: a new one can't be forgotten here
        let RawConditions {
            departure,
            departure_not,
            arrival,
            arrival_not,
            first_names_in,
            first_fixes_not_in,
            last_names_in,
            engine,
            types,
            types_not,
            tas_over,
            tas_max,
            filed_at_or_above_ft,
            filed_at_or_below_ft,
            group: _,
            rnav,
            sid,
            flow,
        } = raw;
        [
            departure.map(|list| Ok(Condition::Departure(self.airports("departure", list)?))),
            departure_not.map(|list| {
                Ok(Condition::DepartureNot(
                    self.airports("departure_not", list)?,
                ))
            }),
            arrival.map(|list| Ok(Condition::Arrival(self.airports("arrival", list)?))),
            arrival_not.map(|list| Ok(Condition::ArrivalNot(self.airports("arrival_not", list)?))),
            first_names_in
                .map(|list| Ok(Condition::FirstNamesIn(self.names("first_names_in", list)?))),
            first_fixes_not_in.map(|list| {
                Ok(Condition::FirstFixesNotIn(
                    self.fixes("first_fixes_not_in", list)?,
                ))
            }),
            last_names_in
                .map(|list| Ok(Condition::LastNamesIn(self.names("last_names_in", list)?))),
            engine.map(|list| Ok(Condition::Engine(filled("engine", list)?))),
            types.map(|list| Ok(Condition::Type(filled("type", list)?))),
            types_not.map(|list| Ok(Condition::TypeNot(filled("type_not", list)?))),
            tas_over.map(|knots| Ok(Condition::TasOver(knots))),
            tas_max.map(|knots| Ok(Condition::TasMax(knots))),
            filed_at_or_above_ft.map(|feet| Ok(Condition::FiledAtOrAboveFt(feet))),
            filed_at_or_below_ft.map(|feet| Ok(Condition::FiledAtOrBelowFt(feet))),
            rnav.map(|rnav| Ok(Condition::Rnav(rnav))),
            sid.map(|sid| Ok(Condition::Sid(sid))),
            flow.map(|flow| match (flow.dep_runway, flow.arr_runway) {
                (Some(list), None) => Ok(Condition::DepRunway(filled("dep_runway", list)?)),
                (None, Some(list)) => Ok(Condition::ArrRunway(filled("arr_runway", list)?)),
                _ => Err("`flow` needs exactly one of `dep_runway` and `arr_runway`".to_string()),
            }),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    fn requirement(&self, raw: RawRequires) -> Result<Requirement, String> {
        match (raw.route, raw.altitude) {
            (Some(route), None) => {
                let mut one_of = Vec::new();
                for entry in filled("one_of", route.one_of)? {
                    match entry {
                        Entry::Own(names) => one_of.push(self.sequence("one_of", names)?),
                        Entry::Ref(reference) => one_of.extend(
                            self.reference(reference)?
                                .into_iter()
                                .map(|name| vec![name]),
                        ),
                    }
                }
                Ok(Requirement::Route {
                    at: route.at,
                    one_of,
                })
            }
            (None, Some(RawAltitude { min_ft, max_ft })) => match (min_ft, max_ft) {
                (None, None) => Err("`altitude` needs `min_ft` or `max_ft`".into()),
                (Some(min), Some(max)) if min > max => {
                    Err("`altitude` has `min_ft` above `max_ft`".into())
                }
                _ => Ok(Requirement::Altitude { min_ft, max_ft }),
            },
            _ => Err("`requires` needs exactly one of `route` and `altitude`".into()),
        }
    }

    /// The names of a `suggest` or a `fallback`, which must meet the rule they are in.
    fn offered(
        &self,
        field: &str,
        names: Vec<String>,
        effect: &Effect,
    ) -> Result<Vec<Name>, String> {
        let Effect::Requires(requirement) = effect else {
            return Err(format!("`{field}` goes with `requires` only"));
        };
        let names = self
            .sequence(field, names)
            .map_err(|fault| format!("`{field}`: {fault}"))?;
        if is_met_by(requirement, &names) {
            Ok(names)
        } else {
            Err(format!("`{field}` does not meet the rule"))
        }
    }

    fn fallback(
        &self,
        names: Vec<String>,
        effect: &Effect,
        names_arrival: bool,
    ) -> Result<Vec<Name>, String> {
        let names = self.offered("fallback", names, effect)?;
        match effect {
            Effect::Requires(Requirement::Route { at, .. })
                if matches!(at, At::Start | At::End) || *at == At::Anywhere && names_arrival =>
            {
                Ok(names)
            }
            _ => Err(
                "`fallback` goes with a route at the `start` or the `end`, or `anywhere` with an `arrival`"
                    .into(),
            ),
        }
    }

    fn expectation(&self, raw: RawExpect) -> Result<Expectation, String> {
        let expectation = Expectation {
            altitude_ft: raw.altitude_ft,
            speed: raw.speed.and_then(filled_text),
            place: raw.place.and_then(filled_text),
            instead_of: raw.instead_of.and_then(filled_text),
            direct: raw.direct.map(|name| self.name(name)).transpose()?,
            sid: raw.sid.map(|name| self.procedure(name)).transpose()?,
        };
        let nothing = Expectation {
            altitude_ft: None,
            speed: None,
            place: None,
            instead_of: None,
            direct: None,
            sid: None,
        };
        if expectation == nothing {
            return Err("`expect` says nothing".into());
        }
        Ok(expectation)
    }

    fn airports(&self, field: &str, list: AirportList) -> Result<Vec<String>, String> {
        let mut airports = Vec::new();
        for entry in list_entries(list) {
            match entry {
                Entry::Own(airport) => airports.push(airport),
                Entry::Ref(AirportRef {
                    preset: Some(preset),
                    center: None,
                }) => airports.extend(preset_airports(&preset)?),
                Entry::Ref(AirportRef {
                    preset: None,
                    center: Some(center),
                }) if center == EXTERNAL_KEY => airports.extend(self.center_airports()?),
                Entry::Ref(_) => {
                    return Err(format!(
                        "a reference in `{field}` needs a `preset`, or the `center` {EXTERNAL_KEY}"
                    ));
                }
            }
        }
        filled(field, airports)
    }

    /// ZDV's airports, each once.
    fn center_airports(&self) -> Result<Vec<String>, String> {
        let documented = self.documents.0.keys();
        let documented = documented.filter(|key| *key != EXTERNAL_KEY).cloned();
        let presets = [preset_airports("D01")?, preset_airports("COS")?].concat();
        Ok(documented.chain(presets).unique().collect())
    }

    fn names(&self, field: &str, list: NameList) -> Result<Vec<Name>, String> {
        let mut names = Vec::new();
        for entry in list_entries(list) {
            match entry {
                Entry::Own(name) => names.push(self.name(name)?),
                Entry::Ref(reference) => names.extend(self.reference(reference)?),
            }
        }
        filled(field, names)
    }

    /// The names of a list in which a SID or STAR would say nothing.
    fn fixes(&self, field: &str, list: NameList) -> Result<Vec<Name>, String> {
        let names = self.names(field, list)?;
        match names.iter().find(|name| matches!(name, Name::Procedure(_))) {
            Some(procedure) => Err(format!("`{field}` has `{procedure}`; it is for fixes only")),
            None => Ok(names),
        }
    }

    /// A name of an `expect`'s `sid`.
    fn procedure(&self, name: String) -> Result<Name, String> {
        match self.name(name)? {
            Name::Exact(fix) => Err(format!("`sid` has `{fix}`; it is for a `NAME#` only")),
            procedure => Ok(procedure),
        }
    }

    /// The names of a sequence a rule writes out.
    fn sequence(&self, field: &str, names: Vec<String>) -> Result<Vec<Name>, String> {
        let names = filled(field, names)?;
        if names == [DIRECT] {
            return Ok(vec![Name::Exact(DIRECT.to_string())]);
        }
        names.into_iter().map(|name| self.name(name)).collect()
    }

    /// A name a rule writes out. A `NAME#` must be a known SID or STAR.
    fn name(&self, name: String) -> Result<Name, String> {
        if name == DIRECT {
            return Err("`DCT` is no name; alone in a sequence it is a direct flight".into());
        }
        let Some(procedure) = name.strip_suffix('#') else {
            return Ok(Name::Exact(name));
        };
        let in_ids = self
            .ids
            .0
            .values()
            .filter_map(split_procedure)
            .any(|airport| {
                airport.dep_corridors.contains_key(procedure)
                    || airport
                        .arr_gates
                        .values()
                        .any(|gate| gate.stars.iter().any(|star| star == procedure))
            });
        let mut listed = self.procedures.values().flatten();
        if in_ids || listed.any(|listed| listed == procedure) {
            Ok(Name::Procedure(procedure.to_string()))
        } else {
            Err(format!(
                "`{name}` is no SID or STAR of ids.json or of a file's `procedures`"
            ))
        }
    }

    /// The names a reference finds; at least one.
    fn reference(&self, reference: NameRef) -> Result<Vec<Name>, String> {
        let (from, names) = match reference {
            NameRef {
                procedures_of: Some(file),
                ids: None,
                direction: None,
                gate: None,
                take: None,
            } => {
                let names = self.procedures.get(&file).cloned().unwrap_or_default();
                let names = names.into_iter().map(Name::Procedure).collect();
                (format!("`procedures_of` `{file}`"), names)
            }
            NameRef {
                procedures_of: None,
                ids: Some(ids),
                direction,
                gate,
                take: Some(take),
            } => {
                let names = self.ids_names(&ids, direction.as_deref(), gate.as_deref(), take)?;
                let filters = [("direction", direction), ("gate", gate)]
                    .into_iter()
                    .filter_map(|(field, value)| Some(format!(", {field} `{}`", value?)))
                    .join("");
                (format!("`ids` `{ids}`{filters}"), names)
            }
            _ => {
                return Err(
                    "a reference needs `ids` and `take`, or `procedures_of` and nothing else"
                        .into(),
                );
            }
        };
        if names.is_empty() {
            return Err(format!("the reference {from} finds no name"));
        }
        Ok(names)
    }

    /// The names of a reference into `ids.json`, sorted by its entries' names.
    fn ids_names(
        &self,
        ids: &str,
        direction: Option<&str>,
        gate: Option<&str>,
        take: Take,
    ) -> Result<Vec<Name>, String> {
        let (icao, map) = ids.split_once('.').unwrap_or((ids, ""));
        let Some(airport) = self.ids.0.get(icao).and_then(split_procedure) else {
            return Err(format!(
                "the reference `ids` `{ids}` names no airport with corridors and gates in ids.json"
            ));
        };
        match (map, take) {
            ("depCorridors", Take::Gates | Take::Sids) => {
                let corridors = airport
                    .dep_corridors
                    .iter()
                    .filter(|(name, corridor)| {
                        direction.is_none_or(|direction| direction == corridor.direction)
                            && gate.is_none_or(|gate| gate == *name)
                    })
                    .sorted_by_key(|(name, _)| *name);
                Ok(match take {
                    Take::Sids => corridors
                        .map(|(name, _)| Name::Procedure(name.clone()))
                        .collect(),
                    _ => corridors
                        .flat_map(|(_, corridor)| corridor.gates.iter().cloned().map(Name::Exact))
                        .collect(),
                })
            }
            ("arrGates", Take::Stars) if direction.is_none() => Ok(airport
                .arr_gates
                .iter()
                .filter(|(name, _)| gate.is_none_or(|gate| gate == *name))
                .sorted_by_key(|(name, _)| *name)
                .flat_map(|(_, info)| info.stars.iter().cloned().map(Name::Procedure))
                .collect()),
            _ => Err(format!(
                "the reference `ids` `{ids}` does not fit: `depCorridors` has `gates` and `sids`, `arrGates` has `stars` and no `direction`"
            )),
        }
    }
}

/// A rule's `short`, if it can be used.
fn short(short: Option<String>, effect: &Effect) -> Result<Option<String>, String> {
    let short = short.and_then(filled_text);
    let is_requirement = matches!(effect, Effect::Requires(_));
    match short.as_ref().map(|short| short.chars().count()) {
        Some(_) if !is_requirement => {
            Err("`short` goes with `requires` only; it is dropped".to_string())
        }
        Some(length) if length > SHORT_LENGTH => Err(format!(
            "`short` has {length} characters, more than {SHORT_LENGTH}; the `reason` stands in"
        )),
        None if is_requirement => Err("it has no `short`; the `reason` stands in".to_string()),
        _ => Ok(short),
    }
}

/// The confirmation, if all of it is there.
fn confirmation(raw: RawConfirmed) -> Option<Status> {
    Some(Status::Confirmed {
        by: raw.by.and_then(filled_text)?,
        on: raw.on?.parse().ok()?,
        story: raw.story.and_then(filled_text)?,
    })
}

/// A list's entries; a single reference is a list of one.
fn list_entries<R>(list: ListOf<R>) -> Vec<Entry<String, R>> {
    match list {
        Entry::Own(entries) => entries,
        Entry::Ref(reference) => vec![Entry::Ref(reference)],
    }
}

/// An airport's corridors and gates, if it has them.
fn split_procedure(airport: &AirportProcedure) -> Option<&SplitProcedure> {
    match airport {
        AirportProcedure::Split(procedure) => Some(procedure),
        AirportProcedure::Combined(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids_documents::DEFAULT_IDS_DOCUMENTS_FILE_NAME;
    use serde_json::{Value, json};
    use std::collections::BTreeSet;

    fn ids() -> ConfigIDS {
        ConfigIDS::load_from_disk(Path::new("../ids.json")).unwrap()
    }

    fn documents() -> IdsDocuments {
        let path = Path::new("..").join(DEFAULT_IDS_DOCUMENTS_FILE_NAME);
        IdsDocuments::load_from_disk(&path).unwrap().unwrap()
    }

    fn load(files: &[(String, String)]) -> RouteRules {
        RouteRules::load(files, &ids(), &documents())
    }

    fn shipped_files() -> Vec<(String, String)> {
        let (files, problems) = read_rule_files(&Path::new("..").join(DEFAULT_IDS_ROUTES_DIR_NAME));
        assert_eq!(problems, []);
        files
    }

    fn shipped_rule(id: &str) -> Rule {
        load(&shipped_files())
            .rules
            .into_iter()
            .find(|rule| rule.id == id)
            .unwrap_or_else(|| panic!("no rule {id}"))
    }

    /// The object with these fields set; null takes one out.
    fn changed(mut object: Value, changes: Value) -> Value {
        for (field, value) in changes.as_object().unwrap() {
            if value.is_null() {
                object.as_object_mut().unwrap().remove(field);
            } else {
                object[field] = value.clone();
            }
        }
        object
    }

    /// A rule that loads, with these changes.
    fn rule(id: &str, changes: Value) -> Value {
        let good = json!({
            "id": id,
            "applies": {"departure": ["KDEN"]},
            "requires": {"route": {"at": "start", "one_of": [["CYS"]]}},
            "level": "required",
            "reason": "A test rule.",
            "section": "1-1",
            "page": 1,
            "status": "draft",
        });
        let mut rule = changed(good, changes.clone());
        if rule.get("requires").is_some() && changes.get("short").is_none() {
            rule["short"] = json!("CYS first");
        }
        rule
    }

    /// A file that loads, with these rules and changes.
    fn file(name: &str, rules: &[Value], changes: Value) -> (String, String) {
        let good = json!({
            "document": "DEN ATCT",
            "kind": "SOP",
            "effective": "2026-01-01",
            "read_on": "2026-01-02",
            "rules": rules,
        });
        (name.to_string(), changed(good, changes).to_string())
    }

    /// A good file that must load beside a broken one.
    fn good_file() -> (String, String) {
        file("good", &[rule("good/1", json!({}))], json!({}))
    }

    fn rule_ids(loaded: &RouteRules) -> Vec<&str> {
        loaded.rules.iter().map(|rule| rule.id.as_str()).collect()
    }

    fn file_names(loaded: &RouteRules) -> Vec<&str> {
        loaded.files.iter().map(|file| file.name.as_str()).collect()
    }

    /// The only problem is this one: its file, its rule and a part of its text.
    #[track_caller]
    fn assert_problem(loaded: &RouteRules, file: &str, rule: Option<&str>, what: &str) {
        let [problem] = loaded.problems.as_slice() else {
            panic!("not one problem ({what}): {:#?}", loaded.problems);
        };
        assert_eq!(problem.file, file, "{problem}");
        assert_eq!(problem.rule.as_deref(), rule, "{problem}");
        assert!(problem.what.contains(what), "{problem}\nhas no: {what}");
    }

    /// The rule `bad/1` with these changes is left out with this problem; the
    /// rule beside it and the other file load.
    #[track_caller]
    fn assert_rule_left_out(changes: Value, what: &str) {
        let bad = file(
            "bad",
            &[rule("bad/1", changes), rule("bad/2", json!({}))],
            json!({}),
        );
        let loaded = load(&[bad, good_file()]);
        assert_problem(&loaded, "bad", Some("bad/1"), what);
        assert!(loaded.problems[0].what.ends_with("the rule is left out"));
        assert_eq!(rule_ids(&loaded), ["bad/2", "good/1"]);
    }

    fn exact(names: &[&str]) -> Vec<Name> {
        names
            .iter()
            .map(|name| Name::Exact(name.to_string()))
            .collect()
    }

    fn procedures(names: &[&str]) -> Vec<Name> {
        names
            .iter()
            .map(|name| Name::Procedure(name.to_string()))
            .collect()
    }

    /// The shipped rule requires one of these at the route's start.
    #[track_caller]
    fn assert_start(id: &str, one_of: Vec<Vec<Name>>) {
        let rule = shipped_rule(id);
        let start = Effect::Requires(Requirement::Route {
            at: At::Start,
            one_of,
        });
        assert_eq!(rule.effect, start, "{}, rule {id}", rule.file);
    }

    /// Each name as a sequence of its own.
    fn alone(names: Vec<Name>) -> Vec<Vec<Name>> {
        names.into_iter().map(|name| vec![name]).collect()
    }

    fn texts(list: &[&str]) -> Vec<String> {
        list.iter().map(|text| text.to_string()).collect()
    }

    #[test]
    fn the_shipped_files_load_without_a_problem() {
        let loaded = load(&shipped_files());
        let problems = loaded.problems.iter().join("\n");
        assert!(problems.is_empty(), "problems in ids_routes:\n{problems}");
        assert_eq!(
            file_names(&loaded),
            [
                "apa-atct",
                "ase-atct-tracab",
                "ase-zdv",
                "bjc-atct",
                "cfo-atct",
                "cos-d01",
                "cos-zdv",
                "cpr-atct-tracon",
                "cys-d01",
                "d01-tracon",
                "d01-zdv",
                "den-atct",
                "ege-fct",
                "fnl-atct",
                "gjt-d01",
                "gjt-fct",
                "pub-atct",
                "pub-d01",
                "satellite-d01",
                "zab-zdv",
                "zdv-preferred-routes",
                "zkc-zdv",
                "zla-zdv",
                "zlc-zdv",
                "zmp-zdv",
            ]
        );
        assert_eq!(loaded.rules.len(), 134);
        let ids: BTreeSet<&str> = rule_ids(&loaded).into_iter().collect();
        assert_eq!(ids.len(), 134);
        let documents = documents();
        for file in &loaded.files {
            assert_eq!(
                has_title(&documents, &file.document),
                file.kind != DocumentKind::Owner,
                "{}",
                file.document
            );
        }
    }

    #[test]
    fn the_shipped_references_find_their_names() {
        // `ids` corridors: gates and SIDs, by the entries' names
        let west = shipped_rule("den-atct/2-1-2-a-1/west");
        assert!(
            west.applies.contains(&Condition::FirstNamesIn(exact(&[
                "BAYLR", "BOBBA", "DVC", "HBU", "MTJ", "CONNR", "DBL", "COORZ", "OAL", "TRUEL",
                "VOAXA", "ZIMMR", "EKR", "RLG",
            ]))),
            "{:?}",
            west.applies
        );
        // the gates of the other three directions, north, east and south
        assert!(
            west.applies.contains(&Condition::FirstFixesNotIn(exact(&[
                "CHUWY", "HANKI", "BFF", "DDRTH", "LAR", "MBW", "NATTI", "HHOTH", "RAP", "GLL",
                "XXWNG", "CYS", "EEONS", "HCT", "AKO", "ASHBY", "EMMYS", "MCK", "BELKE", "EPKEE",
                "GCK", "WEEDS", "EXTAN", "GLD", "TXC", "CABET", "LUFSE", "V389", "COS", "PUB",
                "SABTH", "SLEEK", "SMMUR", "ALS", "SUDDZ",
            ]))),
            "{:?}",
            west.applies
        );
        assert_start(
            &west.id,
            alone(procedures(&["BAYLR", "CONNR", "COORZ", "ZIMMR"])),
        );
        // `procedures_of` its own file, between the SIDs of ids.json, three directions
        // of them and four by name, and names written out
        let mut departures = procedures(&[
            "BAYLR", "CONNR", "COORZ", "ZIMMR", "CHUWY", "DDRTH", "HHOTH", "XXWNG", "EEONS",
            "EMMYS", "EPKEE", "EXTAN", "SMMUR", "SUDDZ", "SABTH", "SLEEK",
        ]);
        let without_rnav = procedures(&["PIKES", "PLAIN", "ROCKI", "YELLO"]);
        departures.extend(without_rnav.clone());
        departures.extend(exact(&["CYS", "RAP", "PUB"]));
        assert_start("d01-zdv/6-c-1/group-a", alone(departures));
        // `procedures_of` another file
        let mut hybrid = without_rnav;
        hybrid.extend(exact(&["CYS", "RAP", "PUB", "RLG"]));
        assert_start("den-atct/2-1-2-a-2/props", alone(hybrid));
        // `preset`, as ICAO codes
        let inside = shipped_rule("den-atct/2-1-2-b");
        let d01 = [
            "KDEN", "KAPA", "KBJC", "KBKF", "KCFO", "KFNL", "KGXY", "KBDU", "KLMO", "KEIK",
        ];
        assert_eq!(
            inside.applies,
            [
                Condition::Departure(texts(&["KDEN"])),
                Condition::Arrival(texts(&d01)),
            ]
        );
        assert_eq!(inside.effect, Effect::AllowsRoute(At::Start));
        // `center`: the airports with documents, and those of two presets
        let to_provo = shipped_rule("zlc-zdv/table-2/kpvu-rnav");
        let Some(Condition::Departure(airports)) = to_provo.applies.first() else {
            panic!("{:?}", to_provo.applies);
        };
        assert_eq!(
            airports.iter().sorted().join(" "),
            "KAFF KAPA KASE KBDU KBJC KBKF KCFO KCOS KCPR KCYS KDEN KEGE KEIK KFCS KFLY KFMN KFNL \
             KGJT KGUR KGXY KLMO KPUB KRAP KRCA"
        );
        // names written out, and a whole route
        let aspen = shipped_rule("zdv-preferred-routes/kden-kase");
        assert_eq!(
            aspen.effect,
            Effect::Requires(Requirement::Route {
                at: At::Whole,
                one_of: vec![vec![
                    Name::Procedure("CONNR".to_string()),
                    Name::Exact("CONNR".to_string()),
                    Name::Exact("MMARY".to_string()),
                    Name::Procedure("MMARY".to_string()),
                ]],
            })
        );
    }

    #[test]
    fn every_shipped_rule_is_confirmed_and_says_in_short_what_it_requires() {
        let loaded = load(&shipped_files());
        let mut suggested = Vec::new();
        for rule in &loaded.rules {
            assert_ne!(rule.status, Status::Draft, "{}", rule.id);
            let requires = matches!(rule.effect, Effect::Requires(_));
            assert_eq!(rule.short.is_some(), requires, "{}", rule.id);
            let length = rule.short.iter().flat_map(|short| short.chars()).count();
            assert!(length <= SHORT_LENGTH, "{}: {length}", rule.id);
            let route = rule.suggest.iter().map(|names| names.iter().join(" "));
            suggested.extend(route.map(|route| (rule.id.as_str(), route)));
        }
        let suggested: Vec<_> = { suggested.iter() }
            .map(|(id, r)| (*id, r.as_str()))
            .collect();
        assert_eq!(
            suggested,
            [
                ("cos-d01/2-a-a-1", "LUFSE V389 ADANE BRK"),
                ("cos-d01/2-a-a-2", "ADANE"),
                ("cos-d01/2-a-c-1/kpub", "CANYN# V389 DRAKE"),
                ("cos-d01/2-a-c-1/1v6", "V389 DRAKE"),
                ("cos-d01/2-b-a-1", "ADANE V389 LUFSE JEFEL FQF"),
                ("cos-d01/2-b-a-2", "DCT"),
                ("cos-d01/2-b-b-1", "ELLZA"),
                ("cos-d01/2-b-b-2", "ELLZA"),
                ("cos-d01/2-b-b-3", "DCT"),
                ("cos-d01/2-b-d-1/kpub", "PUB"),
                ("cos-d01/2-b-d-1/1v6", "PUB"),
                ("cys-d01/5-b-2", "DEN"),
                ("cys-d01/5-b-3", "DCT"),
                ("cys-d01/5-b-3-a", "CYS V81 BJC"),
                ("den-atct/app-2-table-5/kpub", "LUFSE V389 PUB"),
                (
                    "zdv-preferred-routes/kden-klas",
                    "CONNR# WERNR ZAKRY CHESZ TYEGR CHOWW#"
                ),
            ]
        );
    }

    #[test]
    fn a_short_or_suggested_route_with_a_fault_is_reported_and_the_rule_still_works() {
        let expect = json!({"requires": null, "expect": {"direct": "CYS"}, "level": "info"});
        let long = "a".repeat(SHORT_LENGTH + 1);
        let altitude = json!({"altitude": {"max_ft": 9000}});
        for (changes, what) in [
            (json!({"short": null}), "it has no `short`"),
            (json!({"short": " "}), "it has no `short`"),
            (json!({"short": long}), "`short` has 31 characters"),
            (
                changed(expect.clone(), json!({"short": "CYS"})),
                "`short` goes with `requires` only",
            ),
            (
                changed(expect, json!({"suggest": ["CYS"]})),
                "`suggest` goes with `requires` only",
            ),
            (json!({"suggest": []}), "`suggest` is empty"),
            (json!({"suggest": ["CYS", "YELOW#"]}), "`YELOW#` is no SID"),
            (json!({"suggest": ["CYS", "DCT"]}), "`DCT` is no name"),
            (json!({"suggest": ["DCT"]}), "does not meet the rule"),
            (json!({"suggest": ["LAR", "CYS"]}), "does not meet the rule"),
            (json!({"fallback": [[]]}), "`fallback` is empty"),
            (
                json!({"fallback": [["YELOW#", "CYS"]]}),
                "`YELOW#` is no SID",
            ),
            (
                json!({"fallback": [["LAR", "CYS"]]}),
                "`fallback` does not meet the rule",
            ),
            (
                json!({"requires": altitude, "suggest": ["CYS"]}),
                "does not meet the rule",
            ),
        ] {
            let loaded = load(&[file("bad", &[rule("bad/1", changes)], json!({}))]);
            assert_problem(&loaded, "bad", Some("bad/1"), what);
            assert_eq!(rule_ids(&loaded), ["bad/1"], "{what}");
            let rule = &loaded.rules[0];
            let requires = matches!(rule.effect, Effect::Requires(_));
            let is_kept = requires && !what.contains("`short`");
            assert_eq!(rule.short.is_some(), is_kept, "{what}");
            assert_eq!(rule.suggest, None, "{what}");
            assert_eq!(rule.fallback, Vec::<Vec<Name>>::new(), "{what}");
        }
        // one list with a fault leaves the others
        let some = json!({"fallback": [["LAR"], ["CYS"], ["CYS", "LAR"]]});
        let loaded = load(&[file("bad", &[rule("bad/1", some)], json!({}))]);
        assert_eq!(loaded.problems.len(), 1);
        assert_eq!(loaded.rules[0].fallback.len(), 2);
        // a whole route has `suggest`
        let whole = json!({
            "requires": {"route": {"at": "whole", "one_of": [["CYS"]]}},
            "fallback": [["CYS"]],
        });
        let loaded = load(&[file("bad", &[rule("bad/1", whole)], json!({}))]);
        assert_problem(
            &loaded,
            "bad",
            Some("bad/1"),
            "or `anywhere` with an `arrival`",
        );
        assert_eq!(rule_ids(&loaded), ["bad/1"]);
        // and the way out of an area is one of its gates
        let anywhere = |applies: Value| {
            let changes = json!({
                "applies": applies,
                "requires": {"route": {"at": "anywhere", "one_of": [["CYS"]]}},
                "fallback": [["CYS"]],
            });
            load(&[file("bad", &[rule("bad/1", changes)], json!({}))])
        };
        let loaded = anywhere(json!({"departure": ["KDEN"]}));
        let what = "or `anywhere` with an `arrival`";
        assert_problem(&loaded, "bad", Some("bad/1"), what);
        let loaded = anywhere(json!({"arrival": ["KLAX"]}));
        assert_eq!(loaded.problems, []);
        assert_eq!(loaded.rules[0].fallback, [exact(&["CYS"])]);
        let good = json!({"short": "é".repeat(SHORT_LENGTH), "suggest": ["CYS", "LAR", "BAYLR#"]});
        let loaded = load(&[file("bad", &[rule("bad/1", good)], json!({}))]);
        assert_eq!(loaded.problems, []);
        assert_eq!(loaded.rules[0].suggest.as_ref().unwrap().len(), 3);
    }

    /// Denver's own rules and those of the centers leave these arrivals from KDEN out.
    #[test]
    fn the_shipped_requirements_for_kpub_and_the_cos_airports_are_their_own() {
        let loaded = load(&shipped_files());
        let requirements: Vec<&Rule> = loaded
            .rules
            .iter()
            .filter(|rule| matches!(rule.effect, Effect::Requires(_)))
            .collect();
        assert_eq!(requirements.len(), 92);
        let for_arrival = |icao: &String| -> Vec<&str> {
            let is_for = |rule: &&&Rule| {
                rule.applies.iter().all(|condition| match condition {
                    Condition::Departure(airports) => airports.contains(&"KDEN".to_string()),
                    Condition::Arrival(airports) => airports.contains(icao),
                    Condition::ArrivalNot(airports) => !airports.contains(icao),
                    _ => true,
                })
            };
            let rules = requirements.iter().filter(is_for);
            rules.map(|rule| rule.id.as_str()).collect()
        };
        assert_eq!(
            for_arrival(&"KPUB".to_string()),
            ["den-atct/app-2-table-5/kpub"]
        );
        for icao in texts(&["KCOS", "KAFF", "KFCS", "KFLY"]) {
            assert_eq!(
                for_arrival(&icao),
                ["cos-d01/2-a-a-1", "cos-d01/2-a-a-2"],
                "{icao}"
            );
        }
    }

    /// The filed altitude tells which flights a rule is for. What it should be is in
    /// the `cruise` of a rule of its own, which leaves the route alone.
    #[test]
    fn no_shipped_rule_requires_an_altitude() {
        for rule in load(&shipped_files()).rules {
            let requires_altitude =
                matches!(rule.effect, Effect::Requires(Requirement::Altitude { .. }));
            assert!(!requires_altitude, "{}", rule.id);
        }
    }

    /// LUFSE is a fix; no SID has its name.
    #[test]
    fn no_shipped_rule_knows_a_lufse_departure() {
        let lufse = format!("{:?}", Name::Procedure("LUFSE".to_string()));
        for rule in load(&shipped_files()).rules {
            assert!(!format!("{rule:?}").contains(&lufse), "{}", rule.id);
        }
    }

    #[test]
    fn every_field_of_a_file_and_a_rule_is_read() {
        let about = json!({
            "document": "In no document",
            "kind": "OWNER",
            "revision": "7110.1A",
            "procedures": ["DEN"],
            "groups": {
                "slow": {"engine": ["piston"], "tas_max": 210},
                "either": {"any": [{"type": ["SF50"]}, {"first_names_in": ["DEN#"]}]},
            },
            "source": {"statement": "So.", "by": "owner", "on": "2026-01-03", "where": "there"},
        });
        let all = json!({
            "applies": {
                "departure": ["KDEN"],
                "departure_not": [{"preset": "PUB"}],
                "arrival": {"preset": "CYS"},
                "arrival_not": ["KCOS", {"preset": "GJT"}],
                "first_names_in": ["CYS", {"ids": "KDEN.depCorridors", "gate": "BAYLR", "take": "sids"}],
                "first_fixes_not_in": ["LAR", {"ids": "KDEN.depCorridors", "gate": "CONNR", "take": "gates"}],
                "last_names_in": {"ids": "KDEN.arrGates", "gate": "NW", "take": "stars"},
                "engine": ["jet", "turboprop"],
                "type": ["B738"],
                "type_not": ["SF50"],
                "tas_over": 200,
                "tas_max": 300,
                "filed_at_or_above_ft": 24000,
                "filed_at_or_below_ft": 38000,
                "group": "either",
                "rnav": true,
                "sid": false,
                "flow": {"dep_runway": ["8", "25"]},
            },
            "requires": {"altitude": {"min_ft": 17000, "max_ft": 23000}},
            "level": "advised",
            "status": "confirmed",
            "confirmed": {"by": "owner", "on": "2026-01-04", "story": "work#1"},
        });
        let expect = json!({
            "applies": {"group": "slow", "flow": {"arr_runway": ["7"]}},
            "requires": null,
            "expect": {
                "altitude_ft": 9000, "speed": "210 kt", "where": "at CYS",
                "instead_of": "climb via SID", "direct": "CYS", "sid": "DEN#",
            },
            "level": "info",
            "section": null,
            "page": null,
        });
        let allows = json!({
            "applies": {},
            "requires": null,
            "allows": {"route": {"at": "end"}},
            "level": "info",
            "section": "",
            "page": 0,
        });
        let rules = [
            rule("own/1", all),
            rule("own/2", expect),
            rule("own/3", allows),
        ];
        let loaded = load(&[file("own", &rules, about)]);
        assert_eq!(loaded.problems, []);
        let date = |text: &str| text.parse::<NaiveDate>().unwrap();
        assert_eq!(
            loaded.files,
            [RuleFile {
                name: "own".to_string(),
                document: "In no document".to_string(),
                kind: DocumentKind::Owner,
                revision: Some("7110.1A".to_string()),
                effective: date("2026-01-01"),
                read_on: date("2026-01-02"),
                procedures: texts(&["DEN"]),
                source: Some(Source {
                    statement: "So.".to_string(),
                    by: "owner".to_string(),
                    on: date("2026-01-03"),
                    place: "there".to_string(),
                }),
            }]
        );
        let either = Group {
            name: "either".to_string(),
            any: vec![
                vec![Condition::Type(texts(&["SF50"]))],
                vec![Condition::FirstNamesIn(procedures(&["DEN"]))],
            ],
        };
        let slow = Group {
            name: "slow".to_string(),
            any: vec![vec![
                Condition::Engine(vec![Engine::Piston]),
                Condition::TasMax(210),
            ]],
        };
        let blank = Rule {
            id: String::new(),
            file: "own".to_string(),
            applies: vec![],
            effect: Effect::AllowsRoute(At::End),
            level: Level::Info,
            reason: "A test rule.".to_string(),
            short: None,
            suggest: None,
            fallback: Vec::new(),
            section: None,
            page: None,
            status: Status::Draft,
        };
        assert_eq!(
            loaded.rules,
            [
                Rule {
                    id: "own/1".to_string(),
                    short: Some("CYS first".to_string()),
                    applies: vec![
                        Condition::Departure(texts(&["KDEN"])),
                        // PUB and the airport without a K form
                        Condition::DepartureNot(texts(&["KPUB", "1V6"])),
                        Condition::Arrival(texts(&["KCYS"])),
                        Condition::ArrivalNot(texts(&["KCOS", "KGJT"])),
                        Condition::FirstNamesIn(vec![
                            Name::Exact("CYS".to_string()),
                            Name::Procedure("BAYLR".to_string()),
                        ]),
                        Condition::FirstFixesNotIn(exact(&["LAR", "CONNR", "DBL"])),
                        Condition::LastNamesIn(procedures(&["FLATI", "LONGZ", "RAMMS", "TOMSN"])),
                        Condition::Engine(vec![Engine::Jet, Engine::Turboprop]),
                        Condition::Type(texts(&["B738"])),
                        Condition::TypeNot(texts(&["SF50"])),
                        Condition::TasOver(200),
                        Condition::TasMax(300),
                        Condition::FiledAtOrAboveFt(24000),
                        Condition::FiledAtOrBelowFt(38000),
                        Condition::Rnav(true),
                        Condition::Sid(false),
                        Condition::DepRunway(texts(&["8", "25"])),
                        Condition::Group(either),
                    ],
                    effect: Effect::Requires(Requirement::Altitude {
                        min_ft: Some(17000),
                        max_ft: Some(23000),
                    }),
                    level: Level::Advised,
                    section: Some("1-1".to_string()),
                    page: Some(1),
                    status: Status::Confirmed {
                        by: "owner".to_string(),
                        on: date("2026-01-04"),
                        story: "work#1".to_string(),
                    },
                    ..blank.clone()
                },
                Rule {
                    id: "own/2".to_string(),
                    applies: vec![Condition::ArrRunway(texts(&["7"])), Condition::Group(slow)],
                    effect: Effect::Expects(Expectation {
                        altitude_ft: Some(9000),
                        speed: Some("210 kt".to_string()),
                        place: Some("at CYS".to_string()),
                        instead_of: Some("climb via SID".to_string()),
                        direct: Some(Name::Exact("CYS".to_string())),
                        sid: Some(Name::Procedure("DEN".to_string())),
                    }),
                    ..blank.clone()
                },
                Rule {
                    id: "own/3".to_string(),
                    ..blank
                },
            ]
        );
    }

    // Check 1: JSON and fields.

    #[test]
    fn a_file_that_cannot_be_read_is_left_out_and_the_others_load() {
        let good_rule = rule("bad/1", json!({}));
        let duplicate = good_rule
            .to_string()
            .replace(r#""page":1"#, r#""page":1,"page":2"#);
        for (text, rule_id, what) in [
            ("{".to_string(), None, "EOF"),
            (String::new(), None, "EOF"),
            ("[]".to_string(), None, "invalid"),
            (
                file("bad", &[], json!({"documnet": "DEN ATCT"})).1,
                None,
                "unknown field `documnet`",
            ),
            (
                file("bad", &[], json!({"kind": null})).1,
                None,
                "missing field `kind`",
            ),
            (
                file("bad", &[], json!({"procedures": ["DEN#"]})).1,
                None,
                "`procedures` has `DEN#`",
            ),
            (
                file("bad", &[], json!({"groups": {"A": {"engin": ["jet"]}}})).1,
                None,
                "group `A`, line 1: unknown field `engin`",
            ),
            (
                file("bad", &[], json!({"groups": {"A": {"group": "B"}}})).1,
                None,
                "group `A` has a `group`",
            ),
            (
                file("bad", &[], json!({"groups": {"A": {}}}))
                    .1
                    .replace(r#""A":{}"#, r#""A":{},"A":{}"#),
                None,
                "`A` is there twice",
            ),
            (
                file("bad", &[rule("bad/1", json!({"levle": "info"}))], json!({})).1,
                Some("bad/1"),
                "unknown field `levle`",
            ),
            (
                file(
                    "bad",
                    &[rule("bad/1", json!({"applies": {"arival": ["KASE"]}}))],
                    json!({}),
                )
                .1,
                Some("bad/1"),
                "unknown field `arival`",
            ),
            (
                file("bad", &[rule("bad/1", json!({"level": "must"}))], json!({})).1,
                Some("bad/1"),
                "unknown variant `must`",
            ),
            (
                file("bad", &[rule("bad/1", json!({"reason": null}))], json!({})).1,
                Some("bad/1"),
                "missing field `reason`",
            ),
            (
                file("bad", &[], json!({}))
                    .1
                    .replace("[]", &format!("[{duplicate}]")),
                Some("bad/1"),
                "duplicate field `page`",
            ),
            (
                file(
                    "bad",
                    &[good_rule, rule("bad/2", json!({"id": null}))],
                    json!({}),
                )
                .1,
                None,
                "rule number 2, line 1: missing field `id`",
            ),
        ] {
            let loaded = load(&[("bad".to_string(), text), good_file()]);
            assert_problem(&loaded, "bad", rule_id, what);
            assert!(loaded.problems[0].what.ends_with("the file is left out"));
            assert_eq!(file_names(&loaded), ["good"], "{what}");
            assert_eq!(rule_ids(&loaded), ["good/1"], "{what}");
        }
    }

    #[test]
    fn every_rule_that_cannot_be_read_is_named_with_its_line_in_the_file() {
        let mut rules = vec![rule("bad/1", json!({}))];
        for id in ["bad/2", "bad/3"] {
            rules.push(rule(id, json!({"applies": {"rnav": "yes"}})));
        }
        let (_, text) = file("bad", &rules, json!({}));
        let text = serde_json::to_string_pretty(&serde_json::from_str::<Value>(&text).unwrap());
        let text = text.unwrap();
        let lines: Vec<usize> = text
            .lines()
            .zip(1..)
            .filter_map(|(line, number)| line.contains("rnav").then_some(number))
            .collect();
        let loaded = load(&[("bad".to_string(), text)]);
        let problems: Vec<_> = loaded
            .problems
            .iter()
            .map(|problem| (problem.rule.as_deref().unwrap(), problem.what.as_str()))
            .collect();
        let what = |line| {
            format!(
                "line {line}: invalid type: string \"yes\", expected a boolean; the file is left out"
            )
        };
        assert_eq!(
            problems,
            [
                ("bad/2", what(lines[0]).as_str()),
                ("bad/3", what(lines[1]).as_str())
            ]
        );
    }

    // Check 2: the document.

    #[test]
    fn a_document_the_ids_does_not_list_is_reported_and_its_rules_load() {
        let unknown = file(
            "new",
            &[rule("new/1", json!({}))],
            json!({"document": "DEN TWR"}),
        );
        let loaded = load(&[unknown, good_file()]);
        assert_problem(
            &loaded,
            "new",
            None,
            "`DEN TWR` is not in ids_documents.json",
        );
        assert_eq!(rule_ids(&loaded), ["new/1", "good/1"]);
        // a neighbouring center's LOA is listed under ZDV
        let external = file("x", &[], json!({"document": "zmp-zdv", "kind": "LOA"}));
        assert_eq!(load(&[external]).problems, []);
    }

    // Check 3: ids.

    #[test]
    fn a_second_rule_with_an_id_is_left_out() {
        let first = rule("bad/1", json!({"reason": "The first."}));
        let bad = file("bad", &[first, rule("bad/1", json!({}))], json!({}));
        let loaded = load(&[bad.clone(), good_file()]);
        assert_problem(&loaded, "bad", Some("bad/1"), "a second rule with this id");
        assert_eq!(rule_ids(&loaded), ["bad/1", "good/1"]);
        assert_eq!(loaded.rules[0].reason, "The first.");

        // in another file
        let other = file("other", &[rule("good/1", json!({}))], json!({}));
        let loaded = load(&[good_file(), other]);
        assert_problem(&loaded, "other", Some("good/1"), "a second rule");
        assert_eq!(rule_ids(&loaded), ["good/1"]);
    }

    #[test]
    fn an_id_starts_with_its_file() {
        for id in ["good/1", "1", "bad", "bad/", "badly/1"] {
            let bad = file("bad", &[rule(id, json!({}))], json!({}));
            // another file's id is still free for that file
            let loaded = load(&[bad, good_file()]);
            assert_problem(&loaded, "bad", Some(id), "does not start with `bad/`");
            assert_eq!(rule_ids(&loaded), ["good/1"]);
        }
    }

    // Check 4: references and procedures.

    #[test]
    fn a_rule_with_a_reference_that_finds_nothing_is_left_out() {
        let first_names = |reference: Value| json!({"applies": {"first_names_in": reference}});
        let corridors = |field: &str, value: &str| {
            first_names(json!({"ids": "KDEN.depCorridors", "take": "gates", field: value}))
        };
        for (changes, what) in [
            (
                corridors("direction", "Wset"),
                "direction `Wset` finds no name",
            ),
            // a gate of the BAYLR entry, not an entry
            (corridors("gate", "BOBBA"), "gate `BOBBA` finds no name"),
            (
                first_names(json!({"ids": "KDEN.arrGates", "gate": "N", "take": "stars"})),
                "gate `N` finds no name",
            ),
            (corridors("ids", "KXYZ.depCorridors"), "names no airport"),
            // it has no corridors
            (corridors("ids", "KAPA.depCorridors"), "names no airport"),
            (corridors("ids", "KDEN"), "does not fit"),
            (corridors("take", "stars"), "does not fit"),
            (
                first_names(json!({"ids": "KDEN.arrGates", "direction": "West", "take": "stars"})),
                "does not fit",
            ),
            (
                first_names(json!({"ids": "KDEN.depCorridors"})),
                "needs `ids` and `take`",
            ),
            (corridors("procedures_of", "good"), "needs `ids` and `take`"),
            (first_names(json!({})), "needs `ids` and `take`"),
            // a file without `procedures`, and no file
            (
                first_names(json!([{"procedures_of": "good"}])),
                "`good` finds no name",
            ),
            (
                first_names(json!(["CYS", {"procedures_of": "d01-zvd"}])),
                "`d01-zvd` finds no name",
            ),
            (
                json!({"requires": {"route": {"at": "end", "one_of": [{"procedures_of": "x"}]}}}),
                "`x` finds no name",
            ),
            (
                json!({"applies": {"arrival": [{"preset": "D02"}]}}),
                "no preset `D02`",
            ),
            (
                json!({"applies": {"departure": [{"center": "ZLA"}]}}),
                "the `center` ZDV",
            ),
            (
                json!({"applies": {"departure": {"center": "ZDV", "preset": "D01"}}}),
                "the `center` ZDV",
            ),
        ] {
            assert_rule_left_out(changes, what);
        }
    }

    #[test]
    fn a_rule_with_an_unknown_procedure_is_left_out() {
        let what = "`YELOW#` is no SID or STAR";
        for changes in [
            json!({"requires": {"route": {"at": "start", "one_of": [["CYS"], ["CYS", "YELOW#"]]}}}),
            json!({"applies": {"first_names_in": ["CYS", "YELOW#"]}}),
            json!({"requires": null, "expect": {"direct": "YELOW#"}, "level": "info"}),
            json!({"requires": null, "expect": {"sid": "YELOW#"}, "level": "info"}),
        ] {
            assert_rule_left_out(changes, what);
        }
        // known from its own file or another one
        let first_name = |name: &str| json!({"applies": {"first_names_in": [name]}});
        let own = file(
            "own",
            &[
                rule("own/file", first_name("YELOW#")),
                rule("own/sid", first_name("BAYLR#")),
                rule("own/star", first_name("AALLE#")),
            ],
            json!({"procedures": ["YELOW"]}),
        );
        let other = file(
            "other",
            &[
                rule("other/file", first_name("YELOW#")),
                rule("other/none", first_name("YELLW#")),
            ],
            json!({}),
        );
        let loaded = load(&[own, other]);
        assert_problem(&loaded, "other", Some("other/none"), "`YELLW#` is no SID");
        assert_eq!(
            rule_ids(&loaded),
            ["own/file", "own/sid", "own/star", "other/file"]
        );
    }

    #[test]
    fn a_fault_in_a_group_leaves_out_the_rules_that_use_it() {
        let bad = file(
            "bad",
            &[
                rule("bad/1", json!({"applies": {"group": "A"}})),
                rule("bad/2", json!({"applies": {"group": "B"}})),
            ],
            json!({"groups": {"A": {"first_names_in": ["YELOW#"]}, "B": {"rnav": true}}}),
        );
        let loaded = load(&[bad]);
        let problems: Vec<String> = loaded.problems.iter().map(Problem::to_string).collect();
        assert_eq!(
            problems,
            [
                "bad: group `A`: `YELOW#` is no SID or STAR of ids.json or of a file's \
                 `procedures`; the rules that use it are left out",
                "bad, rule bad/1: its group `A` has a fault; the rule is left out",
            ]
        );
        assert_eq!(rule_ids(&loaded), ["bad/2"]);
    }

    // Check 5: the confirmation.

    #[test]
    fn a_rule_confirmed_without_by_on_and_story_counts_as_a_draft() {
        let whole = json!({"by": "owner", "on": "2026-01-04", "story": "work#1"});
        for confirmed in [
            Value::Null,
            json!({}),
            changed(whole.clone(), json!({"by": null})),
            changed(whole.clone(), json!({"by": " "})),
            changed(whole.clone(), json!({"on": null})),
            changed(whole.clone(), json!({"on": "soon"})),
            changed(whole.clone(), json!({"story": null})),
        ] {
            let changes = json!({"status": "confirmed", "confirmed": confirmed});
            let bad = file("bad", &[rule("bad/1", changes)], json!({}));
            let loaded = load(&[bad, good_file()]);
            assert_problem(&loaded, "bad", Some("bad/1"), "it counts as a draft");
            assert_eq!(rule_ids(&loaded), ["bad/1", "good/1"]);
            assert_eq!(loaded.rules[0].status, Status::Draft, "{confirmed}");
        }
        // a draft stays one, whatever it was before
        let draft = file("x", &[rule("x/1", json!({"confirmed": whole}))], json!({}));
        let loaded = load(&[draft]);
        assert_eq!(loaded.problems, []);
        assert_eq!(loaded.rules[0].status, Status::Draft);
    }

    #[test]
    fn a_direct_flight_is_a_sequence_of_its_own() {
        let route = json!({"route": {"at": "whole", "one_of": [["DCT"], ["CYS"]]}});
        let direct = rule("x/1", json!({"requires": route, "suggest": ["DCT"]}));
        let loaded = load(&[file("x", &[direct], json!({}))]);
        assert_eq!(loaded.problems, []);
        let rule = &loaded.rules[0];
        assert!(is_direct(rule.suggest.as_ref().unwrap()));
        let Effect::Requires(Requirement::Route { one_of, .. }) = &rule.effect else {
            panic!("{rule:?}");
        };
        let direct: Vec<bool> = one_of.iter().map(|sequence| is_direct(sequence)).collect();
        assert_eq!(direct, [true, false]);
    }

    // Check 6: the shape.

    #[test]
    fn a_rule_out_of_shape_is_left_out() {
        let expect = json!({"altitude_ft": 9000});
        let allows = json!({"route": {"at": "start"}});
        let route = json!({"at": "start", "one_of": [["CYS"]]});
        let one = "exactly one of `requires`, `expect`, `allows` and `cruise`";
        let level = "the level does not fit";
        for (changes, what) in [
            (json!({"requires": null}), one),
            (json!({"expect": expect}), one),
            (json!({"allows": allows}), one),
            (json!({"cruise": {"min_ft": 1}}), one),
            (json!({"level": "info"}), level),
            (json!({"requires": null, "expect": expect}), level),
            (
                json!({"requires": null, "cruise": {"min_ft": 1}, "level": "info"}),
                level,
            ),
            (
                json!({"requires": null, "cruise": {"min_ft": 1}, "level": "preferred"}),
                level,
            ),
            (
                json!({"requires": null, "cruise": {"one_of_ft": []}}),
                "`one_of_ft` is empty",
            ),
            (
                json!({"requires": null, "allows": allows, "level": "advised"}),
                level,
            ),
            (
                json!({"requires": null, "expect": {}, "level": "info"}),
                "`expect` says nothing",
            ),
            (
                json!({"requires": null, "expect": {"sid": "CYS"}, "level": "info"}),
                "`sid` has `CYS`; it is for a `NAME#` only",
            ),
            (
                json!({"requires": {}}),
                "exactly one of `route` and `altitude`",
            ),
            (
                json!({"requires": {"route": route, "altitude": {"max_ft": 1}}}),
                "exactly one of `route` and `altitude`",
            ),
            (
                json!({"requires": {"altitude": {}}}),
                "needs `min_ft` or `max_ft`",
            ),
            (
                json!({"requires": {"altitude": {"min_ft": 2, "max_ft": 1}}}),
                "`min_ft` above `max_ft`",
            ),
            (
                json!({"requires": {"route": {"at": "start", "one_of": []}}}),
                "`one_of` is empty",
            ),
            (
                json!({"requires": {"route": {"at": "start", "one_of": [[]]}}}),
                "`one_of` is empty",
            ),
            (
                json!({"requires": {"route": {"at": "start", "one_of": [["CYS", "DCT"]]}}}),
                "`DCT` is no name",
            ),
            (
                json!({"applies": {"first_names_in": ["DCT"]}}),
                "`DCT` is no name",
            ),
            (json!({"applies": {"arrival": []}}), "`arrival` is empty"),
            (json!({"applies": {"engine": []}}), "`engine` is empty"),
            (
                json!({"applies": {"first_fixes_not_in": []}}),
                "`first_fixes_not_in` is empty",
            ),
            (
                json!({"applies": {"first_fixes_not_in": ["CYS", {"ids": "KDEN.depCorridors", "take": "sids"}]}}),
                "`first_fixes_not_in` has `BAYLR#`; it is for fixes only",
            ),
            (json!({"applies": {"group": "A"}}), "no group `A`"),
            (
                json!({"applies": {"flow": {}}}),
                "exactly one of `dep_runway` and `arr_runway`",
            ),
            (json!({"section": null}), "needs its `section` and `page`"),
            (json!({"section": " "}), "needs its `section` and `page`"),
            (json!({"page": null}), "needs its `section` and `page`"),
            (json!({"page": 0}), "needs its `section` and `page`"),
            (json!({"page": -1}), "there is no page -1"),
        ] {
            assert_rule_left_out(changes, what);
        }
    }

    #[test]
    fn a_cruise_is_one_of_its_three_kinds() {
        let with = |cruise: Value| {
            let changes = json!({"requires": null, "short": null, "cruise": cruise});
            load(&[file("x", &[rule("x/1", changes)], json!({}))])
        };
        for (cruise, expected, accepted) in [
            (
                json!({"one_of_ft": [8000, 10000]}),
                Cruise::OneOfFt(vec![8_000, 10_000]),
                [true, false, true],
            ),
            (
                json!({"min_ft": 9000}),
                Cruise::MinFt(9_000),
                [false, true, true],
            ),
            (
                json!({"max_ft": 9000}),
                Cruise::MaxFt(9_000),
                [true, true, false],
            ),
        ] {
            let loaded = with(cruise);
            assert_eq!(loaded.problems, []);
            let feet = [8_000, 9_000, 10_000];
            assert_eq!(feet.map(|feet| expected.accepts(feet)), accepted);
            assert_eq!(loaded.rules[0].effect, Effect::Cruise(expected));
        }
        for cruise in [
            json!({}),
            json!({"min_ft": 1, "max_ft": 2}),
            json!({"at_ft": 1}),
            json!({"min_ft": -1}),
        ] {
            let loaded = with(cruise.clone());
            assert_eq!(rule_ids(&loaded), Vec::<&str>::new(), "{cruise}");
            assert_eq!(loaded.problems.len(), 1, "{cruise}");
        }
    }

    #[test]
    fn a_source_is_for_an_owner_file_always_and_only() {
        let source = json!({"statement": "So.", "by": "me", "on": "2026-01-03", "where": "there"});
        for changes in [json!({"kind": "OWNER"}), json!({"source": source})] {
            let bad = file("bad", &[rule("bad/1", json!({}))], changes);
            let loaded = load(&[bad, good_file()]);
            assert_problem(&loaded, "bad", None, "all rules of the file are left out");
            assert_eq!(rule_ids(&loaded), ["good/1"]);
        }
    }

    // Reading, and any input at all.

    #[test]
    fn a_directory_is_read_by_name_and_a_missing_one_is_empty() {
        let dir = std::env::temp_dir().join(format!("vzdv-ids-routes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (files, problems) = read_rule_files(&dir);
        assert!(files.is_empty() && problems.is_empty());
        let loaded = RouteRules::load_from_dir(&dir, &ids(), &documents());
        assert!(loaded.files.is_empty() && loaded.rules.is_empty());
        assert_eq!(loaded.problems, []);

        fs::create_dir_all(&dir).unwrap();
        for name in ["b", "a-1", "a"] {
            let id = format!("{name}/1");
            let (_, text) = file(name, &[rule(&id, json!({}))], json!({}));
            fs::write(dir.join(format!("{name}.json")), text).unwrap();
        }
        fs::write(dir.join("README.md"), "not a rules file").unwrap();
        fs::write(dir.join("not-text.json"), [0xff, 0xfe]).unwrap();
        let loaded = RouteRules::load_from_dir(&dir, &ids(), &documents());
        assert_eq!(rule_ids(&loaded), ["a/1", "a-1/1", "b/1"]);
        assert_problem(&loaded, "not-text", None, "cannot be read");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Every value inside this one, as a JSON pointer.
    fn pointers(value: &Value, at: &str, found: &mut Vec<String>) {
        found.push(at.to_string());
        match value {
            Value::Array(list) => {
                for (index, value) in list.iter().enumerate() {
                    pointers(value, &format!("{at}/{index}"), found);
                }
            }
            Value::Object(fields) => {
                for (field, value) in fields {
                    pointers(value, &format!("{at}/{}", field.replace('/', "~1")), found);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn no_input_panics() {
        let (ids, documents) = (ids(), documents());
        let load = |text: &str| {
            let files = [("den-atct", text), ("other", text)];
            RouteRules::load(&files, &ids, &documents);
        };
        let files = shipped_files();
        let (_, text) = files.iter().find(|(name, _)| name == "den-atct").unwrap();
        for end in (0..text.len()).step_by(23) {
            load(text.get(..end).unwrap_or_default());
        }
        // the shipped file with two of its rules, each value in turn made another
        let mut whole: Value = serde_json::from_str(text).unwrap();
        let kept = ["den-atct/2-1-2-a-1/west", "den-atct/2-1-3-a-1/north"];
        let rules = whole["rules"].as_array_mut().unwrap();
        rules.retain(|rule| kept.iter().any(|id| rule["id"] == *id));
        assert_eq!(rules.len(), kept.len());
        whole["groups"] = json!({"A": {"any": [{"rnav": true}]}});
        let mut found = Vec::new();
        pointers(&whole, "", &mut found);
        assert!(found.len() > 60, "{}", found.len());
        for pointer in found {
            for other in [
                json!(null),
                json!(-1),
                json!(1e300),
                json!("#"),
                json!("é/.#"),
                json!([]),
                json!([[]]),
                json!({}),
                json!({"any": [{}]}),
            ] {
                let mut changed = whole.clone();
                *changed.pointer_mut(&pointer).unwrap() = other;
                load(&changed.to_string());
            }
        }
    }
}
