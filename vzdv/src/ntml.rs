//! The vATCSCC #ntml channel: VATSIM's national traffic-management log (NTML).
//!
//! vATCSCC's channel is followed into the vZDV Discord, so each log post shows
//! up as a mirror post from the follow webhook. [`parse_message`] reads one
//! post into log entries (configs, restrictions, cancels, stops, resumes,
//! calls for release, delays and notes), and [`board`] folds the entries into
//! what is in effect at a given moment. Both are pure: messages are stored raw
//! and parsed on each refresh, so a parser fix applies to messages that are
//! already stored.
//!
//! The parser never fails. Every non-empty line becomes exactly one entry
//! that keeps its raw text, a line the grammar doesn't recognise becomes a
//! note, and fields that couldn't be read cleanly add a [`Warning`]. The one
//! exception: a line without a `DD/HHMM` header that would only be a note is
//! read as the wrapped end of the entry before it.

use crate::sql::NtmlMessage;
use chrono::{DateTime, Datelike, Months, NaiveTime, TimeDelta, Utc};
use serde::Serialize;
use std::{cmp::Reverse, collections::HashSet};

// Rules: every value that decides what the board shows or how a time is read.

/// A config is marked stale once it is older than this.
pub const CONFIG_STALE_AFTER: TimeDelta = TimeDelta::hours(8);
/// Notes are shown for this long after they were posted.
pub const NOTE_SHOWN_FOR: TimeDelta = TimeDelta::hours(4);
/// A restriction or stop without a time window (and a resume's restriction)
/// is in effect for at most this long, unless something ends it earlier.
pub const NO_WINDOW_MAX: TimeDelta = TimeDelta::hours(12);
/// A window start more than this before the post is read as the next day.
pub const WINDOW_START_MAX_BEFORE: TimeDelta = TimeDelta::hours(6);
/// A window start this far or further after the post is read as the day before.
pub const WINDOW_START_MAX_AFTER: TimeDelta = TimeDelta::hours(18);
/// A header further than this from the post is marked suspect.
pub const HEADER_SUSPECT_AFTER: TimeDelta = TimeDelta::hours(6);
/// How far back the site loads stored messages to build the board.
pub const DB_LOAD_WINDOW: TimeDelta = TimeDelta::hours(36);
/// The original's time (read from its id) is only trusted when it is at most
/// this long before the mirror post; otherwise the mirror's time is used.
pub const SOURCE_TIME_MAX_LEAD: TimeDelta = TimeDelta::hours(24);
/// The facilities the ZDV panel shows restrictions for.
pub const ZDV_FACILITIES: [&str; 1] = ["ZDV"];

/// Discord's text for a mirror post whose original was deleted.
pub const DELETED_MARKER: &str = "[Original Message Deleted]";
/// Discord ids count milliseconds from this moment (2015-01-01T00:00:00Z).
const DISCORD_EPOCH_MS: i64 = 1_420_070_400_000;

/// One post, read into log entries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ParsedMessage {
    /// The original was deleted: the post has no entries.
    pub deleted: bool,
    pub entries: Vec<Entry>,
}

/// One log entry: one line of a post (plus any continuation lines).
///
/// Identified by its message id, `block` and `line`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    /// Index of the code block in the post.
    pub block: u16,
    /// Index of the entry's first line among the block's non-empty lines.
    pub line: u16,
    /// The line as written (continuation lines joined with a newline).
    pub raw: String,
    /// `None` for a line written without one; its times are read against
    /// the post all the same.
    pub header: Option<Header>,
    pub kind: EntryKind,
    /// The facility pair at the end of the line, `requester:providers`.
    pub facilities: Option<FacilityPair>,
    pub warnings: Vec<Warning>,
}

/// The `DD/HHMM` that starts each line. Shown as written; it never drives logic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Header {
    pub day: String,
    pub hhmm: String,
    /// The date nearest the post with this day and time, if there is one.
    pub time: Option<DateTime<Utc>>,
    /// Malformed, unresolved, or more than [`HEADER_SUSPECT_AFTER`] from the post.
    pub suspect: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EntryKind {
    Config(AirportConfig),
    Restriction(Restriction),
    Cancel(Cancel),
    Stop(Stop),
    Resume(Resume),
    Cfr(Cfr),
    Delay(Delay),
    Note(Note),
}

/// The requesting facility and the facilities that provide the restriction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FacilityPair {
    /// The first requester.
    pub requester: String,
    /// The others, when the pair names several: `PCT` of `ZDC,PCT:ALL`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub more_requesters: Vec<String>,
    /// Can hold `ALL`.
    pub providers: Vec<String>,
}

impl FacilityPair {
    /// Every requester, the first one first.
    pub fn requesters(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.requester.as_str())
            .chain(self.more_requesters.iter().map(String::as_str))
    }
}

/// An airport's runways and rates: `ATL VMC ARR:26R,27L DEP:26L AAR(Strat):76 ADR:76`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct AirportConfig {
    /// As written in the log: a 3-letter FAA identifier like `DEN`.
    pub airport: String,
    /// `VMC`, `LVMC`, `IMC`, ... as written.
    pub weather: Option<String>,
    pub arr: Vec<String>,
    pub dep: Vec<String>,
    pub aar: Option<u16>,
    /// The `Strat` of `AAR(Strat)`.
    pub aar_label: Option<String>,
    pub adr: Option<u16>,
    /// Other `key:value` items, like `AAR Adjustment:OTHER`.
    pub extra: Vec<(String, String)>,
}

/// Miles-in-trail: `ATL via KTRYN,HLRRY 10 MIT AS ONE VOLUME:VOLUME 2359-0400 ZTL:ZID`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Restriction {
    /// The `CLT` of `CLT DEPS TO MCO via ...`: CLT departures only. A cancel
    /// without an origin ends it too (the owner, 2026-12-13).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    pub scope: Scope,
    pub fixes: Fixes,
    pub miles: u16,
    pub spacing: Option<Spacing>,
    /// A second clause, like `, 20 MIT IF NO COMPETITION`.
    pub alt: Option<AltMit>,
    pub tags: Vec<Tag>,
    pub window: Option<Window>,
}

/// `LAX via ALL CANCEL MIT ZLA:ZAB`. `CANCEL ALL MIT` means the same.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Cancel {
    /// As in [`Restriction::origin`]; without one, every origin.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    pub scope: Scope,
    pub fixes: Fixes,
}

/// `STOP D10 to PHX via ZUN, RRTE via EWM DRRVR PINNG1 VOLUME:VOLUME 0000-0400 ZAB:ZFW`,
/// or with `STOP` after the fixes: `IAD via PSB STOP VOLUME:VOLUME 2300-0300 ZOB:ZAU`,
/// `MCO via ALYNA STOP RRTE SNFLD/GTOUT VOLUME:VOLUME EXCL:PROPS 0030-0300 ZJX:ZDC`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Stop {
    pub origin: Option<String>,
    pub scope: Scope,
    pub fixes: Fixes,
    /// What follows `RRTE`, as text. `MCO via MJKAL JAFAR3 STOP RRTE ZJAYX
    /// GRNCH5`: stop sending aircraft through the JAFAR3 via the MJKAL
    /// transition, and reroute them via ZJAYX to join the GRNCH5 (the owner,
    /// 2026-12-13).
    pub reroute: Option<String>,
    pub tags: Vec<Tag>,
    pub window: Option<Window>,
}

/// `RESUME MIA via HONID, ACORI 20 MIT 2245 ZJX:ZTL`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Resume {
    pub scope: Scope,
    pub fixes: Fixes,
    pub miles: Option<u16>,
    pub spacing: Option<Spacing>,
    pub alt: Option<AltMit>,
    pub tags: Vec<Tag>,
    /// The single time, as written.
    pub time: Option<String>,
    /// That time, read like a window start: the start of the resumed flow.
    pub from: Option<DateTime<Utc>>,
}

/// Call for release: `DCA via SITTR CFR VOLUME:VOLUME 2359-0300 ZID:CLT`, or
/// without fixes, `TPA DEPS TO MCO CFR VOLUME:VOLUME 0030-0300 TPA:F11`.
///
/// A `CANCEL MIT` does not lift it (the owner, 2026-12-13: "I don't believe
/// it does"); see the test `cancel_mit_leaves_stops_and_calls_for_release`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Cfr {
    /// As in [`Restriction::origin`].
    pub origin: Option<String>,
    pub scope: Scope,
    /// [`Fixes::All`] when the line has no `via`.
    pub fixes: Fixes,
    pub tags: Vec<Tag>,
    pub window: Option<Window>,
}

/// A delay report: `ZBW A/D for BOS +45/2353/7+ FIX/NAVAID:SEETS VOLUME:VOLUME`.
///
/// The numbers are read by their position only; what each one means is
/// still to be confirmed, so `report` keeps them as written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Delay {
    /// The facility that reports it: `ZBW`.
    pub facility: String,
    /// `A/D`, as written.
    pub delay_type: String,
    /// The airport after `for`.
    pub airport: String,
    /// `+45/2353/7+`, as written.
    pub report: String,
    /// The sign before the minutes: `+` or `-`.
    pub trend: Option<String>,
    /// The first number: `45`.
    pub minutes: Option<u16>,
    /// The `HHMM` in the middle, as written.
    pub as_of: Option<String>,
    /// That time, nearest the post.
    pub as_of_time: Option<DateTime<Utc>>,
    /// The last number: `7`.
    pub count: Option<u16>,
    /// A `+` after the last number.
    pub count_plus: bool,
    /// From `FIX/NAVAID:`; [`Fixes::All`] without one.
    pub fixes: Fixes,
    pub tags: Vec<Tag>,
}

/// Free text, or a line the grammar doesn't recognise.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Note {
    /// The line after its header, spaces collapsed.
    pub text: String,
}

/// The destination(s): `ATL`, `ALL`, or `ALL EXCL LAX, LAS, SAN`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Scope {
    pub all: bool,
    pub airports: Vec<String>,
    pub except: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Fixes {
    /// Every fix.
    All,
    /// Fixes as listed, separated by commas, slashes (`SNFLD/GTOUT`) or
    /// spaces. A fix followed by a STAR with only spaces between them is one
    /// route and one item, as written with one space: `MJKAL JAFAR3`, the
    /// JAFAR3 via the MJKAL transition (the owner, 2026-12-13). Other lists
    /// separated by spaces alone (`DDANY CUUDA`) may be a route segment
    /// rather than alternatives; they are kept as separate items.
    List(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Spacing {
    AsOne,
    PerStream,
    PerFix,
    PerRoute,
    PerTransition,
    PerArrival,
    PerArrGate,
    Other(String),
}

/// A second MIT clause with its condition as text: `20 MIT IF NO COMPETITION`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AltMit {
    pub miles: u16,
    pub condition: Option<String>,
}

/// `TYPE:JET`, `EXCL:PROPS`, `VOLUME:VOLUME`, kept as text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Tag {
    pub key: String,
    pub value: String,
}

/// An `HHMM-HHMM` validity window, resolved to full times (see [`resolve_window`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Window {
    /// `HHMM-HHMM`, as written but without spaces around the dash:
    /// `0000 - 0300` and `0030- 0300` are a small typo for `0000-0300` and
    /// `0030-0300` (the owner, 2026-12-13). The entry's `raw` keeps them.
    pub text: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
}

/// Something in an entry that couldn't be read cleanly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Warning {
    /// The header isn't `DD/HHMM` (like `13/004`); its time is a guess.
    MalformedHeader,
    /// No date near the post has the header's day and time.
    UnresolvedHeader,
    /// The entry doesn't start with a `DD/HHMM` header.
    NoHeader,
    /// A `via` line without a facility pair at its end.
    NoFacilityPair,
    /// Nothing before `via`.
    NoScope,
    /// No fixes after `via`.
    NoFixes,
    /// A `via` line with neither an MIT value nor `CANCEL`, kept as a note.
    NoMit,
    /// A config line that doesn't start with an airport.
    NoAirport,
    /// A config line without a weather word.
    NoWeather,
    /// A number that couldn't be read.
    BadNumber { text: String },
    /// A time or window that isn't a valid `HHMM` or `HHMM-HHMM`.
    BadTime { text: String },
    /// A second window; only the first is used.
    ExtraWindow { text: String },
    /// A tag without a value, like `EXCL:` at the end of a line.
    EmptyTag { key: String },
    /// Text the grammar doesn't place. It is still in the raw line.
    UnreadText { text: String },
}

/// The time a Discord id was created, from its first 42 bits.
pub fn snowflake_time(id: u64) -> Option<DateTime<Utc>> {
    let ms = i64::try_from(id >> 22)
        .ok()?
        .checked_add(DISCORD_EPOCH_MS)?;
    DateTime::from_timestamp_millis(ms)
}

/// The moment the original was posted, which every time in the text is read
/// against: decoded from the original's id, else the mirror post's own time.
pub fn anchor_time(source_message_id: Option<&str>, posted_at: DateTime<Utc>) -> DateTime<Utc> {
    source_message_id
        .and_then(|id| id.trim().parse::<u64>().ok())
        .and_then(snowflake_time)
        .filter(|time| *time <= posted_at && posted_at - *time <= SOURCE_TIME_MAX_LEAD)
        .unwrap_or(posted_at)
}

/// Read one #ntml post. Never fails: every non-empty line becomes one entry.
///
/// `posted_at` is the moment the original was posted (see [`anchor_time`]).
pub fn parse_message(content: &str, posted_at: DateTime<Utc>) -> ParsedMessage {
    if content.trim() == DELETED_MARKER {
        return ParsedMessage {
            deleted: true,
            entries: Vec::new(),
        };
    }
    let mut entries = Vec::new();
    for (block, text) in blocks(content).into_iter().enumerate() {
        // a line without a header that would only be a note continues the
        // entry before it in the block; one that reads as a restriction,
        // stop, ... is an entry of its own
        let mut groups: Vec<(usize, Vec<&str>)> = Vec::new();
        let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
        for (index, line) in lines.enumerate() {
            let collapsed = collapse(line);
            let continues =
                split_header(&collapsed).is_none() && !reads_as_entry(&collapsed, posted_at);
            match groups.last_mut() {
                Some((_, group)) if continues => group.push(line),
                _ => groups.push((index, vec![line])),
            }
        }
        for (line, group) in groups {
            entries.push(parse_entry(
                index_u16(block),
                index_u16(line),
                group.join("\n"),
                &collapse(&group.join(" ")),
                posted_at,
            ));
        }
    }
    ParsedMessage {
        deleted: false,
        entries,
    }
}

fn index_u16(index: usize) -> u16 {
    u16::try_from(index).unwrap_or(u16::MAX)
}

/// Whether a (collapsed) line without a header reads as an entry of its own:
/// anything but a note.
fn reads_as_entry(text: &str, anchor: DateTime<Utc>) -> bool {
    !matches!(
        parse_body(text, anchor, &mut Vec::new()).0,
        EntryKind::Note(_)
    )
}

/// The text inside triple-backtick fences. Text between fences counts as a
/// block when it isn't blank, and an unclosed fence runs to the end.
fn blocks(content: &str) -> Vec<&str> {
    content
        .split("```")
        .enumerate()
        .filter(|(index, segment)| index % 2 == 1 || !segment.trim().is_empty())
        .map(|(_, segment)| segment)
        .collect()
}

/// Runs of whitespace to single spaces.
fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `("14/0005", "ZJX, IGNORE ...")` if the (collapsed) line starts with
/// `digits/digits` and a space.
fn split_header(text: &str) -> Option<(&str, &str)> {
    let (first, rest) = text.split_once(' ')?;
    let (day, time) = first.split_once('/')?;
    (is_digits(day) && is_digits(time)).then_some((first, rest))
}

fn is_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

fn is_hhmm(text: &str) -> bool {
    text.len() == 4 && is_digits(text)
}

/// `HHMM` as a time of day. `2400` reads as midnight.
pub fn parse_hhmm(text: &str) -> Option<NaiveTime> {
    if !is_hhmm(text) {
        return None;
    }
    let hours: u32 = text[..2].parse().ok()?;
    let minutes: u32 = text[2..].parse().ok()?;
    if hours == 24 && minutes == 0 {
        return NaiveTime::from_hms_opt(0, 0, 0);
    }
    NaiveTime::from_hms_opt(hours, minutes, 0)
}

/// The date nearest `anchor` with this day of the month and time: tried in
/// the anchor's month, the month before and the month after.
pub fn header_time(day: &str, hhmm: &str, anchor: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let day: u32 = day.parse().ok()?;
    if !is_digits(hhmm) || hhmm.len() > 4 {
        return None;
    }
    let hours: u32 = hhmm[..hhmm.len().saturating_sub(2)].parse().unwrap_or(0);
    let minutes: u32 = hhmm[hhmm.len().saturating_sub(2)..].parse().ok()?;
    let time = NaiveTime::from_hms_opt(hours, minutes, 0)?;
    let first = anchor.date_naive().with_day0(0)?;
    [
        first.checked_sub_months(Months::new(1)),
        Some(first),
        first.checked_add_months(Months::new(1)),
    ]
    .into_iter()
    .flatten()
    .filter_map(|month| month.with_day(day))
    .map(|date| date.and_time(time).and_utc())
    .min_by_key(|candidate| (*candidate - anchor).abs())
}

/// A window start: on the anchor's date, moved a day later if that is more
/// than [`WINDOW_START_MAX_BEFORE`] before the anchor, or a day earlier if it
/// is [`WINDOW_START_MAX_AFTER`] or more after it.
pub fn window_start(time: NaiveTime, anchor: DateTime<Utc>) -> DateTime<Utc> {
    let start = anchor.date_naive().and_time(time).and_utc();
    if start < anchor - WINDOW_START_MAX_BEFORE {
        start + TimeDelta::days(1)
    } else if start - anchor >= WINDOW_START_MAX_AFTER {
        start - TimeDelta::days(1)
    } else {
        start
    }
}

/// An `HHMM-HHMM` window: the start per [`window_start`], the end at the
/// first occurrence of its time after the start.
pub fn resolve_window(text: &str, anchor: DateTime<Utc>) -> Option<Window> {
    let (start, end) = text.split_once('-')?;
    let (start, end) = (parse_hhmm(start)?, parse_hhmm(end)?);
    let start = window_start(start, anchor);
    let mut end_at = start.date_naive().and_time(end).and_utc();
    if end_at <= start {
        end_at += TimeDelta::days(1);
    }
    Some(Window {
        text: text.to_string(),
        start,
        end: end_at,
    })
}

fn parse_entry(block: u16, line: u16, raw: String, text: &str, anchor: DateTime<Utc>) -> Entry {
    let mut warnings = Vec::new();
    let (header, body) = match split_header(text) {
        Some((token, body)) => (Some(parse_header(token, anchor, &mut warnings)), body),
        None => {
            warnings.push(Warning::NoHeader);
            (None, text)
        }
    };
    let (kind, facilities) = parse_body(body, anchor, &mut warnings);
    Entry {
        block,
        line,
        raw,
        header,
        kind,
        facilities,
        warnings,
    }
}

fn parse_header(token: &str, anchor: DateTime<Utc>, warnings: &mut Vec<Warning>) -> Header {
    let (day, hhmm) = token.split_once('/').unwrap_or((token, ""));
    let well_formed = (1..=2).contains(&day.len()) && hhmm.len() == 4;
    if !well_formed {
        warnings.push(Warning::MalformedHeader);
    }
    let time = header_time(day, hhmm, anchor);
    if time.is_none() {
        warnings.push(Warning::UnresolvedHeader);
    }
    let suspect =
        !well_formed || time.is_none_or(|time| (time - anchor).abs() > HEADER_SUSPECT_AFTER);
    Header {
        day: day.to_string(),
        hhmm: hhmm.to_string(),
        time,
        suspect,
    }
}

fn eq(token: &str, keyword: &str) -> bool {
    token.trim_end_matches(',').eq_ignore_ascii_case(keyword)
}

fn starts_with_ignore_case(token: &str, prefix: &str) -> bool {
    token
        .get(..prefix.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
}

/// A token without a trailing comma.
fn core(token: &str) -> &str {
    token.trim_end_matches(',')
}

fn upper(token: &str) -> String {
    core(token).to_ascii_uppercase()
}

fn is_word(token: &str) -> bool {
    let token = core(token);
    !token.is_empty() && token.bytes().all(|b| b.is_ascii_alphabetic())
}

/// The line after its header: the kind of entry and its facility pair.
fn parse_body(
    body: &str,
    anchor: DateTime<Utc>,
    warnings: &mut Vec<Warning>,
) -> (EntryKind, Option<FacilityPair>) {
    let tokens: Vec<&str> = body.split(' ').collect();
    let has = |key: &str| tokens.iter().any(|t| starts_with_ignore_case(t, key));
    // no facility pair here: the pattern would also match `ADR:76`
    if has("ARR:") && has("DEP:") {
        return (EntryKind::Config(parse_config(&tokens, warnings)), None);
    }

    let (tokens, facilities) = cut_facility_pair(&tokens);
    let note = || {
        EntryKind::Note(Note {
            text: body.to_string(),
        })
    };
    if let Some(via) = tokens.iter().position(|t| t.eq_ignore_ascii_case("via")) {
        let kind = parse_fields_line(
            &tokens[..via],
            &tokens[via + 1..],
            true,
            &facilities,
            anchor,
            warnings,
        )
        .unwrap_or_else(|| {
            warnings.push(Warning::NoMit);
            note()
        });
        return (kind, facilities);
    }
    if let Some(delay) = parse_delay(tokens, anchor, warnings) {
        return (EntryKind::Delay(delay), facilities);
    }
    // `TPA DEPS TO MCO CFR ...`: the fields start after the destination;
    // read as a note, with no warnings, unless it is a named kind
    if let Some(split) = deps_to_fields(tokens) {
        let mut tried = Vec::new();
        if let Some(kind) = parse_fields_line(
            &tokens[..split],
            &tokens[split..],
            false,
            &facilities,
            anchor,
            &mut tried,
        ) {
            warnings.append(&mut tried);
            return (kind, facilities);
        }
    }
    (note(), facilities)
}

/// Where the fields of a line without `via` start: the first field after
/// `<ORIGIN> DEPS TO <destination>`.
fn deps_to_fields(tokens: &[&str]) -> Option<usize> {
    let deps = tokens
        .windows(2)
        .position(|pair| eq(pair[0], "DEPS") && eq(pair[1], "TO"))?;
    let destination = deps + 2;
    (destination + 1..tokens.len()).find(|&at| field_at(tokens, at).is_some())
}

/// A line with a lead (the destination and what comes before it) and fields
/// (after `via`, or after the destination of a line without one). `None`
/// if it has neither an MIT value, `CANCEL`, `STOP` nor `CFR`.
fn parse_fields_line(
    lead_tokens: &[&str],
    field_tokens: &[&str],
    via: bool,
    facilities: &Option<FacilityPair>,
    anchor: DateTime<Utc>,
    warnings: &mut Vec<Warning>,
) -> Option<EntryKind> {
    if facilities.is_none() {
        warnings.push(Warning::NoFacilityPair);
    }
    let (lead, origin, scope) = parse_lead(lead_tokens, warnings);
    let fields = parse_fields(field_tokens, via, anchor, warnings);
    let unread = |warnings: &mut Vec<Warning>, text: Option<String>| {
        if let Some(text) = text {
            warnings.push(Warning::UnreadText { text });
        }
    };
    let tags_text = |tags: &[Tag]| {
        (!tags.is_empty()).then(|| {
            tags.iter()
                .map(|tag| format!("{}:{}", tag.key, tag.value))
                .collect::<Vec<_>>()
                .join(" ")
        })
    };

    let reroute_text = |reroute: Option<String>| reroute.map(|route| format!("RRTE {route}"));

    let kind = match lead {
        Lead::Stop => {
            unread(warnings, fields.mit.map(|mit| mit.text));
            unread(warnings, fields.cancel);
            unread(warnings, fields.time);
            unread(warnings, fields.stop);
            unread(warnings, fields.cfr);
            EntryKind::Stop(Stop {
                origin,
                scope,
                fixes: fields.fixes,
                reroute: fields.reroute,
                tags: fields.tags,
                window: fields.window,
            })
        }
        Lead::Resume => {
            unread(warnings, fields.cancel);
            unread(warnings, reroute_text(fields.reroute));
            unread(warnings, fields.window.map(|window| window.text));
            unread(warnings, fields.stop);
            unread(warnings, fields.cfr);
            let from = fields
                .time
                .as_deref()
                .and_then(parse_hhmm)
                .map(|time| window_start(time, anchor));
            let (miles, spacing, alt) = match fields.mit {
                Some(mit) => (Some(mit.miles), mit.spacing, mit.alt),
                None => (None, None, None),
            };
            EntryKind::Resume(Resume {
                scope,
                fixes: fields.fixes,
                miles,
                spacing,
                alt,
                tags: fields.tags,
                time: fields.time,
                from,
            })
        }
        Lead::Plain if fields.cancel.is_some() => {
            unread(warnings, fields.mit.map(|mit| mit.text));
            unread(warnings, tags_text(&fields.tags));
            unread(warnings, fields.window.map(|window| window.text));
            unread(warnings, fields.time);
            unread(warnings, reroute_text(fields.reroute));
            unread(warnings, fields.stop);
            unread(warnings, fields.cfr);
            EntryKind::Cancel(Cancel {
                origin,
                scope,
                fixes: fields.fixes,
            })
        }
        // `IAD via PSB STOP ...`, `MCO via ALYNA STOP RRTE SNFLD/GTOUT ...`
        Lead::Plain if fields.stop.is_some() => {
            unread(warnings, fields.mit.map(|mit| mit.text));
            unread(warnings, fields.time);
            unread(warnings, fields.cfr);
            EntryKind::Stop(Stop {
                origin,
                scope,
                fixes: fields.fixes,
                reroute: fields.reroute,
                tags: fields.tags,
                window: fields.window,
            })
        }
        Lead::Plain if fields.cfr.is_some() => {
            unread(warnings, fields.mit.map(|mit| mit.text));
            unread(warnings, fields.time);
            unread(warnings, reroute_text(fields.reroute));
            EntryKind::Cfr(Cfr {
                origin,
                scope,
                fixes: fields.fixes,
                tags: fields.tags,
                window: fields.window,
            })
        }
        Lead::Plain => {
            let mit = fields.mit?;
            unread(warnings, fields.time);
            unread(warnings, reroute_text(fields.reroute));
            EntryKind::Restriction(Restriction {
                origin,
                scope,
                fixes: fields.fixes,
                miles: mit.miles,
                spacing: mit.spacing,
                alt: mit.alt,
                tags: fields.tags,
                window: fields.window,
            })
        }
    };
    Some(kind)
}

/// `ZBW A/D for BOS +45/2353/7+ FIX/NAVAID:SEETS VOLUME:VOLUME`, if the
/// line starts like that.
fn parse_delay(
    tokens: &[&str],
    anchor: DateTime<Utc>,
    warnings: &mut Vec<Warning>,
) -> Option<Delay> {
    let [facility, delay_type, for_word, airport, report, rest @ ..] = tokens else {
        return None;
    };
    // `A/D`, and by its shape `D/D` or `E/D`
    let is_delay_type = |text: &str| match text.as_bytes() {
        [kind, b'/', b'D' | b'd'] => kind.is_ascii_alphabetic(),
        _ => false,
    };
    if !is_facility(facility) || !is_delay_type(delay_type) || !eq(for_word, "FOR") {
        return None;
    }
    let mut delay = Delay {
        facility: facility.to_ascii_uppercase(),
        delay_type: delay_type.to_ascii_uppercase(),
        airport: upper(airport),
        report: report.to_string(),
        trend: None,
        minutes: None,
        as_of: None,
        as_of_time: None,
        count: None,
        count_plus: false,
        fixes: Fixes::All,
        tags: Vec::new(),
    };
    // [+|-]minutes/HHMM/count[+]
    let (trend, numbers) = match report.strip_prefix(['+', '-']) {
        Some(numbers) => (Some(report[..1].to_string()), numbers),
        None => (None, *report),
    };
    let parts: Vec<&str> = numbers.split('/').collect();
    match parts[..] {
        [minutes, hhmm, count]
            if is_digits(minutes)
                && parse_hhmm(hhmm).is_some()
                && is_digits(count.strip_suffix('+').unwrap_or(count)) =>
        {
            delay.trend = trend;
            delay.minutes = minutes.parse().ok();
            delay.as_of = Some(hhmm.to_string());
            delay.as_of_time = parse_hhmm(hhmm).map(|time| nearest(time, anchor));
            delay.count_plus = count.ends_with('+');
            delay.count = count.trim_end_matches('+').parse().ok();
        }
        _ => warnings.push(Warning::UnreadText {
            text: report.to_string(),
        }),
    }
    let mut fixes = Vec::new();
    let mut at = 0;
    while at < rest.len() {
        let token = rest[at];
        at += 1;
        let Some((key, mut value)) = token.split_once(':') else {
            warnings.push(Warning::UnreadText {
                text: token.to_string(),
            });
            continue;
        };
        if value.is_empty()
            && let Some(next) = rest.get(at)
            && !next.contains(':')
        {
            value = next;
            at += 1;
        }
        if value.is_empty() {
            warnings.push(Warning::EmptyTag {
                key: key.to_ascii_uppercase(),
            });
        }
        if key.eq_ignore_ascii_case("FIX/NAVAID") {
            fixes.extend(fix_list(&[value]));
        } else {
            delay.tags.push(Tag {
                key: key.to_ascii_uppercase(),
                value: value.to_ascii_uppercase(),
            });
        }
    }
    if !fixes.is_empty() {
        delay.fixes = Fixes::List(fixes);
    }
    Some(delay)
}

/// The time of day nearest `anchor`: on its date, the day before or after.
fn nearest(time: NaiveTime, anchor: DateTime<Utc>) -> DateTime<Utc> {
    let same_day = anchor.date_naive().and_time(time).and_utc();
    [
        same_day - TimeDelta::days(1),
        same_day,
        same_day + TimeDelta::days(1),
    ]
    .into_iter()
    .min_by_key(|candidate| (*candidate - anchor).abs())
    .unwrap_or(same_day)
}

fn is_facility(text: &str) -> bool {
    (2..=5).contains(&text.len())
        && text.bytes().all(|b| b.is_ascii_alphanumeric())
        && text.bytes().any(|b| b.is_ascii_alphabetic())
}

/// Tag keys that also look like facilities, so a line ending in `TYPE:JET`
/// isn't read as the pair `TYPE:JET`.
const TAG_KEYS: [&str; 2] = ["TYPE", "EXCL"];

/// Cut the facility pair (`ZTL:ZJX`, `ZID:ZOB,ZAU`, `ZLA:ZOA, ZLC, ZDV, ZAB`,
/// `ZDC:ALL`, `ZDC,PCT:ALL`) from the end of the line. It must end the line,
/// or `EXCL:PROPS` would match.
fn cut_facility_pair<'a>(tokens: &'a [&'a str]) -> (&'a [&'a str], Option<FacilityPair>) {
    let mut later: Vec<String> = Vec::new();
    let mut end = tokens.len();
    while end > 0 {
        let token = tokens[end - 1];
        let text = if end == tokens.len() {
            if token.ends_with(',') {
                break;
            }
            token
        } else {
            match token.strip_suffix(',') {
                Some(text) => text,
                None => break,
            }
        };
        let (requester, providers) = match text.split_once(':') {
            Some((requester, providers)) => (Some(requester), providers),
            None => (None, text),
        };
        let providers: Vec<&str> = providers.split(',').collect();
        if !providers.iter().all(|p| is_facility(p)) {
            break;
        }
        let providers = providers.iter().map(|p| p.to_ascii_uppercase());
        match requester {
            Some(requester) => {
                // several requesters: `ZDC,PCT:ALL`
                let mut requesters = requester.split(',').map(|r| r.to_ascii_uppercase());
                let requester = requesters.next().unwrap_or_default();
                let more_requesters: Vec<String> = requesters.collect();
                if std::iter::once(&requester)
                    .chain(&more_requesters)
                    .any(|r| !is_facility(r) || TAG_KEYS.contains(&r.as_str()))
                {
                    break;
                }
                let providers = providers.chain(later.into_iter().rev()).collect();
                return (
                    &tokens[..end - 1],
                    Some(FacilityPair {
                        requester,
                        more_requesters,
                        providers,
                    }),
                );
            }
            None => later.extend(providers.rev()),
        }
        end -= 1;
    }
    (tokens, None)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lead {
    Plain,
    Stop,
    Resume,
}

/// The left side of `via`: `STOP`/`RESUME`, the origin (a stop's `ORIGIN to`,
/// or `ORIGIN DEPS TO` before any line), and the scope.
fn parse_lead(tokens: &[&str], warnings: &mut Vec<Warning>) -> (Lead, Option<String>, Scope) {
    let (lead, mut rest) = match tokens.first() {
        Some(first) if eq(first, "STOP") => (Lead::Stop, &tokens[1..]),
        Some(first) if eq(first, "RESUME") => (Lead::Resume, &tokens[1..]),
        _ => (Lead::Plain, tokens),
    };
    let to = match lead {
        Lead::Stop => rest.iter().position(|t| eq(t, "TO")),
        Lead::Plain => rest
            .windows(2)
            .position(|pair| eq(pair[0], "DEPS") && eq(pair[1], "TO"))
            .map(|deps| deps + 1),
        Lead::Resume => None,
    };
    let mut origin = None;
    if let Some(to) = to {
        let mut words = &rest[..to];
        if let [before @ .., last] = words
            && eq(last, "DEPS")
        {
            words = before;
        }
        let words: Vec<String> = words.iter().map(|t| upper(t)).collect();
        origin = (!words.is_empty()).then(|| words.join(" "));
        rest = &rest[to + 1..];
    }
    (lead, origin, parse_scope(rest, warnings))
}

fn id_list(tokens: &[&str]) -> Vec<String> {
    split_ids(tokens, &[','])
}

/// Fixes, which can also be joined by `/`: `SNFLD/GTOUT`. A fix followed by
/// a STAR with only spaces between them is one route, kept as one item with
/// one space: `MJKAL JAFAR3` (the owner, 2026-12-13).
fn fix_list(tokens: &[&str]) -> Vec<String> {
    let mut fixes: Vec<String> = Vec::new();
    // Whether the token before ended in a fix, with no separator after it.
    let mut open = false;
    for token in tokens {
        for (n, piece) in token.split([',', '/']).enumerate() {
            if piece.is_empty() {
                continue;
            }
            let piece = piece.to_ascii_uppercase();
            match fixes.last_mut() {
                Some(fix)
                    if n == 0
                        && open
                        && is_procedure(&piece)
                        && !is_procedure(fix)
                        && !fix.contains(' ') =>
                {
                    fix.push(' ');
                    fix.push_str(&piece);
                }
                _ => fixes.push(piece),
            }
        }
        open = !token.ends_with([',', '/']);
    }
    fixes
}

/// A STAR or other procedure: 3 to 5 letters, then one digit (`JAFAR3`).
fn is_procedure(id: &str) -> bool {
    match id.as_bytes() {
        [letters @ .., digit] => {
            (3..=5).contains(&letters.len())
                && letters.iter().all(u8::is_ascii_alphabetic)
                && digit.is_ascii_digit()
        }
        [] => false,
    }
}

fn split_ids(tokens: &[&str], separators: &[char]) -> Vec<String> {
    tokens
        .iter()
        .flat_map(|t| t.split(separators))
        .filter(|id| !id.is_empty())
        .map(|id| id.to_ascii_uppercase())
        .collect()
}

fn parse_scope(tokens: &[&str], warnings: &mut Vec<Warning>) -> Scope {
    let ids = id_list(tokens);
    if ids.is_empty() {
        warnings.push(Warning::NoScope);
        return Scope::default();
    }
    let (include, except) = match ids.iter().position(|id| id == "EXCL") {
        Some(at) => (&ids[..at], ids[at + 1..].to_vec()),
        None => (&ids[..], Vec::new()),
    };
    Scope {
        all: include.iter().any(|id| id == "ALL"),
        airports: include.iter().filter(|id| *id != "ALL").cloned().collect(),
        except,
    }
}

/// An MIT clause: the value, its spacing and an alternate clause.
struct Mit {
    text: String,
    miles: u16,
    spacing: Option<Spacing>,
    alt: Option<AltMit>,
}

/// The right side of `via`, before the facility pair.
struct Fields {
    fixes: Fixes,
    tags: Vec<Tag>,
    window: Option<Window>,
    mit: Option<Mit>,
    /// `CANCEL [ALL] MIT` as written.
    cancel: Option<String>,
    /// A single `HHMM`.
    time: Option<String>,
    reroute: Option<String>,
    /// `STOP` after the fixes, as written.
    stop: Option<String>,
    /// `CFR`, as written.
    cfr: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Mit,
    Window,
    Time,
    Cancel,
    Reroute,
    Stop,
    Cfr,
    Tag,
}

/// An `HHMM-HHMM` window at `tokens[at]`, also written with spaces around
/// the dash (`0000 - 0300`, `0030- 0300`): the text as written (for
/// warnings) and the index after it.
fn window_at(tokens: &[&str], at: usize) -> Option<(String, usize)> {
    let text = |end: usize| {
        let words: Vec<&str> = tokens[at..end].iter().map(|t| core(t)).collect();
        (words.join(" "), end)
    };
    let first = core(tokens[at]);
    if first
        .split_once('-')
        .is_some_and(|(start, end)| is_hhmm(start) && is_hhmm(end))
    {
        return Some(text(at + 1));
    }
    let second = tokens.get(at + 1).map(|t| core(t));
    if let Some(start) = first.strip_suffix('-')
        && is_hhmm(start)
        && second.is_some_and(is_hhmm)
    {
        return Some(text(at + 2));
    }
    if !is_hhmm(first) {
        return None;
    }
    if let Some(end) = second.and_then(|t| t.strip_prefix('-'))
        && is_hhmm(end)
    {
        return Some(text(at + 2));
    }
    (second == Some("-") && tokens.get(at + 2).is_some_and(|t| is_hhmm(core(t))))
        .then(|| text(at + 3))
}

/// What starts at `tokens[at]`, if it isn't a fix or an unknown word.
fn field_at(tokens: &[&str], at: usize) -> Option<Field> {
    let text = core(tokens[at]);
    if mit_value(tokens, at).is_some() {
        Some(Field::Mit)
    } else if window_at(tokens, at).is_some() {
        Some(Field::Window)
    } else if is_hhmm(text) {
        Some(Field::Time)
    } else if text.eq_ignore_ascii_case("CANCEL") {
        Some(Field::Cancel)
    } else if text.eq_ignore_ascii_case("RRTE") {
        Some(Field::Reroute)
    } else if text.eq_ignore_ascii_case("STOP") {
        Some(Field::Stop)
    } else if text.eq_ignore_ascii_case("CFR") {
        Some(Field::Cfr)
    } else if text
        .split_once(':')
        .is_some_and(|(key, _)| !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        Some(Field::Tag)
    } else {
        None
    }
}

/// `40 MIT` or `40MIT` at `tokens[at]`: the number, the index after it, and
/// whether a comma follows.
fn mit_value<'a>(tokens: &[&'a str], at: usize) -> Option<(&'a str, usize, bool)> {
    let token = tokens[at];
    let text = core(token);
    if let Some(split) = text.len().checked_sub(3)
        && let (Some(number), Some(unit)) = (text.get(..split), text.get(split..))
        && unit.eq_ignore_ascii_case("MIT")
        && is_digits(number)
    {
        return Some((number, at + 1, token.ends_with(',')));
    }
    let next = tokens.get(at + 1)?;
    (is_digits(text) && !token.ends_with(',') && eq(next, "MIT"))
        .then(|| (text, at + 2, next.ends_with(',')))
}

/// One MIT clause from `tokens[at]`: the value, `AS ONE`/`PER ...`, then any
/// other words up to the next field or comma.
struct Clause {
    text: String,
    miles: Option<u16>,
    spacing: Vec<String>,
    words: Vec<String>,
    comma: bool,
    end: usize,
}

fn mit_clause(tokens: &[&str], at: usize, warnings: &mut Vec<Warning>) -> Option<Clause> {
    let (number, mut next, mut comma) = mit_value(tokens, at)?;
    let miles = number.parse::<u16>().ok();
    if miles.is_none() {
        warnings.push(Warning::BadNumber {
            text: number.to_string(),
        });
    }
    let mut spacing = Vec::new();
    if !comma && let Some(first) = tokens.get(next) {
        if eq(first, "AS")
            && !first.ends_with(',')
            && let Some(second) = tokens.get(next + 1)
            && eq(second, "ONE")
        {
            spacing = vec!["AS".to_string(), "ONE".to_string()];
            comma = second.ends_with(',');
            next += 2;
        } else if eq(first, "PER") {
            spacing.push("PER".to_string());
            comma = first.ends_with(',');
            next += 1;
            while !comma
                && next < tokens.len()
                && field_at(tokens, next).is_none()
                && is_word(tokens[next])
                && !["IF", "VIA", "MIT", "AS"]
                    .iter()
                    .any(|w| eq(tokens[next], w))
            {
                spacing.push(upper(tokens[next]));
                comma = tokens[next].ends_with(',');
                next += 1;
            }
        }
    }
    let mut words = Vec::new();
    while !comma && next < tokens.len() && field_at(tokens, next).is_none() && is_word(tokens[next])
    {
        words.push(upper(tokens[next]));
        comma = tokens[next].ends_with(',');
        next += 1;
    }
    Some(Clause {
        text: tokens[at..next].join(" "),
        miles,
        spacing,
        words,
        comma,
        end: next,
    })
}

fn spacing_from(words: &[String]) -> Option<Spacing> {
    if words.is_empty() {
        return None;
    }
    Some(match words.join(" ").as_str() {
        "AS ONE" => Spacing::AsOne,
        "PER STREAM" => Spacing::PerStream,
        "PER FIX" => Spacing::PerFix,
        "PER ROUTE" => Spacing::PerRoute,
        "PER TRANSITION" => Spacing::PerTransition,
        "PER ARRIVAL" => Spacing::PerArrival,
        "PER ARR GATE" => Spacing::PerArrGate,
        other => Spacing::Other(other.to_string()),
    })
}

/// A clause as an alternate: its miles, and everything after them as the condition.
fn alt_from(clause: &Clause) -> Option<AltMit> {
    let condition: Vec<&str> = clause
        .spacing
        .iter()
        .chain(&clause.words)
        .map(String::as_str)
        .collect();
    clause.miles.map(|miles| AltMit {
        miles,
        condition: (!condition.is_empty()).then(|| condition.join(" ")),
    })
}

/// Read the right side of `via`. Tags, the window and the MIT clauses can
/// stand in any order; what comes before the first of them is the fix list.
/// Without `via` (`TPA DEPS TO MCO CFR ...`) there are no fixes: every fix.
fn parse_fields(
    tokens: &[&str],
    via: bool,
    anchor: DateTime<Utc>,
    warnings: &mut Vec<Warning>,
) -> Fields {
    let mut fields = Fields {
        fixes: Fixes::All,
        tags: Vec::new(),
        window: None,
        mit: None,
        cancel: None,
        time: None,
        reroute: None,
        stop: None,
        cfr: None,
    };
    let mut fixes: Vec<&str> = Vec::new();
    let mut in_fixes = true;
    // runs of words that aren't fixes or fields: (index after the run, words)
    let mut unread: Vec<(usize, Vec<&str>)> = Vec::new();
    let mut at = 0;
    while at < tokens.len() {
        let token = tokens[at];
        let Some(field) = field_at(tokens, at) else {
            if in_fixes {
                fixes.push(token);
            } else {
                match unread.last_mut() {
                    Some((end, words)) if *end == at => {
                        words.push(token);
                        *end = at + 1;
                    }
                    _ => unread.push((at + 1, vec![token])),
                }
            }
            at += 1;
            continue;
        };
        in_fixes = false;
        let text = core(token);
        at = match field {
            Field::Mit => {
                let Some(clause) = mit_clause(tokens, at, warnings) else {
                    at += 1;
                    continue;
                };
                let mut end = clause.end;
                let second = if clause.comma {
                    mit_clause(tokens, end, warnings)
                } else {
                    None
                };
                if let Some(second) = &second {
                    end = second.end;
                }
                match (&mut fields.mit, clause.miles) {
                    (None, Some(miles)) => {
                        if !clause.words.is_empty() {
                            warnings.push(Warning::UnreadText {
                                text: clause.words.join(" "),
                            });
                        }
                        fields.mit = Some(Mit {
                            text: tokens[at..end].join(" "),
                            miles,
                            spacing: spacing_from(&clause.spacing),
                            alt: second.as_ref().and_then(alt_from),
                        });
                    }
                    // a second clause without the comma
                    (Some(mit), Some(_)) if mit.alt.is_none() && second.is_none() => {
                        mit.alt = alt_from(&clause);
                        mit.text = format!("{} {}", mit.text, clause.text);
                    }
                    _ => warnings.push(Warning::UnreadText {
                        text: tokens[at..end].join(" "),
                    }),
                }
                end
            }
            Field::Window => {
                let Some((text, end)) = window_at(tokens, at) else {
                    at += 1;
                    continue;
                };
                if fields.window.is_some() {
                    warnings.push(Warning::ExtraWindow { text });
                } else {
                    // read and kept without the spaces around the dash
                    fields.window = resolve_window(&text.replace(' ', ""), anchor);
                    if fields.window.is_none() {
                        warnings.push(Warning::BadTime { text });
                    }
                }
                end
            }
            Field::Stop | Field::Cfr => {
                let slot = match field {
                    Field::Stop => &mut fields.stop,
                    _ => &mut fields.cfr,
                };
                if slot.is_some() {
                    warnings.push(Warning::UnreadText {
                        text: text.to_string(),
                    });
                } else {
                    *slot = Some(text.to_string());
                }
                at + 1
            }
            Field::Time => {
                if fields.time.is_some() {
                    warnings.push(Warning::UnreadText {
                        text: text.to_string(),
                    });
                } else {
                    if parse_hhmm(text).is_none() {
                        warnings.push(Warning::BadTime {
                            text: text.to_string(),
                        });
                    }
                    fields.time = Some(text.to_string());
                }
                at + 1
            }
            Field::Cancel => {
                let mut end = at + 1;
                for keyword in ["ALL", "MIT"] {
                    if tokens.get(end).is_some_and(|t| eq(t, keyword)) {
                        end += 1;
                    }
                }
                let words = tokens[at..end].join(" ");
                if fields.cancel.is_some() {
                    warnings.push(Warning::UnreadText { text: words });
                } else {
                    fields.cancel = Some(words);
                }
                end
            }
            Field::Reroute => {
                let mut end = at + 1;
                if tokens.get(end).is_some_and(|t| eq(t, "VIA")) {
                    end += 1;
                }
                let start = end;
                while end < tokens.len() && field_at(tokens, end).is_none() {
                    end += 1;
                }
                let route = tokens[start..end].join(" ").to_ascii_uppercase();
                if fields.reroute.is_some() || route.is_empty() {
                    warnings.push(Warning::UnreadText {
                        text: tokens[at..end].join(" "),
                    });
                } else {
                    fields.reroute = Some(route);
                }
                end
            }
            Field::Tag => {
                let (key, value) = text.split_once(':').unwrap_or((text, ""));
                let key = key.to_ascii_uppercase();
                if !value.is_empty() {
                    fields.tags.push(Tag {
                        key,
                        value: value.to_ascii_uppercase(),
                    });
                    at + 1
                } else if let Some(next) = tokens.get(at + 1)
                    && field_at(tokens, at + 1).is_none()
                    && is_word(next)
                {
                    // `EXCL: PROPS`
                    fields.tags.push(Tag {
                        key,
                        value: upper(next),
                    });
                    at + 2
                } else {
                    warnings.push(Warning::EmptyTag { key: key.clone() });
                    fields.tags.push(Tag {
                        key,
                        value: String::new(),
                    });
                    at + 1
                }
            }
        };
    }
    for (_, words) in unread {
        warnings.push(Warning::UnreadText {
            text: words.join(" "),
        });
    }
    let fixes = fix_list(&fixes);
    fields.fixes = if fixes.is_empty() && !via {
        Fixes::All
    } else if fixes.is_empty() {
        warnings.push(Warning::NoFixes);
        Fixes::List(Vec::new())
    } else if fixes == ["ALL"] {
        Fixes::All
    } else {
        Fixes::List(fixes)
    };
    fields
}

/// `ATL VMC ARR:26R,27L DEP:26L,27R AAR(Strat):76 AAR Adjustment:OTHER ADR:76`.
fn parse_config(tokens: &[&str], warnings: &mut Vec<Warning>) -> AirportConfig {
    let mut config = AirportConfig::default();
    let mut rest = tokens;
    match rest.first() {
        Some(airport) if !airport.contains(':') => {
            config.airport = airport.to_ascii_uppercase();
            rest = &rest[1..];
        }
        _ => warnings.push(Warning::NoAirport),
    }
    match rest.first() {
        Some(weather) if !weather.contains(':') => {
            config.weather = Some(weather.to_string());
            rest = &rest[1..];
        }
        _ => warnings.push(Warning::NoWeather),
    }

    // words without a colon start the next key (`AAR Adjustment:OTHER`)
    let mut pending: Vec<&str> = Vec::new();
    let mut at = 0;
    while at < rest.len() {
        let token = rest[at];
        at += 1;
        let Some((key, value)) = token.split_once(':') else {
            pending.push(token);
            continue;
        };
        let mut value = value;
        if value.is_empty()
            && let Some(next) = rest.get(at)
            && !next.contains(':')
        {
            value = next;
            at += 1;
        }
        let key = if pending.is_empty() {
            key.to_string()
        } else if is_config_key(key) {
            warnings.push(Warning::UnreadText {
                text: pending.join(" "),
            });
            key.to_string()
        } else {
            format!("{} {key}", pending.join(" "))
        };
        pending.clear();
        config_item(&mut config, &key, value, warnings);
    }
    if !pending.is_empty() {
        warnings.push(Warning::UnreadText {
            text: pending.join(" "),
        });
    }
    config
}

fn is_config_key(key: &str) -> bool {
    let key = key.to_ascii_uppercase();
    ["ARR", "DEP", "AAR", "ADR"].contains(&key.as_str())
        || (key.starts_with("AAR(") && key.ends_with(')'))
}

fn config_item(config: &mut AirportConfig, key: &str, value: &str, warnings: &mut Vec<Warning>) {
    let runways = |value: &str| {
        value
            .split([',', '/'])
            .filter(|rwy| !rwy.is_empty())
            .map(|rwy| rwy.to_ascii_uppercase())
            .collect::<Vec<_>>()
    };
    let mut number = |value: &str| {
        let number = value.parse::<u16>().ok();
        if number.is_none() {
            warnings.push(Warning::BadNumber {
                text: value.to_string(),
            });
        }
        number
    };
    let upper_key = key.to_ascii_uppercase();
    let aar_label = upper_key
        .strip_prefix("AAR(")
        .and_then(|label| label.strip_suffix(')'))
        .map(|_| key[4..key.len() - 1].to_string());
    match upper_key.as_str() {
        "ARR" if config.arr.is_empty() => config.arr = runways(value),
        "DEP" if config.dep.is_empty() => config.dep = runways(value),
        "ADR" if config.adr.is_none() => match number(value) {
            Some(adr) => config.adr = Some(adr),
            None => config.extra.push((key.to_string(), value.to_string())),
        },
        "AAR" if config.aar.is_none() => match number(value) {
            Some(aar) => config.aar = Some(aar),
            None => config.extra.push((key.to_string(), value.to_string())),
        },
        _ if aar_label.is_some() && config.aar.is_none() => match number(value) {
            Some(aar) => {
                config.aar = Some(aar);
                config.aar_label = aar_label;
            }
            None => config.extra.push((key.to_string(), value.to_string())),
        },
        _ => config.extra.push((key.to_string(), value.to_string())),
    }
}

/// A stored post, parsed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Post {
    pub message_id: String,
    /// When the original was posted (see [`anchor_time`]).
    pub posted_at: DateTime<Utc>,
    pub parsed: ParsedMessage,
}

impl Post {
    /// Parse a stored message. A deleted message keeps its row but has no entries.
    pub fn from_row(row: &NtmlMessage) -> Self {
        let posted_at = anchor_time(row.source_message_id.as_deref(), row.posted_at);
        let parsed = if row.deleted_at.is_some() {
            ParsedMessage {
                deleted: true,
                entries: Vec::new(),
            }
        } else {
            parse_message(&row.content, posted_at)
        };
        Self {
            message_id: row.message_id.clone(),
            posted_at,
            parsed,
        }
    }
}

/// Posts oldest first. Ids are compared as numbers.
fn chronological(posts: &[Post]) -> Vec<&Post> {
    let mut posts: Vec<&Post> = posts.iter().collect();
    posts.sort_by(|a, b| {
        (a.posted_at, a.message_id.len(), &a.message_id).cmp(&(
            b.posted_at,
            b.message_id.len(),
            &b.message_id,
        ))
    });
    posts
}

/// One line of the full log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LogLine {
    pub message_id: String,
    pub posted_at: DateTime<Utc>,
    pub deleted: bool,
    /// `None` for a deleted post.
    pub entry: Option<Entry>,
}

/// Every entry of every post, oldest first, with a line for each deleted post.
pub fn full_log(posts: &[Post]) -> Vec<LogLine> {
    let mut lines = Vec::new();
    for post in chronological(posts) {
        let line = |entry| LogLine {
            message_id: post.message_id.clone(),
            posted_at: post.posted_at,
            deleted: post.parsed.deleted,
            entry,
        };
        if post.parsed.deleted {
            lines.push(line(None));
        }
        lines.extend(post.parsed.entries.iter().cloned().map(Some).map(line));
    }
    lines
}

/// Where a board item comes from.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct EntryId {
    pub message_id: String,
    pub block: u16,
    pub line: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LegStatus {
    Upcoming,
    Active,
    /// The window ended.
    Expired,
    Cancelled,
    /// A later post replaced it while that one is in effect.
    Superseded,
    /// A stop that a resume ended.
    Resumed,
}

/// One provider's part of a restriction (or of a resume's MIT value).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RestrictionLeg {
    pub entry: EntryId,
    pub posted_at: DateTime<Utc>,
    pub raw: String,
    /// From a `RESUME` line with an MIT value.
    pub resumed: bool,
    /// See [`Restriction::origin`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    pub scope: Scope,
    pub fixes: Fixes,
    pub miles: u16,
    pub spacing: Option<Spacing>,
    pub alt: Option<AltMit>,
    pub tags: Vec<Tag>,
    pub requester: Option<String>,
    pub provider: Option<String>,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    /// The window as written; `None` if the line has none (see [`NO_WINDOW_MAX`]).
    pub window: Option<String>,
    pub status: LegStatus,
    /// The cancel or the restriction that ended or replaced it.
    pub ended_by: Option<EntryId>,
    #[serde(skip)]
    order: usize,
}

/// One provider's part of a stop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StopLeg {
    pub entry: EntryId,
    pub posted_at: DateTime<Utc>,
    pub raw: String,
    pub origin: Option<String>,
    pub scope: Scope,
    pub fixes: Fixes,
    pub reroute: Option<String>,
    pub tags: Vec<Tag>,
    pub requester: Option<String>,
    pub provider: Option<String>,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub window: Option<String>,
    pub status: LegStatus,
    /// The resume that ended it.
    pub ended_by: Option<EntryId>,
    #[serde(skip)]
    order: usize,
}

/// One provider's part of a call for release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CfrLeg {
    pub entry: EntryId,
    pub posted_at: DateTime<Utc>,
    pub raw: String,
    pub origin: Option<String>,
    pub scope: Scope,
    pub fixes: Fixes,
    pub tags: Vec<Tag>,
    pub requester: Option<String>,
    pub provider: Option<String>,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub window: Option<String>,
    pub status: LegStatus,
    /// The call for release that replaced it.
    pub ended_by: Option<EntryId>,
    #[serde(skip)]
    order: usize,
}

/// A delay report from the last [`NOTE_SHOWN_FOR`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BoardDelay {
    pub entry: EntryId,
    pub posted_at: DateTime<Utc>,
    pub raw: String,
    pub delay: Delay,
}

/// The newest config of an airport.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BoardConfig {
    pub entry: EntryId,
    pub posted_at: DateTime<Utc>,
    pub raw: String,
    pub config: AirportConfig,
    /// Older than [`CONFIG_STALE_AFTER`].
    pub stale: bool,
}

/// A note from the last [`NOTE_SHOWN_FOR`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BoardNote {
    pub entry: EntryId,
    pub posted_at: DateTime<Utc>,
    pub raw: String,
    pub text: String,
    pub facilities: Option<FacilityPair>,
}

/// What the log says at a given moment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Board {
    /// Newest per airport, sorted by airport.
    pub configs: Vec<BoardConfig>,
    /// Every leg of every restriction posted so far, in posting order, with
    /// its status; the display picks which statuses to show.
    pub restrictions: Vec<RestrictionLeg>,
    pub stops: Vec<StopLeg>,
    /// Calls for release, like `restrictions`.
    pub cfrs: Vec<CfrLeg>,
    /// Newest first.
    pub delays: Vec<BoardDelay>,
    /// Newest first.
    pub notes: Vec<BoardNote>,
}

/// Each requester with each provider; one leg with neither if there's no pair.
fn legs_of(facilities: Option<&FacilityPair>) -> Vec<(Option<String>, Option<String>)> {
    let Some(pair) = facilities else {
        return vec![(None, None)];
    };
    pair.requesters()
        .flat_map(|requester| {
            let providers: Vec<Option<String>> = if pair.providers.is_empty() {
                vec![None]
            } else {
                pair.providers.iter().cloned().map(Some).collect()
            };
            providers
                .into_iter()
                .map(move |provider| (Some(requester.to_string()), provider))
        })
        .collect()
}

fn same_set(a: &[String], b: &[String]) -> bool {
    a.iter().collect::<HashSet<_>>() == b.iter().collect::<HashSet<_>>()
}

fn subset(a: &[String], b: &[String]) -> bool {
    !a.is_empty() && a.iter().all(|id| b.contains(id))
}

fn same_scope(a: &Scope, b: &Scope) -> bool {
    a.all == b.all && same_set(&a.airports, &b.airports) && same_set(&a.except, &b.except)
}

fn same_fixes(a: &Fixes, b: &Fixes) -> bool {
    match (a, b) {
        (Fixes::All, Fixes::All) => true,
        (Fixes::List(a), Fixes::List(b)) => same_set(a, b),
        _ => false,
    }
}

/// Whether a cancel's destination covers a leg's: the same, `ALL`, a list
/// that holds all of the leg's airports, or `ALL EXCL` leaving them all in.
fn scope_covers(cancel: &Scope, leg: &Scope) -> bool {
    if same_scope(cancel, leg) {
        return true;
    }
    if cancel.all {
        return cancel.except.is_empty()
            || (!leg.all && !leg.airports.iter().any(|id| cancel.except.contains(id)));
    }
    !leg.all && leg.except.is_empty() && subset(&leg.airports, &cancel.airports)
}

fn fixes_cover(cancel: &Fixes, leg: &Fixes) -> bool {
    match (cancel, leg) {
        (Fixes::All, _) => true,
        (Fixes::List(cancel), Fixes::List(leg)) => subset(leg, cancel),
        (Fixes::List(_), Fixes::All) => false,
    }
}

/// Whether a pair (of a cancel or resume) covers a leg's requester (any of
/// the pair's requesters) and provider.
fn pair_covers(
    pair: Option<&FacilityPair>,
    requester: Option<&str>,
    provider: Option<&str>,
) -> bool {
    let Some(pair) = pair else {
        return false;
    };
    pair.requesters().any(|r| requester == Some(r))
        && pair
            .providers
            .iter()
            .any(|p| p == "ALL" || Some(p.as_str()) == provider)
}

/// A cancel without an origin covers every origin, so it also ends
/// `CLT DEPS TO MCO via ...`, which is CLT departures only (the owner,
/// 2026-12-13); a cancel with an origin covers that origin only. See the
/// test `a_cancel_with_an_origin`.
fn origin_covers(cancel: Option<&str>, leg: Option<&str>) -> bool {
    cancel.is_none() || cancel == leg
}

fn overlaps(
    a_start: DateTime<Utc>,
    a_end: DateTime<Utc>,
    b_start: DateTime<Utc>,
    b_end: DateTime<Utc>,
) -> bool {
    a_start < b_end && b_start < a_end
}

/// What the supersede rule compares between two legs of the same kind.
struct LegKey<'a> {
    order: usize,
    entry: &'a EntryId,
    posted_at: DateTime<Utc>,
    origin: Option<&'a str>,
    scope: &'a Scope,
    fixes: &'a Fixes,
    requester: Option<&'a str>,
    provider: Option<&'a str>,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
}

impl RestrictionLeg {
    fn key(&self) -> LegKey<'_> {
        LegKey {
            order: self.order,
            entry: &self.entry,
            posted_at: self.posted_at,
            origin: self.origin.as_deref(),
            scope: &self.scope,
            fixes: &self.fixes,
            requester: self.requester.as_deref(),
            provider: self.provider.as_deref(),
            start: self.start,
            end: self.end,
        }
    }
}

impl CfrLeg {
    fn key(&self) -> LegKey<'_> {
        LegKey {
            order: self.order,
            entry: &self.entry,
            posted_at: self.posted_at,
            origin: self.origin.as_deref(),
            scope: &self.scope,
            fixes: &self.fixes,
            requester: self.requester.as_deref(),
            provider: self.provider.as_deref(),
            start: self.start,
            end: self.end,
        }
    }
}

/// The newest later leg (of another post) in effect at `now` for the same
/// origin, destination, fixes, requester and provider, with an overlapping
/// window: the one that replaces `leg`.
fn superseded_by(later: &[LegKey], leg: &LegKey, now: DateTime<Utc>) -> Option<EntryId> {
    later
        .iter()
        .rev()
        .find(|newer| {
            newer.order > leg.order
                && newer.entry.message_id != leg.entry.message_id
                && newer.origin == leg.origin
                && same_scope(newer.scope, leg.scope)
                && same_fixes(newer.fixes, leg.fixes)
                && newer.requester == leg.requester
                && newer.provider == leg.provider
                && overlaps(newer.start, newer.end, leg.start, leg.end)
                && newer.start.max(newer.posted_at) <= now
                && now < newer.end
        })
        .map(|newer| newer.entry.clone())
}

/// Fold the posts, oldest first, into what is in effect at `now`. Posts
/// from after `now` are left out.
///
/// - A restriction is split into one leg per provider (and per requester,
///   when the pair names several).
/// - A cancel ends every earlier restriction leg it matches on origin (a
///   cancel without one matches every origin), destination (or `ALL`), fixes
///   (or `ALL`), requester (any of its requesters), and provider (or `ALL`).
///   It doesn't end a stop or a call for release.
/// - A restriction in a later post replaces a leg with the same origin,
///   destination, fixes, requester and provider if their windows overlap,
///   while it is in effect. Lines of the same post never replace each other.
/// - A stop is in effect for its window, or until a resume with the same
///   destination, fixes and pair takes effect.
/// - A call for release is in effect for its window; a later one replaces it
///   like a restriction replaces a restriction.
/// - Without a window, a restriction, stop or call for release is in effect
///   from its post for at most [`NO_WINDOW_MAX`]. A resume's MIT value is in
///   effect from its time for the same length.
/// - The newest config per airport, stale after [`CONFIG_STALE_AFTER`].
/// - Delays and notes from the last [`NOTE_SHOWN_FOR`].
pub fn board(posts: &[Post], now: DateTime<Utc>) -> Board {
    struct Ending<'a> {
        order: usize,
        id: EntryId,
        at: DateTime<Utc>,
        origin: Option<&'a str>,
        scope: &'a Scope,
        fixes: &'a Fixes,
        facilities: Option<&'a FacilityPair>,
    }

    let mut out = Board::default();
    let mut cancels: Vec<Ending> = Vec::new();
    let mut resumes: Vec<Ending> = Vec::new();
    let mut configs: Vec<BoardConfig> = Vec::new();
    let posts = chronological(posts);
    let entries = posts
        .iter()
        .filter(|post| post.posted_at <= now)
        .flat_map(|post| post.parsed.entries.iter().map(move |entry| (*post, entry)));

    for (order, (post, entry)) in entries.enumerate() {
        let id = EntryId {
            message_id: post.message_id.clone(),
            block: entry.block,
            line: entry.line,
        };
        let open_ended = |from: DateTime<Utc>| (from, from + NO_WINDOW_MAX);
        match &entry.kind {
            EntryKind::Config(config) => {
                configs.retain(|c| !c.config.airport.eq_ignore_ascii_case(&config.airport));
                configs.push(BoardConfig {
                    entry: id,
                    posted_at: post.posted_at,
                    raw: entry.raw.clone(),
                    config: config.clone(),
                    stale: now - post.posted_at > CONFIG_STALE_AFTER,
                });
            }
            EntryKind::Restriction(restriction) => {
                let (start, end) = match &restriction.window {
                    Some(window) => (window.start, window.end),
                    None => open_ended(post.posted_at),
                };
                for (requester, provider) in legs_of(entry.facilities.as_ref()) {
                    out.restrictions.push(RestrictionLeg {
                        entry: id.clone(),
                        posted_at: post.posted_at,
                        raw: entry.raw.clone(),
                        resumed: false,
                        origin: restriction.origin.clone(),
                        scope: restriction.scope.clone(),
                        fixes: restriction.fixes.clone(),
                        miles: restriction.miles,
                        spacing: restriction.spacing.clone(),
                        alt: restriction.alt.clone(),
                        tags: restriction.tags.clone(),
                        requester,
                        provider,
                        start,
                        end,
                        window: restriction.window.as_ref().map(|w| w.text.clone()),
                        status: LegStatus::Active,
                        ended_by: None,
                        order,
                    });
                }
            }
            EntryKind::Resume(resume) => {
                // takes effect at its time, but not before it was posted
                let at = resume.from.unwrap_or(post.posted_at).max(post.posted_at);
                resumes.push(Ending {
                    order,
                    id: id.clone(),
                    at,
                    origin: None,
                    scope: &resume.scope,
                    fixes: &resume.fixes,
                    facilities: entry.facilities.as_ref(),
                });
                if let Some(miles) = resume.miles {
                    let (start, end) = open_ended(at);
                    for (requester, provider) in legs_of(entry.facilities.as_ref()) {
                        out.restrictions.push(RestrictionLeg {
                            entry: id.clone(),
                            posted_at: post.posted_at,
                            raw: entry.raw.clone(),
                            resumed: true,
                            origin: None,
                            scope: resume.scope.clone(),
                            fixes: resume.fixes.clone(),
                            miles,
                            spacing: resume.spacing.clone(),
                            alt: resume.alt.clone(),
                            tags: resume.tags.clone(),
                            requester,
                            provider,
                            start,
                            end,
                            window: None,
                            status: LegStatus::Active,
                            ended_by: None,
                            order,
                        });
                    }
                }
            }
            EntryKind::Stop(stop) => {
                let (start, end) = match &stop.window {
                    Some(window) => (window.start, window.end),
                    None => open_ended(post.posted_at),
                };
                for (requester, provider) in legs_of(entry.facilities.as_ref()) {
                    out.stops.push(StopLeg {
                        entry: id.clone(),
                        posted_at: post.posted_at,
                        raw: entry.raw.clone(),
                        origin: stop.origin.clone(),
                        scope: stop.scope.clone(),
                        fixes: stop.fixes.clone(),
                        reroute: stop.reroute.clone(),
                        tags: stop.tags.clone(),
                        requester,
                        provider,
                        start,
                        end,
                        window: stop.window.as_ref().map(|w| w.text.clone()),
                        status: LegStatus::Active,
                        ended_by: None,
                        order,
                    });
                }
            }
            EntryKind::Cfr(cfr) => {
                let (start, end) = match &cfr.window {
                    Some(window) => (window.start, window.end),
                    None => open_ended(post.posted_at),
                };
                for (requester, provider) in legs_of(entry.facilities.as_ref()) {
                    out.cfrs.push(CfrLeg {
                        entry: id.clone(),
                        posted_at: post.posted_at,
                        raw: entry.raw.clone(),
                        origin: cfr.origin.clone(),
                        scope: cfr.scope.clone(),
                        fixes: cfr.fixes.clone(),
                        tags: cfr.tags.clone(),
                        requester,
                        provider,
                        start,
                        end,
                        window: cfr.window.as_ref().map(|w| w.text.clone()),
                        status: LegStatus::Active,
                        ended_by: None,
                        order,
                    });
                }
            }
            EntryKind::Cancel(cancel) => cancels.push(Ending {
                order,
                id,
                at: post.posted_at,
                origin: cancel.origin.as_deref(),
                scope: &cancel.scope,
                fixes: &cancel.fixes,
                facilities: entry.facilities.as_ref(),
            }),
            EntryKind::Delay(delay) => {
                if now - post.posted_at < NOTE_SHOWN_FOR {
                    out.delays.push(BoardDelay {
                        entry: id,
                        posted_at: post.posted_at,
                        raw: entry.raw.clone(),
                        delay: delay.clone(),
                    });
                }
            }
            EntryKind::Note(note) => {
                if now - post.posted_at < NOTE_SHOWN_FOR {
                    out.notes.push(BoardNote {
                        entry: id,
                        posted_at: post.posted_at,
                        raw: entry.raw.clone(),
                        text: note.text.clone(),
                        facilities: entry.facilities.clone(),
                    });
                }
            }
        }
    }

    let by_time = |start: DateTime<Utc>| {
        if now < start {
            LegStatus::Upcoming
        } else {
            LegStatus::Active
        }
    };
    let mut statuses = Vec::with_capacity(out.restrictions.len());
    let keys: Vec<LegKey> = out.restrictions.iter().map(RestrictionLeg::key).collect();
    for (leg, key) in out.restrictions.iter().zip(&keys) {
        let requester = leg.requester.as_deref();
        let provider = leg.provider.as_deref();
        let cancel = cancels.iter().find(|cancel| {
            cancel.order > leg.order
                && origin_covers(cancel.origin, leg.origin.as_deref())
                && scope_covers(cancel.scope, &leg.scope)
                && fixes_cover(cancel.fixes, &leg.fixes)
                && pair_covers(cancel.facilities, requester, provider)
        });
        statuses.push(
            if let Some(cancel) = cancel
                && cancel.at < leg.end
            {
                (LegStatus::Cancelled, Some(cancel.id.clone()))
            } else if now >= leg.end {
                (LegStatus::Expired, None)
            } else {
                match superseded_by(&keys, key, now) {
                    Some(newer) => (LegStatus::Superseded, Some(newer)),
                    None => (by_time(leg.start), None),
                }
            },
        );
    }
    for (leg, (status, ended_by)) in out.restrictions.iter_mut().zip(statuses) {
        leg.status = status;
        leg.ended_by = ended_by;
    }
    let mut statuses = Vec::with_capacity(out.cfrs.len());
    let keys: Vec<LegKey> = out.cfrs.iter().map(CfrLeg::key).collect();
    for (leg, key) in out.cfrs.iter().zip(&keys) {
        statuses.push(if now >= leg.end {
            (LegStatus::Expired, None)
        } else {
            match superseded_by(&keys, key, now) {
                Some(newer) => (LegStatus::Superseded, Some(newer)),
                None => (by_time(leg.start), None),
            }
        });
    }
    for (leg, (status, ended_by)) in out.cfrs.iter_mut().zip(statuses) {
        leg.status = status;
        leg.ended_by = ended_by;
    }
    for stop in &mut out.stops {
        let requester = stop.requester.as_deref();
        let provider = stop.provider.as_deref();
        let resume = resumes.iter().find(|resume| {
            resume.order > stop.order
                && same_scope(resume.scope, &stop.scope)
                && same_fixes(resume.fixes, &stop.fixes)
                && pair_covers(resume.facilities, requester, provider)
        });
        if let Some(resume) = resume
            && resume.at <= now
            && resume.at <= stop.end
        {
            stop.status = LegStatus::Resumed;
            stop.ended_by = Some(resume.id.clone());
        } else if now >= stop.end {
            stop.status = LegStatus::Expired;
        } else {
            stop.status = by_time(stop.start);
        }
    }
    configs.sort_by(|a, b| a.config.airport.cmp(&b.config.airport));
    out.configs = configs;
    out.delays.sort_by_key(|delay| Reverse(delay.posted_at));
    out.notes.sort_by_key(|note| Reverse(note.posted_at));
    out
}

/// Whether an airport id from the log (3-letter FAA, like `DEN`) is the
/// same airport as an IDS airport (ICAO, like `KDEN`). Only the contiguous
/// US `K` prefix is mapped, which covers every IDS airport.
pub fn same_airport(log_id: &str, icao: &str) -> bool {
    let (log_id, icao) = (log_id.trim(), icao.trim());
    log_id.eq_ignore_ascii_case(icao)
        || (icao.len() == 4
            && log_id.len() == 3
            && icao.starts_with(['K', 'k'])
            && icao[1..].eq_ignore_ascii_case(log_id))
}

/// The board for some facilities: legs where one of them is the requester or
/// the provider (a provider of `ALL` includes them), configs of the given
/// IDS airports (ICAO ids), delays one of them reports or for one of those
/// airports, and every recent note.
pub fn facility_board(board: &Board, facilities: &[&str], ids_airports: &[&str]) -> Board {
    let ours = |id: Option<&String>| {
        id.is_some_and(|id| facilities.iter().any(|f| f.eq_ignore_ascii_case(id)))
    };
    let involved = |requester: Option<&String>, provider: Option<&String>| {
        ours(requester) || ours(provider) || provider.is_some_and(|p| p == "ALL")
    };
    let ids_airport = |airport: &str| ids_airports.iter().any(|icao| same_airport(airport, icao));
    Board {
        configs: board
            .configs
            .iter()
            .filter(|c| ids_airport(&c.config.airport))
            .cloned()
            .collect(),
        cfrs: board
            .cfrs
            .iter()
            .filter(|leg| involved(leg.requester.as_ref(), leg.provider.as_ref()))
            .cloned()
            .collect(),
        delays: board
            .delays
            .iter()
            .filter(|d| ours(Some(&d.delay.facility)) || ids_airport(&d.delay.airport))
            .cloned()
            .collect(),
        restrictions: board
            .restrictions
            .iter()
            .filter(|leg| involved(leg.requester.as_ref(), leg.provider.as_ref()))
            .cloned()
            .collect(),
        stops: board
            .stops
            .iter()
            .filter(|leg| involved(leg.requester.as_ref(), leg.provider.as_ref()))
            .cloned()
            .collect(),
        notes: board.notes.clone(),
    }
}

/// The ZDV panel: [`facility_board`] for [`ZDV_FACILITIES`].
pub fn zdv_board(board: &Board, ids_airports: &[&str]) -> Board {
    facility_board(board, &ZDV_FACILITIES, ids_airports)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use std::collections::HashMap;

    /// The complete vATCSCC #ntml history as exported on 2026-11-21: 36 posts
    /// from 2026-11-13 to 2026-11-21, one JSON object per line.
    const FIXTURE: &str = include_str!("../testdata/vatcscc-ntml-2026-11-21.jsonl");
    /// What the parser reads from the fixture, one log line per line.
    const GOLDEN: &str = "testdata/vatcscc-ntml-2026-11-21.expected.jsonl";
    /// Every post after the 2026-11-21 export (after 1573710611051839752),
    /// exported on 2026-12-12: 38 posts from 2026-11-27 to 2026-12-12, in the
    /// same format plus Discord's message flags.
    const FIXTURE_1212: &str = include_str!("../testdata/vatcscc-ntml-2026-12-12.jsonl");
    /// What the parser reads from the 2026-12-12 fixture.
    const GOLDEN_1212: &str = "testdata/vatcscc-ntml-2026-12-12.expected.jsonl";

    #[derive(Deserialize)]
    struct FixtureMessage {
        id: String,
        ts: DateTime<Utc>,
        edited_ts: Option<DateTime<Utc>>,
        src_message_id: String,
        content: String,
        /// Discord's message flags, in the 2026-12-12 export only: 2 for a
        /// post from a followed channel, plus 8 once its original is deleted.
        #[serde(default)]
        flags: Option<u64>,
    }

    fn messages_of(fixture: &str) -> Vec<FixtureMessage> {
        fixture
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn rows_of(fixture: &str) -> Vec<NtmlMessage> {
        messages_of(fixture)
            .into_iter()
            .map(|message| NtmlMessage {
                message_id: message.id,
                source_message_id: Some(message.src_message_id),
                content: message.content,
                posted_at: message.ts,
                edited_at: message.edited_ts,
                deleted_at: None,
            })
            .collect()
    }

    fn fixture_rows() -> Vec<NtmlMessage> {
        rows_of(FIXTURE)
    }

    fn fixture_posts() -> Vec<Post> {
        fixture_rows().iter().map(Post::from_row).collect()
    }

    fn posts_1212() -> Vec<Post> {
        rows_of(FIXTURE_1212).iter().map(Post::from_row).collect()
    }

    /// The entries of one post of the 2026-12-12 fixture.
    fn entries_1212(message_id: &str) -> Vec<Entry> {
        posts_1212()
            .into_iter()
            .find(|post| post.message_id == message_id)
            .unwrap()
            .parsed
            .entries
    }

    /// The one entry of the 2026-12-12 fixture whose line is `raw`, as written.
    fn line_1212(raw: &str) -> Entry {
        let mut found: Vec<Entry> = posts_1212()
            .into_iter()
            .flat_map(|post| post.parsed.entries)
            .filter(|entry| entry.raw == raw)
            .collect();
        assert_eq!(found.len(), 1, "{raw}");
        found.remove(0)
    }

    /// The entries of one fixture post.
    fn entries(message_id: &str) -> Vec<Entry> {
        fixture_posts()
            .into_iter()
            .find(|post| post.message_id == message_id)
            .unwrap()
            .parsed
            .entries
    }

    /// The entry of a one-line fixture post.
    fn only(message_id: &str) -> Entry {
        let mut entries = entries(message_id);
        assert_eq!(entries.len(), 1, "{entries:?}");
        entries.remove(0)
    }

    fn at(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
    }

    fn strings(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    fn list(ids: &[&str]) -> Fixes {
        Fixes::List(strings(ids))
    }

    fn pair(requester: &str, providers: &[&str]) -> Option<FacilityPair> {
        Some(FacilityPair {
            requester: requester.to_string(),
            more_requesters: Vec::new(),
            providers: strings(providers),
        })
    }

    fn airports(ids: &[&str]) -> Scope {
        Scope {
            all: false,
            airports: strings(ids),
            except: Vec::new(),
        }
    }

    fn tag(key: &str, value: &str) -> Tag {
        Tag {
            key: key.to_string(),
            value: value.to_string(),
        }
    }

    fn restriction(entry: &Entry) -> &Restriction {
        match &entry.kind {
            EntryKind::Restriction(restriction) => restriction,
            other => panic!("not a restriction: {other:?}"),
        }
    }

    fn config(entry: &Entry) -> &AirportConfig {
        match &entry.kind {
            EntryKind::Config(config) => config,
            other => panic!("not a config: {other:?}"),
        }
    }

    fn note_text(entry: &Entry) -> &str {
        match &entry.kind {
            EntryKind::Note(note) => &note.text,
            other => panic!("not a note: {other:?}"),
        }
    }

    fn kind_name(kind: &EntryKind) -> &'static str {
        match kind {
            EntryKind::Config(_) => "config",
            EntryKind::Restriction(_) => "restriction",
            EntryKind::Cancel(_) => "cancel",
            EntryKind::Stop(_) => "stop",
            EntryKind::Resume(_) => "resume",
            EntryKind::Cfr(_) => "cfr",
            EntryKind::Delay(_) => "delay",
            EntryKind::Note(_) => "note",
        }
    }

    /// A post that isn't in the fixture, anchored at `posted_at`.
    fn parse(content: &str) -> ParsedMessage {
        parse_message(content, at("2026-11-21T01:00:00Z"))
    }

    // 1. golden file

    /// Every entry of a fixture against its checked-in expected output.
    /// Run with `NTML_GOLDEN_UPDATE=1` to rewrite the files after a parser
    /// change, then review the diff line by line.
    fn check_golden(fixture: &str, golden: &str) {
        let posts: Vec<Post> = rows_of(fixture).iter().map(Post::from_row).collect();
        let actual: Vec<serde_json::Value> = full_log(&posts)
            .iter()
            .map(|line| serde_json::to_value(line).unwrap())
            .collect();
        let path = format!("{}/{golden}", env!("CARGO_MANIFEST_DIR"));
        if std::env::var_os("NTML_GOLDEN_UPDATE").is_some() {
            let text: String = actual.iter().map(|line| format!("{line}\n")).collect();
            std::fs::write(&path, text).unwrap();
            return;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let expected: Vec<serde_json::Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(actual.len(), expected.len());
        for (number, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
            assert_eq!(actual, expected, "line {} of {golden}", number + 1);
        }
    }

    #[test]
    fn golden_file() {
        check_golden(FIXTURE, GOLDEN);
    }

    #[test]
    fn golden_file_2026_12_12() {
        check_golden(FIXTURE_1212, GOLDEN_1212);
    }

    // 2. totals

    #[test]
    fn fixture_totals() {
        let posts = fixture_posts();
        assert_eq!(posts.len(), 36);
        assert_eq!(posts.iter().filter(|post| post.parsed.deleted).count(), 1);

        let all: Vec<&Entry> = posts.iter().flat_map(|post| &post.parsed.entries).collect();
        let mut kinds: HashMap<&str, usize> = HashMap::new();
        for entry in &all {
            *kinds.entry(kind_name(&entry.kind)).or_default() += 1;
        }
        assert_eq!(all.len(), 86);
        assert_eq!(kinds["restriction"], 68);
        assert_eq!(kinds["cancel"], 7);
        assert_eq!(kinds["config"], 5);
        assert_eq!(kinds["note"], 3);
        assert_eq!(kinds["stop"], 2);
        assert_eq!(kinds["resume"], 1);

        // no line lost: one entry per non-empty line, fences aside
        let lines: usize = fixture_rows()
            .iter()
            .filter(|row| row.content.trim() != DELETED_MARKER)
            .map(|row| {
                row.content
                    .replace("```", "\n")
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .count()
            })
            .sum();
        assert_eq!(all.len(), lines);
        assert!(all.iter().all(|entry| entry.header.is_some()));

        // 13/004, four 29/ and eight 22/ headers
        let suspect = all
            .iter()
            .filter(|entry| entry.header.as_ref().is_some_and(|h| h.suspect))
            .count();
        assert_eq!(suspect, 13);
        let warnings: Vec<&Warning> = all.iter().flat_map(|entry| &entry.warnings).collect();
        assert_eq!(warnings, [&Warning::MalformedHeader]);
    }

    // 3. edge cases

    #[test]
    fn five_blocks_with_blank_lines_between() {
        // ```13/2307 ATL via FLASK 10 MIT VOLUME:VOLUME 2359-0400 ZTL:ZDC\n13/2307 ATL via LEAVI ...```\n```13/2307 ATL via KTRYN,HLRRY ...```\n...
        let entries = entries("1570938284807299166");
        let places: Vec<(u16, u16)> = entries.iter().map(|e| (e.block, e.line)).collect();
        assert_eq!(
            places,
            [
                (0, 0),
                (0, 1),
                (1, 0),
                (2, 0),
                (2, 1),
                (2, 2),
                (3, 0),
                (3, 1),
                (3, 2),
                (3, 3),
                (4, 0)
            ]
        );
        assert_eq!(
            entries[0].raw,
            "13/2307 ATL via FLASK 10 MIT VOLUME:VOLUME 2359-0400 ZTL:ZDC"
        );
        assert_eq!(
            entries[10].raw,
            "13/2307 ATL via SHYRE 20 MIT VOLUME:VOLUME 2359-0400 ZTL:ZHU"
        );
        let providers: Vec<&str> = entries
            .iter()
            .map(|e| e.facilities.as_ref().unwrap().providers[0].as_str())
            .collect();
        assert_eq!(
            providers,
            [
                "ZDC", "ZDC", "ZID", "ZME", "ZME", "ZME", "ZJX", "ZJX", "ZJX", "ZJX", "ZHU"
            ]
        );
    }

    #[test]
    fn fences_on_their_own_lines_blank_lines_and_trailing_spaces() {
        // "```\n20/2345  PHX via SCOLE, HOGGZ ...\n...\n\n20/2345  PHX via GUP ...\n...\n\n20/2345  STOP D10 to PHX ...\n\n```"
        let entries = entries("1573484525198114820");
        let lines: Vec<u16> = entries.iter().map(|e| e.line).collect();
        assert_eq!(lines, [0, 1, 2, 3, 4, 5, 6]);
        assert!(
            entries
                .iter()
                .all(|e| e.block == 0 && e.warnings.is_empty())
        );

        // "```\n\n21/0135 PHX via SCOLE, HOGGZ 20 MIT PER STREAM, 20 MIT IF NO COMPETITION EXCL:PROPS VOLUME:VOLUME 0100-0400 ZAB:ZLA \n\n```"
        let entry = only("1573511406907695106");
        assert_eq!(
            entry.raw,
            "21/0135 PHX via SCOLE, HOGGZ 20 MIT PER STREAM, 20 MIT IF NO COMPETITION EXCL:PROPS VOLUME:VOLUME 0100-0400 ZAB:ZLA"
        );
        assert_eq!(entry.facilities, pair("ZAB", &["ZLA"]));
        assert_eq!(restriction(&entry).miles, 20);
    }

    #[test]
    fn header_typo_13_004() {
        // 13/004 ATL via CYBIL 35 MIT EXCL:PROPS VOLUME:VOLUME 0004-0300 ZID:ZAU
        let entries = entries("1570952618396614843");
        let header = entries[0].header.clone().unwrap();
        assert_eq!((header.day.as_str(), header.hhmm.as_str()), ("13", "004"));
        assert_eq!(header.time, Some(at("2026-11-13T00:04:00Z")));
        assert!(header.suspect);
        assert_eq!(entries[0].warnings, [Warning::MalformedHeader]);
        // the header never drives logic: the window is read from the post time
        let window = restriction(&entries[0]).window.clone().unwrap();
        assert_eq!(window.start, at("2026-11-14T00:04:00Z"));
        assert_eq!(window.end, at("2026-11-14T03:00:00Z"));
        assert_eq!(entries[0].facilities, pair("ZID", &["ZAU"]));
        // 14/0004 ATL via KTRYN, HLRRY 20 MIT PER ROUTE EXCL:PROPS VOLUME:VOLUME 0004-0300 ZID:ZOB
        assert!(!entries[1].header.as_ref().unwrap().suspect);
        assert!(entries[1].warnings.is_empty());
    }

    #[test]
    fn headers_29_and_22_in_a_post_from_the_15th() {
        let entries = entries("1571627131614527509");
        // 29/1700    RSW via TYNEE 15 MIT TYPE:JET VOLUME:VOLUME 0030-0400 RSW:ZMA
        let rsw = &entries[4];
        assert!(rsw.raw.starts_with("29/1700    RSW via TYNEE 15 MIT"));
        let header = rsw.header.as_ref().unwrap();
        assert_eq!(header.time, Some(at("2026-11-29T17:00:00Z")));
        assert!(header.suspect);
        let window = restriction(rsw).window.clone().unwrap();
        assert_eq!(window.start, at("2026-11-16T00:30:00Z"));
        assert_eq!(window.end, at("2026-11-16T04:00:00Z"));
        // 22/2330    FLL via TEEKY 20 MIT TYPE:JET VOLUME:VOLUME 2330-0300 ZMA:ZJX
        let fll = &entries[8];
        assert!(fll.raw.starts_with("22/2330    FLL via TEEKY 20 MIT"));
        let header = fll.header.as_ref().unwrap();
        assert_eq!(header.time, Some(at("2026-11-22T23:30:00Z")));
        assert!(header.suspect);
        let window = restriction(fll).window.clone().unwrap();
        assert_eq!(window.start, at("2026-11-15T23:30:00Z"));
        assert_eq!(window.end, at("2026-11-16T03:00:00Z"));
        // the 15/ lines of the same post are not suspect, and nothing warns
        let suspect: Vec<&str> = entries
            .iter()
            .filter(|e| e.header.as_ref().unwrap().suspect)
            .map(|e| e.header.as_ref().unwrap().day.as_str())
            .collect();
        assert_eq!(
            suspect,
            ["29"; 4]
                .iter()
                .chain(&["22"; 8])
                .copied()
                .collect::<Vec<_>>()
        );
        assert!(entries.iter().all(|e| e.warnings.is_empty()));
    }

    #[test]
    fn glued_mit_and_tag_with_a_space() {
        let entries = entries("1571286485544603803");
        // 14/2010   CLE via ROKNN 25MIT EXCL:PROPS VOLUME:VOLUME 2359-0400 ZOB:ZID
        let rokkn = restriction(&entries[0]);
        assert_eq!(rokkn.miles, 25);
        assert_eq!(rokkn.fixes, list(&["ROKNN"]));
        // 14/2010   CLE via FRYYE 25MIT AS ONE EXCL: PROPS VOLUME: VOLUME 2359-0400 ZOB:ZAU
        let fryye = restriction(&entries[5]);
        assert!(entries[5].raw.contains("EXCL: PROPS VOLUME: VOLUME"));
        assert_eq!(fryye.miles, 25);
        assert_eq!(fryye.spacing, Some(Spacing::AsOne));
        assert_eq!(fryye.tags, [tag("EXCL", "PROPS"), tag("VOLUME", "VOLUME")]);
        assert_eq!(entries[5].facilities, pair("ZOB", &["ZAU"]));
        assert!(entries[5].warnings.is_empty());
        // 14/2010   CLE via ALL 20MIT PER ARR GATE EXCL:PROPS VOLUME:VOLUME 2359-0400 CLE:ZOB
        let all = restriction(&entries[8]);
        assert_eq!(all.fixes, Fixes::All);
        assert_eq!(all.spacing, Some(Spacing::PerArrGate));
        assert_eq!(entries[8].facilities, pair("CLE", &["ZOB"]));
    }

    #[test]
    fn type_tag_before_mit_and_space_separated_fixes() {
        // 15/2118 MIA via DDANY CSTAL TYPE:JET 40 MIT VOLUME:VOLUME 2100-2359 ZMA:F11
        let entry = only("1571635808744771730");
        let restriction = restriction(&entry);
        assert_eq!(restriction.fixes, list(&["DDANY", "CSTAL"]));
        assert_eq!(restriction.miles, 40);
        assert_eq!(
            restriction.tags,
            [tag("TYPE", "JET"), tag("VOLUME", "VOLUME")]
        );
        assert_eq!(restriction.window.as_ref().unwrap().text, "2100-2359");
        assert_eq!(entry.facilities, pair("ZMA", &["F11"]));
        assert!(entry.warnings.is_empty());
    }

    #[test]
    fn second_clause_if_no_competition() {
        // 20/2345  PHX via SCOLE, HOGGZ 40 MIT PER STREAM, 20 MIT IF NO COMPETITION EXCL:PROPS VOLUME:VOLUME 0100-0400 ZAB:ZLA
        let entries = entries("1573484525198114820");
        let phx = restriction(&entries[0]);
        assert_eq!(phx.scope, airports(&["PHX"]));
        assert_eq!(phx.fixes, list(&["SCOLE", "HOGGZ"]));
        assert_eq!(phx.miles, 40);
        assert_eq!(phx.spacing, Some(Spacing::PerStream));
        assert_eq!(
            phx.alt,
            Some(AltMit {
                miles: 20,
                condition: Some("IF NO COMPETITION".to_string()),
            })
        );
        assert_eq!(phx.tags, [tag("EXCL", "PROPS"), tag("VOLUME", "VOLUME")]);
        assert_eq!(entries[0].facilities, pair("ZAB", &["ZLA"]));
    }

    #[test]
    fn all_except_and_four_providers() {
        // 20/2330    ALL EXCL LAX, LAS, SAN via ALL 20 MIT PER STREAM 0000-0400 ZLA:ZOA, ZLC, ZDV, ZAB       (trailing spaces)
        let entries = entries("1573480782427717774");
        let entry = &entries[3];
        let restriction = restriction(entry);
        assert_eq!(
            restriction.scope,
            Scope {
                all: true,
                airports: Vec::new(),
                except: strings(&["LAX", "LAS", "SAN"]),
            }
        );
        assert_eq!(restriction.fixes, Fixes::All);
        assert_eq!(restriction.miles, 20);
        assert_eq!(restriction.spacing, Some(Spacing::PerStream));
        assert!(restriction.tags.is_empty());
        assert_eq!(entry.facilities, pair("ZLA", &["ZOA", "ZLC", "ZDV", "ZAB"]));
        assert!(entry.raw.ends_with("ZLA:ZOA, ZLC, ZDV, ZAB"));
    }

    #[test]
    fn stop_with_origin_and_reroute() {
        // 20/2345  STOP D10 to PHX via ZUN, RRTE via EWM DRRVR PINNG1 VOLUME:VOLUME 0000-0400 ZAB:ZFW
        let entries = entries("1573484525198114820");
        let entry = &entries[6];
        let EntryKind::Stop(stop) = &entry.kind else {
            panic!("not a stop: {entry:?}");
        };
        assert_eq!(stop.origin.as_deref(), Some("D10"));
        assert_eq!(stop.scope, airports(&["PHX"]));
        assert_eq!(stop.fixes, list(&["ZUN"]));
        assert_eq!(stop.reroute.as_deref(), Some("EWM DRRVR PINNG1"));
        assert_eq!(stop.tags, [tag("VOLUME", "VOLUME")]);
        let window = stop.window.clone().unwrap();
        assert_eq!(window.start, at("2026-11-21T00:00:00Z"));
        assert_eq!(window.end, at("2026-11-21T04:00:00Z"));
        assert_eq!(entry.facilities, pair("ZAB", &["ZFW"]));
        assert!(entry.warnings.is_empty());
    }

    #[test]
    fn stop_then_resume_with_a_single_time() {
        // 15/2201 STOP MIA via HONID, ACORI 2202-2245 ZJX:ZTL
        let entry = only("1571646772600897621");
        let EntryKind::Stop(stop) = &entry.kind else {
            panic!("not a stop: {entry:?}");
        };
        assert_eq!(stop.origin, None);
        assert_eq!(stop.scope, airports(&["MIA"]));
        assert_eq!(stop.fixes, list(&["HONID", "ACORI"]));
        assert_eq!(stop.reroute, None);
        let window = stop.window.clone().unwrap();
        assert_eq!(window.start, at("2026-11-15T22:02:00Z"));
        assert_eq!(window.end, at("2026-11-15T22:45:00Z"));
        assert_eq!(entry.facilities, pair("ZJX", &["ZTL"]));

        // 15/2242 RESUME MIA via HONID, ACORI 20 MIT 2245 ZJX:ZTL
        let entry = only("1571656851794432020");
        let EntryKind::Resume(resume) = &entry.kind else {
            panic!("not a resume: {entry:?}");
        };
        assert_eq!(resume.scope, airports(&["MIA"]));
        assert_eq!(resume.fixes, list(&["HONID", "ACORI"]));
        assert_eq!(resume.miles, Some(20));
        assert_eq!(resume.time.as_deref(), Some("2245"));
        assert_eq!(resume.from, Some(at("2026-11-15T22:45:00Z")));
        assert_eq!(entry.facilities, pair("ZJX", &["ZTL"]));
        assert!(entry.warnings.is_empty());
    }

    #[test]
    fn configs_with_adjustment_slash_runways_and_plain_aar() {
        let entries = entries("1573484637358002438");
        // 20/2345    PHX    VMC    ARR:25L/26 DEP:25R    AAR(Strat):66    ADR:36
        let phx = config(&entries[0]);
        assert_eq!(
            *phx,
            AirportConfig {
                airport: "PHX".to_string(),
                weather: Some("VMC".to_string()),
                arr: strings(&["25L", "26"]),
                dep: strings(&["25R"]),
                aar: Some(66),
                aar_label: Some("Strat".to_string()),
                adr: Some(36),
                extra: Vec::new(),
            }
        );
        // 20/2345    ABQ    VMC    ARR:26 DEP:21    AAR(Strat):30 AAR Adjustment:OTHER    ADR:30
        let abq = config(&entries[1]);
        assert_eq!(abq.aar, Some(30));
        assert_eq!(abq.aar_label.as_deref(), Some("Strat"));
        assert_eq!(abq.adr, Some(30));
        assert_eq!(
            abq.extra,
            [("AAR Adjustment".to_string(), "OTHER".to_string())]
        );
        // 14/2010    CLE    LVMC    ARR:24R  DEP:24L    AAR:40 ADR:30
        let entry = only("1571286407563976796");
        let cle = config(&entry);
        assert_eq!(cle.weather.as_deref(), Some("LVMC"));
        assert_eq!((cle.aar, cle.aar_label.as_deref()), (Some(40), None));
        assert_eq!(cle.adr, Some(30));
        assert!(
            entries
                .iter()
                .chain([&entry])
                .all(|e| e.warnings.is_empty())
        );
    }

    #[test]
    fn config_has_no_facility_pair() {
        // 13/2307  ATL VMC  ARR:26R,27L,28 DEP:26L,27R AAR(Strat):96 ADR:76
        let entry = only("1570938136404426823");
        assert_eq!(entry.facilities, None);
        let atl = config(&entry);
        assert_eq!(atl.arr, strings(&["26R", "27L", "28"]));
        assert_eq!(atl.dep, strings(&["26L", "27R"]));
        assert_eq!(atl.adr, Some(76));
    }

    #[test]
    fn notes_with_and_without_a_pair() {
        // 14/0005 ZJX, IGNORE JJEDI TMI UNTIL 0035 ZTL:ZJX
        let entry = only("1570953067921285202");
        assert_eq!(
            note_text(&entry),
            "ZJX, IGNORE JJEDI TMI UNTIL 0035 ZTL:ZJX"
        );
        assert_eq!(entry.facilities, pair("ZTL", &["ZJX"]));
        assert!(entry.warnings.is_empty());
        // 14/0248  THE SERVERS ARE DYING
        let entry = only("1570993881892257854");
        assert_eq!(note_text(&entry), "THE SERVERS ARE DYING");
        assert_eq!(entry.facilities, None);
        // 14/0252 A80 BORDER CLSD DUE TO ... UPDATE 0330Z   TMU/MB
        let entry = only("1570995123825676358");
        assert!(note_text(&entry).ends_with("FURTHER UPDATE 0330Z TMU/MB"));
        assert_eq!(entry.facilities, None);
    }

    #[test]
    fn provider_all() {
        // 21/1236 DCA via ALL 15 MIT EXCL:PROPS VOLUME:VOLUME 1300-1700 ZDC:ALL
        let entry = only("1573678733406109788");
        assert_eq!(entry.facilities, pair("ZDC", &["ALL"]));
        assert_eq!(restriction(&entry).miles, 15);
        // 21/1443 DCA via ALL CANCEL MIT ZDC:ALL
        let entry = only("1573710611051839752");
        assert!(matches!(entry.kind, EntryKind::Cancel(_)));
        assert_eq!(entry.facilities, pair("ZDC", &["ALL"]));
    }

    #[test]
    fn tombstone() {
        // [Original Message Deleted]
        let post = fixture_posts()
            .into_iter()
            .find(|post| post.message_id == "1570937794870775991")
            .unwrap();
        assert!(post.parsed.deleted);
        assert!(post.parsed.entries.is_empty());
    }

    // 4. times

    #[test]
    fn anchor_is_the_originals_time() {
        // 1573511406907695106 was mirrored at 01:32:33.835 from 1573511265458855989
        assert_eq!(
            snowflake_time(1_573_511_265_458_855_989),
            Some(at("2026-11-21T01:32:00.111Z"))
        );
        let mirrored = at("2026-11-21T01:32:33.835Z");
        assert_eq!(
            anchor_time(Some("1573511265458855989"), mirrored),
            at("2026-11-21T01:32:00.111Z")
        );
        // no id, a bad id, or an id from after the mirror: the mirror's time
        assert_eq!(anchor_time(None, mirrored), mirrored);
        assert_eq!(anchor_time(Some("abc"), mirrored), mirrored);
        assert_eq!(anchor_time(Some("1573710549919735962"), mirrored), mirrored);
        assert_eq!(anchor_time(Some("0"), mirrored), mirrored);
    }

    #[test]
    fn window_times() {
        // (window, original posted at, start, end)
        let cases = [
            // from the fixture
            (
                "2359-0400",
                "2026-11-13T23:07:00Z",
                "2026-11-13T23:59:00Z",
                "2026-11-14T04:00:00Z",
            ),
            (
                "0030-0400",
                "2026-11-15T20:45:00Z",
                "2026-11-16T00:30:00Z",
                "2026-11-16T04:00:00Z",
            ),
            (
                "1830-0400",
                "2026-11-15T20:45:00Z",
                "2026-11-15T18:30:00Z",
                "2026-11-16T04:00:00Z",
            ),
            (
                "0100-0400",
                "2026-11-21T01:32:00Z",
                "2026-11-21T01:00:00Z",
                "2026-11-21T04:00:00Z",
            ),
            (
                "0004-0300",
                "2026-11-14T00:04:00Z",
                "2026-11-14T00:04:00Z",
                "2026-11-14T03:00:00Z",
            ),
            // 31 December into 1 January
            (
                "2330-0200",
                "2026-12-31T22:00:00Z",
                "2026-12-31T23:30:00Z",
                "2027-01-01T02:00:00Z",
            ),
            (
                "0030-0400",
                "2026-12-31T20:45:00Z",
                "2027-01-01T00:30:00Z",
                "2027-01-01T04:00:00Z",
            ),
            (
                "2330-0300",
                "2027-01-01T00:10:00Z",
                "2026-12-31T23:30:00Z",
                "2027-01-01T03:00:00Z",
            ),
            // the 6 and 18 hour edges
            (
                "1400-1500",
                "2026-11-21T20:00:00Z",
                "2026-11-21T14:00:00Z",
                "2026-11-21T15:00:00Z",
            ),
            (
                "1359-1500",
                "2026-11-21T20:00:00Z",
                "2026-11-22T13:59:00Z",
                "2026-11-22T15:00:00Z",
            ),
            (
                "1759-1900",
                "2026-11-21T00:00:00Z",
                "2026-11-21T17:59:00Z",
                "2026-11-21T19:00:00Z",
            ),
            (
                "1800-1900",
                "2026-11-21T00:00:00Z",
                "2026-11-20T18:00:00Z",
                "2026-11-20T19:00:00Z",
            ),
            // an end equal to the start is a day later; 2400 is midnight
            (
                "1200-1200",
                "2026-11-21T12:00:00Z",
                "2026-11-21T12:00:00Z",
                "2026-11-22T12:00:00Z",
            ),
            (
                "2000-2400",
                "2026-11-21T19:00:00Z",
                "2026-11-21T20:00:00Z",
                "2026-11-22T00:00:00Z",
            ),
        ];
        for (window, posted, start, end) in cases {
            let resolved = resolve_window(window, at(posted)).unwrap();
            assert_eq!(
                (resolved.start, resolved.end),
                (at(start), at(end)),
                "{window} posted {posted}"
            );
        }
        for bad in ["2500-0100", "0060-0100", "100-0200", "0100-02"] {
            assert_eq!(
                resolve_window(bad, at("2026-11-21T00:00:00Z")),
                None,
                "{bad}"
            );
        }
    }

    #[test]
    fn header_times() {
        // (day, hhmm, posted at, time, suspect)
        let cases = [
            // from the fixture
            (
                "13",
                "2307",
                "2026-11-13T23:07:00Z",
                Some("2026-11-13T23:07:00Z"),
                false,
            ),
            (
                "29",
                "1700",
                "2026-11-15T20:45:00Z",
                Some("2026-11-29T17:00:00Z"),
                true,
            ),
            (
                "22",
                "2330",
                "2026-11-15T20:45:00Z",
                Some("2026-11-22T23:30:00Z"),
                true,
            ),
            (
                "14",
                "2010",
                "2026-11-14T22:10:00Z",
                Some("2026-11-14T20:10:00Z"),
                false,
            ),
            (
                "21",
                "0250",
                "2026-11-21T02:37:00Z",
                Some("2026-11-21T02:50:00Z"),
                false,
            ),
            // a header of the 31st posted on the 1st
            (
                "31",
                "2350",
                "2027-01-01T00:10:00Z",
                Some("2026-12-31T23:50:00Z"),
                false,
            ),
            // days the month doesn't have: the nearest month that has them
            (
                "29",
                "1700",
                "2027-02-15T12:00:00Z",
                Some("2027-01-29T17:00:00Z"),
                true,
            ),
            (
                "31",
                "1200",
                "2026-11-15T12:00:00Z",
                Some("2026-10-31T12:00:00Z"),
                true,
            ),
            (
                "30",
                "0100",
                "2027-03-01T00:30:00Z",
                Some("2027-03-30T01:00:00Z"),
                true,
            ),
            // no such day or time anywhere
            ("32", "0100", "2026-11-15T12:00:00Z", None, true),
            ("00", "0100", "2026-11-15T12:00:00Z", None, true),
            ("15", "2460", "2026-11-15T12:00:00Z", None, true),
        ];
        for (day, hhmm, posted, time, suspect) in cases {
            let mut warnings = Vec::new();
            let header = parse_header(&format!("{day}/{hhmm}"), at(posted), &mut warnings);
            assert_eq!(header.time, time.map(at), "{day}/{hhmm} posted {posted}");
            assert_eq!(header.suspect, suspect, "{day}/{hhmm} posted {posted}");
            assert_eq!(
                warnings.contains(&Warning::UnresolvedHeader),
                time.is_none(),
                "{day}/{hhmm}"
            );
        }
    }

    // 5. replay

    fn legs<'a>(board: &'a Board, raw: &str) -> Vec<&'a RestrictionLeg> {
        board
            .restrictions
            .iter()
            .filter(|leg| leg.raw.contains(raw))
            .collect()
    }

    /// The status of each leg of the restrictions whose raw text has `raw`,
    /// as `(miles, provider, status)`.
    fn statuses(board: &Board, raw: &str) -> Vec<(u16, String, LegStatus)> {
        legs(board, raw)
            .iter()
            .map(|leg| (leg.miles, leg.provider.clone().unwrap(), leg.status))
            .collect()
    }

    #[test]
    fn replay_atl_cancel() {
        // 14/0210 ATL via ALL CANCEL ALL MIT ZID:ZOB,ZAU (posted 02:11)
        let board = board(&fixture_posts(), at("2026-11-14T02:15:00Z"));
        let cancel = EntryId {
            message_id: "1570984618352451694".to_string(),
            block: 0,
            line: 0,
        };
        let zid: Vec<&RestrictionLeg> = board
            .restrictions
            .iter()
            .filter(|leg| leg.requester.as_deref() == Some("ZID"))
            .collect();
        // CYBIL to ZAU, and both KTRYN, HLRRY lines to ZOB (20 then 10 MIT)
        assert_eq!(zid.len(), 3);
        for leg in zid {
            assert_eq!(leg.status, LegStatus::Cancelled, "{}", leg.raw);
            assert_eq!(leg.ended_by.as_ref(), Some(&cancel));
        }
        let ztl: Vec<&RestrictionLeg> = board
            .restrictions
            .iter()
            .filter(|leg| leg.requester.as_deref() == Some("ZTL"))
            .collect();
        assert_eq!(ztl.len(), 16);
        assert!(ztl.iter().all(|leg| leg.status == LegStatus::Active));
        // ZME:ZID HITMN is still 20 MIT
        assert_eq!(
            statuses(&board, "HITMN"),
            [
                (35, "ZID".to_string(), LegStatus::Superseded),
                (25, "ZID".to_string(), LegStatus::Superseded),
                (20, "ZID".to_string(), LegStatus::Active),
            ]
        );
    }

    #[test]
    fn replay_hitmn_superseded() {
        // 13/2340 HITMN 35 MIT 2359-0400, 14/0018 25 MIT 0030-0400, 14/0039 20 MIT 0039-0400
        let posts = fixture_posts();
        let at_0045 = board(&posts, at("2026-11-14T00:45:00Z"));
        assert_eq!(
            statuses(&at_0045, "HITMN"),
            [
                (35, "ZID".to_string(), LegStatus::Superseded),
                (25, "ZID".to_string(), LegStatus::Superseded),
                (20, "ZID".to_string(), LegStatus::Active),
            ]
        );
        let twenty = &legs(&at_0045, "HITMN 20 MIT")[0].entry;
        assert!(
            legs(&at_0045, "HITMN 3")
                .iter()
                .chain(&legs(&at_0045, "HITMN 25"))
                .all(|leg| leg.ended_by.as_ref() == Some(twenty))
        );
        // 25 MIT is posted at 00:18 but starts at 00:30: 35 MIT holds until then
        assert_eq!(
            statuses(&board(&posts, at("2026-11-14T00:20:00Z")), "HITMN"),
            [
                (35, "ZID".to_string(), LegStatus::Active),
                (25, "ZID".to_string(), LegStatus::Upcoming),
            ]
        );
        assert_eq!(
            statuses(&board(&posts, at("2026-11-14T04:00:00Z")), "HITMN"),
            [
                (35, "ZID".to_string(), LegStatus::Expired),
                (25, "ZID".to_string(), LegStatus::Expired),
                (20, "ZID".to_string(), LegStatus::Expired),
            ]
        );
    }

    #[test]
    fn replay_mia_stop_and_resume() {
        let posts = fixture_posts();
        // 15/2201 STOP MIA via HONID, ACORI 2202-2245 ZJX:ZTL
        let at_2210 = board(&posts, at("2026-11-15T22:10:00Z"));
        assert_eq!(at_2210.stops.len(), 1);
        assert_eq!(at_2210.stops[0].status, LegStatus::Active);
        assert!(legs(&at_2210, "RESUME").is_empty());

        // 15/2242 RESUME MIA via HONID, ACORI 20 MIT 2245 ZJX:ZTL
        let at_2244 = board(&posts, at("2026-11-15T22:44:00Z"));
        assert_eq!(at_2244.stops[0].status, LegStatus::Active);
        assert_eq!(legs(&at_2244, "RESUME")[0].status, LegStatus::Upcoming);

        let at_2250 = board(&posts, at("2026-11-15T22:50:00Z"));
        let stop = &at_2250.stops[0];
        assert_eq!(stop.status, LegStatus::Resumed);
        assert_eq!(
            stop.ended_by.as_ref().map(|id| id.message_id.as_str()),
            Some("1571656851794432020")
        );
        let resumed = legs(&at_2250, "RESUME");
        assert_eq!(resumed.len(), 1);
        let resumed = resumed[0];
        assert!(resumed.resumed);
        assert_eq!(resumed.miles, 20);
        assert_eq!(resumed.status, LegStatus::Active);
        assert_eq!(
            (resumed.start, resumed.end),
            (at("2026-11-15T22:45:00Z"), at("2026-11-16T10:45:00Z"))
        );
        assert_eq!(resumed.window, None);
    }

    #[test]
    fn replay_zla_four_providers() {
        // 20/2330 ALL EXCL LAX, LAS, SAN via ALL 20 MIT PER STREAM 0000-0400 ZLA:ZOA, ZLC, ZDV, ZAB
        // then 21/0133 LAX via ALL CANCEL MIT ZLA:ZAB and 21/0232 ALL via ALL CANCEL MIT ZLA:ZAB, ZDV
        let board = board(&fixture_posts(), at("2026-11-21T02:40:00Z"));
        assert_eq!(
            statuses(&board, "ALL EXCL LAX"),
            [
                (20, "ZOA".to_string(), LegStatus::Active),
                (20, "ZLC".to_string(), LegStatus::Active),
                (20, "ZDV".to_string(), LegStatus::Cancelled),
                (20, "ZAB".to_string(), LegStatus::Cancelled),
            ]
        );
        // LAX went at 01:33; LAS and SAN at 02:32
        for (raw, cancel) in [
            ("LAX via ESTWD", "1573511595768942695"),
            ("LAS via HAHAA", "1573526636979036306"),
            ("SAN via HOGGZ", "1573526636979036306"),
        ] {
            let leg = legs(&board, raw)[0];
            assert_eq!(leg.status, LegStatus::Cancelled, "{raw}");
            assert_eq!(leg.ended_by.as_ref().unwrap().message_id, cancel, "{raw}");
        }
        // 21/0250 PHX via ALL CANCEL MIT ZAB:ZDV (posted 02:37); ABQ via DATME not until 02:55
        assert_eq!(legs(&board, "PHX via GUP")[0].status, LegStatus::Cancelled);
        assert_eq!(legs(&board, "ABQ via DATME")[0].status, LegStatus::Active);
        // 21/0135 replaced the 40 MIT on SCOLE, HOGGZ; WOTRO, TENTS stays 40
        assert_eq!(
            statuses(&board, "SCOLE, HOGGZ"),
            [
                (40, "ZLA".to_string(), LegStatus::Superseded),
                (20, "ZLA".to_string(), LegStatus::Active),
            ]
        );
        assert_eq!(
            statuses(&board, "WOTRO, TENTS"),
            [(40, "ZLA".to_string(), LegStatus::Active)]
        );
        // the MIA stop was resumed on the 15th; the stop from D10 runs to 0400
        let stops: Vec<LegStatus> = board.stops.iter().map(|s| s.status).collect();
        assert_eq!(stops, [LegStatus::Resumed, LegStatus::Active]);
        let configs: Vec<(&str, bool)> = board
            .configs
            .iter()
            .map(|c| (c.config.airport.as_str(), c.stale))
            .collect();
        assert_eq!(
            configs,
            [("ABQ", false), ("ATL", true), ("CLE", true), ("PHX", false)]
        );
    }

    #[test]
    fn board_configs_notes_and_later_posts() {
        let posts = fixture_posts();
        // 14/0230 ATL replaced 13/2307 ATL; the notes from 00:05 to 02:53 are recent
        let board_0300 = board(&posts, at("2026-11-14T03:00:00Z"));
        assert_eq!(board_0300.configs.len(), 1);
        assert_eq!(board_0300.configs[0].config.aar, Some(76));
        assert!(!board_0300.configs[0].stale);
        let notes: Vec<&str> = board_0300.notes.iter().map(|n| n.text.as_str()).collect();
        assert_eq!(notes.len(), 3);
        assert_eq!(notes[2], "ZJX, IGNORE JJEDI TMI UNTIL 0035 ZTL:ZJX");
        assert_eq!(board_0300.notes[2].facilities, pair("ZTL", &["ZJX"]));
        // nothing posted after `now` is on the board
        assert!(
            board_0300
                .restrictions
                .iter()
                .all(|leg| leg.posted_at <= at("2026-11-14T03:00:00Z"))
        );
        // 4 hours after the ignore note, 8 after the ATL config
        let board_0406 = board(&posts, at("2026-11-14T04:06:00Z"));
        assert_eq!(board_0406.notes.len(), 2);
        let board_1031 = board(&posts, at("2026-11-14T10:31:00Z"));
        assert!(board_1031.notes.is_empty());
        assert!(board_1031.configs[0].stale);
    }

    #[test]
    fn zdv_panel() {
        let posts = fixture_posts();
        let ids_airports = ["KDEN", "KCOS", "KPHX"];
        let full = board(&posts, at("2026-11-21T01:00:00Z"));
        let zdv = zdv_board(&full, &ids_airports);
        let raws: Vec<(&str, &str, LegStatus)> = zdv
            .restrictions
            .iter()
            .map(|leg| {
                (
                    leg.raw.as_str(),
                    leg.provider.as_deref().unwrap(),
                    leg.status,
                )
            })
            .collect();
        assert_eq!(
            raws,
            [
                (
                    "20/2330    ALL EXCL LAX, LAS, SAN via ALL 20 MIT PER STREAM 0000-0400 ZLA:ZOA, ZLC, ZDV, ZAB",
                    "ZDV",
                    LegStatus::Active
                ),
                (
                    "20/2345  PHX via GUP 30 MIT EXCL:PROPS VOLUME:VOLUME 0030-0400 ZAB:ZDV",
                    "ZDV",
                    LegStatus::Active
                ),
                (
                    "20/2345  ABQ via DATME 30 MIT EXCL:PROPS VOLUME:VOLUME 0100-0400 ZAB:ZDV",
                    "ZDV",
                    LegStatus::Active
                ),
            ]
        );
        assert!(zdv.stops.is_empty());
        // PHX is "KPHX" to the IDS; ABQ, ATL and CLE aren't IDS airports here
        let configs: Vec<&str> = zdv
            .configs
            .iter()
            .map(|c| c.config.airport.as_str())
            .collect();
        assert_eq!(configs, ["PHX"]);
        assert!(full.configs.len() > zdv.configs.len());

        // a provider of ALL includes ZDV
        let dca = zdv_board(&board(&posts, at("2026-11-21T13:00:00Z")), &ids_airports);
        let dca: Vec<_> = dca
            .restrictions
            .iter()
            .filter(|leg| leg.provider.as_deref() == Some("ALL"))
            .map(|leg| (leg.requester.as_deref(), leg.status))
            .collect();
        assert_eq!(dca, [(Some("ZDC"), LegStatus::Active)]);
    }

    #[test]
    fn same_airport_maps_faa_to_icao() {
        assert!(same_airport("DEN", "KDEN"));
        assert!(same_airport("den", "KDEN"));
        assert!(same_airport("KDEN", "KDEN"));
        assert!(same_airport("MUHA", "MUHA"));
        assert!(!same_airport("DEN", "KDENX"));
        assert!(!same_airport("DEN", "KAPA"));
        assert!(!same_airport("EN", "KDEN"));
        assert!(!same_airport("ABQ", "PABQ"));
    }

    #[test]
    fn full_log_lists_every_entry_and_deletion() {
        let log = full_log(&fixture_posts());
        assert_eq!(log.len(), 87);
        assert!(log[0].deleted && log[0].entry.is_none());
        assert_eq!(log[0].message_id, "1570937794870775991");
        assert!(
            log[1..]
                .iter()
                .all(|line| !line.deleted && line.entry.is_some())
        );
        assert!(
            log.windows(2)
                .all(|pair| pair[0].posted_at <= pair[1].posted_at)
        );
        assert_eq!(
            log[86].entry.as_ref().unwrap().raw,
            "21/1443 DCA via ALL CANCEL MIT ZDC:ALL"
        );
    }

    // 6. edits and deletions

    #[test]
    fn edited_post_replaces_its_entries() {
        let mut row = fixture_rows()
            .into_iter()
            .find(|row| row.message_id == "1571639309172478093")
            .unwrap();
        let before = Post::from_row(&row);
        assert_eq!(restriction(&before.parsed.entries[0]).miles, 40);

        row.content = "```15/2133 MIA via BNFSH 35MIT TYPE:JET VOLUME:VOLUME 2133-2359 ZMA:ZJX\n15/2133 MIA via FROGZ 25MIT TYPE:JET VOLUME:VOLUME 2133-2359 ZMA:ZJX```".to_string();
        row.edited_at = Some(at("2026-11-15T21:50:05.699Z"));
        let after = Post::from_row(&row);
        assert_eq!(after.posted_at, before.posted_at);
        let miles: Vec<u16> = after
            .parsed
            .entries
            .iter()
            .map(|e| restriction(e).miles)
            .collect();
        assert_eq!(miles, [35, 25]);

        row.content = DELETED_MARKER.to_string();
        let deleted = Post::from_row(&row);
        assert!(deleted.parsed.deleted && deleted.parsed.entries.is_empty());
        row.content = "```15/2133 MIA via BNFSH 35MIT 2133-2359 ZMA:ZJX```".to_string();
        row.deleted_at = Some(at("2026-11-15T22:00:00Z"));
        let deleted = Post::from_row(&row);
        assert!(deleted.parsed.deleted && deleted.parsed.entries.is_empty());
    }

    async fn test_db() -> sqlx::SqlitePool {
        use sqlx::{Executor, sqlite::SqlitePoolOptions};
        let db = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        db.execute(crate::sql::CREATE_TABLES).await.unwrap();
        db
    }

    async fn stored(db: &sqlx::SqlitePool, now: DateTime<Utc>) -> Vec<NtmlMessage> {
        sqlx::query_as(crate::sql::GET_NTML_MESSAGES_SINCE)
            .bind(now - DB_LOAD_WINDOW)
            .fetch_all(db)
            .await
            .unwrap()
    }

    async fn insert(db: &sqlx::SqlitePool, row: &NtmlMessage) {
        sqlx::query(crate::sql::INSERT_NTML_MESSAGE)
            .bind(&row.message_id)
            .bind(&row.source_message_id)
            .bind(&row.content)
            .bind(row.posted_at)
            .bind(row.edited_at)
            .execute(db)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn stored_post_edit_and_delete() {
        use crate::sql::{MARK_NTML_MESSAGE_DELETED, UPDATE_NTML_MESSAGE_CONTENT};
        let db = test_db().await;
        let rows = fixture_rows();
        let row = rows
            .iter()
            .find(|row| row.message_id == "1573484525198114820")
            .unwrap();
        insert(&db, row).await;
        // a second insert (a reconnect re-reading the channel) changes nothing
        let mut again = row.clone();
        again.content = "```20/2345 THE SAME ID```".to_string();
        insert(&db, &again).await;
        let now = at("2026-11-21T01:00:00Z");
        let loaded = stored(&db, now).await;
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].content, row.content);
        assert_eq!(loaded[0].posted_at, row.posted_at);
        assert_eq!(loaded[0].source_message_id, row.source_message_id);
        let post = Post::from_row(&loaded[0]);
        assert_eq!(post.parsed.entries.len(), 7);
        assert_eq!(board(&[post], now).restrictions.len(), 6);

        // an edit replaces the entries
        let edited = "```\n20/2345  PHX via SCOLE, HOGGZ 35 MIT PER STREAM 0100-0400 ZAB:ZLA\n```";
        sqlx::query(UPDATE_NTML_MESSAGE_CONTENT)
            .bind(&row.message_id)
            .bind(edited)
            .bind(at("2026-11-20T23:50:00Z"))
            .execute(&db)
            .await
            .unwrap();
        let loaded = stored(&db, now).await;
        assert_eq!(loaded[0].edited_at, Some(at("2026-11-20T23:50:00Z")));
        let post = Post::from_row(&loaded[0]);
        assert_eq!(post.parsed.entries.len(), 1);
        assert_eq!(restriction(&post.parsed.entries[0]).miles, 35);

        // the original is deleted: the text becomes the marker, the row stays
        sqlx::query(UPDATE_NTML_MESSAGE_CONTENT)
            .bind(&row.message_id)
            .bind(DELETED_MARKER)
            .bind(at("2026-11-21T00:10:00Z"))
            .execute(&db)
            .await
            .unwrap();
        for deleted_at in ["2026-11-21T00:10:00Z", "2026-11-21T00:20:00Z"] {
            sqlx::query(MARK_NTML_MESSAGE_DELETED)
                .bind(&row.message_id)
                .bind(at(deleted_at))
                .execute(&db)
                .await
                .unwrap();
        }
        let loaded = stored(&db, now).await;
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].deleted_at, Some(at("2026-11-21T00:10:00Z")));
        let post = Post::from_row(&loaded[0]);
        assert!(post.parsed.deleted && post.parsed.entries.is_empty());
        assert!(board(&[post], now).restrictions.is_empty());

        // only the last 36 hours are loaded
        let old = rows
            .iter()
            .find(|row| row.message_id == "1571646772600897621")
            .unwrap();
        insert(&db, old).await;
        assert_eq!(stored(&db, now).await.len(), 1);
        let earlier: Vec<String> = stored(&db, at("2026-11-16T12:00:00Z"))
            .await
            .into_iter()
            .map(|row| row.message_id)
            .collect();
        assert_eq!(earlier, ["1571646772600897621", "1573484525198114820"]);
    }

    // 7. invented variants

    #[test]
    fn lower_case_keywords() {
        let message = parse(
            "```21/0100 den via tomsn, Ramms 20 mit per stream type:jet 0100-0300 zdv:zkc```",
        );
        let entry = &message.entries[0];
        let restriction = restriction(entry);
        assert_eq!(restriction.scope, airports(&["DEN"]));
        assert_eq!(restriction.fixes, list(&["TOMSN", "RAMMS"]));
        assert_eq!(restriction.miles, 20);
        assert_eq!(restriction.spacing, Some(Spacing::PerStream));
        assert_eq!(restriction.tags, [tag("TYPE", "JET")]);
        assert_eq!(entry.facilities, pair("ZDV", &["ZKC"]));
        assert!(entry.warnings.is_empty());
    }

    #[test]
    fn no_fence() {
        let message = parse(
            "21/0100 DEN via TOMSN 20 MIT 0100-0300 ZDV:ZKC\n21/0101 DEN via ALL CANCEL MIT ZDV:ZKC",
        );
        let kinds: Vec<&str> = message.entries.iter().map(|e| kind_name(&e.kind)).collect();
        assert_eq!(kinds, ["restriction", "cancel"]);
        assert!(message.entries.iter().all(|e| e.block == 0));
    }

    #[test]
    fn fence_with_a_language_tag() {
        // the tag has no entry before it, so it is kept as a note without a header
        let message = parse("```text\n21/0100 DEN via TOMSN 20 MIT 0100-0300 ZDV:ZKC\n```");
        assert_eq!(message.entries.len(), 2);
        assert_eq!(note_text(&message.entries[0]), "text");
        assert_eq!(message.entries[0].warnings, [Warning::NoHeader]);
        assert_eq!(restriction(&message.entries[1]).miles, 20);
        assert_eq!(message.entries[1].line, 1);
    }

    #[test]
    fn unclosed_fence() {
        let message = parse(
            "```21/0100 DEN via TOMSN 20 MIT 0100-0300 ZDV:ZKC```\n```21/0105 DEN via RAMMS 25 MIT 0100-0300 ZDV:ZKC",
        );
        let places: Vec<(u16, u16)> = message.entries.iter().map(|e| (e.block, e.line)).collect();
        assert_eq!(places, [(0, 0), (1, 0)]);
        assert_eq!(restriction(&message.entries[1]).fixes, list(&["RAMMS"]));
    }

    #[test]
    fn windows_line_ends() {
        let message = parse(
            "```\r\n21/0100 DEN via TOMSN 20 MIT 0100-0300 ZDV:ZKC\r\n21/0100 DEN VMC ARR:16L,17R DEP:25,34L AAR:120 ADR:90\r\n```",
        );
        assert_eq!(message.entries.len(), 2);
        assert_eq!(
            message.entries[0].raw,
            "21/0100 DEN via TOMSN 20 MIT 0100-0300 ZDV:ZKC"
        );
        assert_eq!(message.entries[0].facilities, pair("ZDV", &["ZKC"]));
        assert_eq!(config(&message.entries[1]).adr, Some(90));
        assert!(message.entries.iter().all(|e| e.warnings.is_empty()));
    }

    #[test]
    fn continuation_line() {
        let message = parse(
            "```21/0100 DEN via TOMSN 20 MIT PER STREAM\n0100-0300 ZDV:ZKC\n21/0102 ZDV EXPECT DELAYS\nFOR DEN ARRIVALS```",
        );
        assert_eq!(message.entries.len(), 2);
        let first = &message.entries[0];
        assert_eq!(
            first.raw,
            "21/0100 DEN via TOMSN 20 MIT PER STREAM\n0100-0300 ZDV:ZKC"
        );
        assert_eq!(
            restriction(first).window.as_ref().unwrap().text,
            "0100-0300"
        );
        assert_eq!(first.facilities, pair("ZDV", &["ZKC"]));
        assert_eq!(
            note_text(&message.entries[1]),
            "ZDV EXPECT DELAYS FOR DEN ARRIVALS"
        );
        assert_eq!(message.entries[1].line, 2);
    }

    #[test]
    fn unrecognised_text_is_kept_with_warnings() {
        // a via line without MIT or CANCEL, and one without a pair
        let message = parse(
            "```21/0100 DEN via TOMSN EXPECT HOLDING ZDV:ZKC\n21/0100 DEN via TOMSN 20 MIT 0100-0300\n21/0100 DEN via TOMSN 20 MIT FOO 0100-0300 2500-0100 ZDV:ZKC```",
        );
        let first = &message.entries[0];
        assert_eq!(note_text(first), "DEN via TOMSN EXPECT HOLDING ZDV:ZKC");
        assert_eq!(first.facilities, pair("ZDV", &["ZKC"]));
        assert_eq!(first.warnings, [Warning::NoMit]);
        let second = &message.entries[1];
        assert_eq!(restriction(second).miles, 20);
        assert_eq!(second.facilities, None);
        assert_eq!(second.warnings, [Warning::NoFacilityPair]);
        let third = &message.entries[2];
        assert_eq!(restriction(third).miles, 20);
        assert_eq!(
            third.warnings,
            [
                Warning::UnreadText {
                    text: "FOO".to_string()
                },
                Warning::ExtraWindow {
                    text: "2500-0100".to_string()
                },
            ]
        );
        // a line ending in a tag has no pair
        let message = parse("21/0100 DEN via TOMSN 20 MIT 0100-0300 TYPE:JET");
        assert_eq!(message.entries[0].facilities, None);
        assert_eq!(restriction(&message.entries[0]).tags, [tag("TYPE", "JET")]);
    }

    // 8. the 2026-12-12 export: totals and new line forms

    fn stop(entry: &Entry) -> &Stop {
        match &entry.kind {
            EntryKind::Stop(stop) => stop,
            other => panic!("not a stop: {other:?}"),
        }
    }

    fn cfr(entry: &Entry) -> &Cfr {
        match &entry.kind {
            EntryKind::Cfr(cfr) => cfr,
            other => panic!("not a call for release: {other:?}"),
        }
    }

    fn cancel(entry: &Entry) -> &Cancel {
        match &entry.kind {
            EntryKind::Cancel(cancel) => cancel,
            other => panic!("not a cancel: {other:?}"),
        }
    }

    fn requesters(requesters: &[&str], providers: &[&str]) -> Option<FacilityPair> {
        Some(FacilityPair {
            requester: requesters[0].to_string(),
            more_requesters: strings(&requesters[1..]),
            providers: strings(providers),
        })
    }

    #[test]
    fn fixture_2026_12_12_totals() {
        let messages = messages_of(FIXTURE_1212);
        assert_eq!(messages.len(), 38);
        assert_eq!(messages[0].ts, at("2026-11-27T22:59:52.223Z"));
        assert_eq!(messages[37].ts, at("2026-12-12T01:40:57.977Z"));
        // the export has no author fields
        assert!(FIXTURE_1212.lines().all(|line| !line.contains("author")));
        // flags 2 on every post, 10 (8: the original was deleted) on one
        let flagged: Vec<(&str, Option<u64>)> = messages
            .iter()
            .filter(|message| message.flags != Some(2))
            .map(|message| (message.id.as_str(), message.flags))
            .collect();
        assert_eq!(flagged, [("1579299857863155745", Some(10))]);

        let posts = posts_1212();
        let deleted: Vec<&str> = posts
            .iter()
            .filter(|post| post.parsed.deleted)
            .map(|post| post.message_id.as_str())
            .collect();
        assert_eq!(deleted, ["1579299857863155745"]);

        let all: Vec<&Entry> = posts.iter().flat_map(|post| &post.parsed.entries).collect();
        let mut kinds: HashMap<&str, usize> = HashMap::new();
        for entry in &all {
            *kinds.entry(kind_name(&entry.kind)).or_default() += 1;
        }
        assert_eq!(all.len(), 99);
        assert_eq!(kinds["restriction"], 74);
        assert_eq!(kinds["stop"], 11);
        assert_eq!(kinds["cancel"], 5);
        assert_eq!(kinds["cfr"], 4);
        assert_eq!(kinds["delay"], 2);
        assert_eq!(kinds["config"], 1);
        assert_eq!(kinds["resume"], 1);
        assert_eq!(kinds["note"], 1);

        // no line lost and none merged: one entry per non-empty line
        let lines: usize = rows_of(FIXTURE_1212)
            .iter()
            .filter(|row| row.content.trim() != DELETED_MARKER)
            .map(|row| {
                row.content
                    .replace("```", "\n")
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .count()
            })
            .sum();
        assert_eq!(lines, 99);
        assert_eq!(all.len(), lines);
        assert!(all.iter().all(|entry| !entry.raw.contains('\n')));

        // the MCO lines of 11 and 12 December have no header
        let headerless: Vec<&&Entry> = all.iter().filter(|e| e.header.is_none()).collect();
        assert_eq!(headerless.len(), 24);
        assert!(headerless.iter().all(|e| e.warnings == [Warning::NoHeader]));
        // 06/ headers on posts of the 7th, and 04/0050 on a post of the 5th
        let suspect = all
            .iter()
            .filter(|entry| entry.header.as_ref().is_some_and(|h| h.suspect))
            .count();
        assert_eq!(suspect, 15);
        // every other warning: the alternate in parentheses
        let warnings: Vec<&Warning> = all
            .iter()
            .flat_map(|entry| &entry.warnings)
            .filter(|warning| **warning != Warning::NoHeader)
            .collect();
        assert_eq!(
            warnings,
            [&Warning::UnreadText {
                text: "(40 NO COMP) PER ROUTE".to_string()
            }]
        );
        assert_eq!(full_log(&posts).len(), 100);
    }

    #[test]
    fn headerless_lines_are_entries_of_their_own() {
        // "```\nMCO via SNFLD/GTOUT 40 MIT VOLUME:VOLUME EXCL:PROPS 0030-0300 ZJX:ZDC\nMCO via ALYNA STOP RRTE ...\n\n...\nJAX DEPS TO MCO CFR VOLUME:VOLUME 0030-0300 JAX:ZJX\n```"
        let entries = entries_1212("1581098007074578533");
        let lines: Vec<u16> = entries.iter().map(|e| e.line).collect();
        assert_eq!(lines, (0..20).collect::<Vec<u16>>());
        let kinds: Vec<&str> = entries.iter().map(|e| kind_name(&e.kind)).collect();
        assert_eq!(
            kinds,
            [
                "restriction",
                "stop",
                "restriction",
                "restriction",
                "restriction",
                "stop",
                "stop",
                "stop",
                "stop",
                "stop",
                "stop",
                "restriction",
                "restriction",
                "restriction",
                "stop",
                "cfr",
                "restriction",
                "restriction",
                "stop",
                "cfr",
            ]
        );
        assert!(entries.iter().all(|e| e.header.is_none() && e.block == 0));
        assert_eq!(
            entries[0].raw,
            "MCO via SNFLD/GTOUT 40 MIT VOLUME:VOLUME EXCL:PROPS 0030-0300 ZJX:ZDC"
        );
        assert_eq!(
            entries[19].raw,
            "JAX DEPS TO MCO CFR VOLUME:VOLUME 0030-0300 JAX:ZJX"
        );
        // times are read against the post (23:58 on the 11th)
        // MCO via MUNGI 30 MIT VOLUME:VOLUME EXCL:PROPS 2359-0300 ZJX:ZMA
        let window = restriction(&entries[2]).window.clone().unwrap();
        assert_eq!(
            (window.start, window.end),
            (at("2026-12-11T23:59:00Z"), at("2026-12-12T03:00:00Z"))
        );
        assert_eq!(entries[2].facilities, pair("ZJX", &["ZMA"]));
        // MCO via SNFLD/GTOUT 15 MIT ... 0106-0300 F11:ZJX / MCO via GRNCH 15 MIT ... 0115-0300 F11:ZJX
        let entries = entries_1212("1581115168648204290");
        assert_eq!(entries.len(), 2);
        assert_eq!(restriction(&entries[1]).fixes, list(&["GRNCH"]));
        assert_eq!(restriction(&entries[1]).miles, 15);
    }

    #[test]
    fn stop_after_the_fixes() {
        for (raw, airport) in [
            (
                "04/2350   IAD via PSB STOP VOLUME:VOLUME 2300-0300 ZOB:ZAU",
                "IAD",
            ),
            (
                "04/2350   DCA via PSB STOP VOLUME:VOLUME 2300-0300 ZOB:ZAU",
                "DCA",
            ),
        ] {
            let entry = line_1212(raw);
            let stop = stop(&entry);
            assert_eq!(stop.origin, None);
            assert_eq!(stop.scope, airports(&[airport]));
            assert_eq!(stop.fixes, list(&["PSB"]));
            assert_eq!(stop.reroute, None);
            assert_eq!(stop.tags, [tag("VOLUME", "VOLUME")]);
            // posted at 00:06 on the 5th: the window started the day before
            let window = stop.window.clone().unwrap();
            assert_eq!(
                (window.start, window.end),
                (at("2026-12-04T23:00:00Z"), at("2026-12-05T03:00:00Z"))
            );
            assert_eq!(entry.facilities, pair("ZOB", &["ZAU"]));
            assert!(entry.warnings.is_empty());
        }
    }

    #[test]
    fn stop_with_a_reroute() {
        let entry = line_1212(
            "MCO via ALYNA STOP RRTE SNFLD/GTOUT VOLUME:VOLUME EXCL:PROPS 0030-0300 ZJX:ZDC",
        );
        let alyna = stop(&entry);
        assert_eq!(alyna.scope, airports(&["MCO"]));
        assert_eq!(alyna.fixes, list(&["ALYNA"]));
        assert_eq!(alyna.reroute.as_deref(), Some("SNFLD/GTOUT"));
        assert_eq!(alyna.tags, [tag("VOLUME", "VOLUME"), tag("EXCL", "PROPS")]);
        assert_eq!(alyna.window.as_ref().unwrap().text, "0030-0300");
        assert_eq!(entry.facilities, pair("ZJX", &["ZDC"]));

        // a fix and a STAR before STOP, a route and a STAR after RRTE
        let entry = line_1212(
            "MCO via MJKAL JAFAR3 STOP RRTE ZJAYX GRNCH5 VOLUME:VOLUME EXCL:PROPS 0030-0300 ZJX:ZTL",
        );
        let mjkal = stop(&entry);
        assert_eq!(mjkal.fixes, list(&["MJKAL JAFAR3"]));
        assert_eq!(mjkal.reroute.as_deref(), Some("ZJAYX GRNCH5"));
        assert_eq!(entry.facilities, pair("ZJX", &["ZTL"]));

        let entry = line_1212(
            "MCO via DEFUN STOP RRTE BLVNS Y280 CHRGE PRICY5 VOLUME:VOLUME EXCL:PROPS 2359-0300 ZJX:ZHU",
        );
        let defun = stop(&entry);
        assert_eq!(defun.fixes, list(&["DEFUN"]));
        assert_eq!(defun.reroute.as_deref(), Some("BLVNS Y280 CHRGE PRICY5"));
        let window = defun.window.clone().unwrap();
        assert_eq!(
            (window.start, window.end),
            (at("2026-12-11T23:59:00Z"), at("2026-12-12T03:00:00Z"))
        );
        assert_eq!(entry.facilities, pair("ZJX", &["ZHU"]));
        assert!(entry.warnings == [Warning::NoHeader]);
    }

    /// The owner, 2026-12-13: `MJKAL JAFAR3` is the JAFAR3 via the MJKAL
    /// transition, one route.
    #[test]
    fn a_transition_and_its_star_are_one_route() {
        for (raw, route) in [
            (
                "MCO via MJKAL JAFAR3 STOP RRTE ZJAYX GRNCH5 VOLUME:VOLUME EXCL:PROPS 0030-0300 ZJX:ZTL",
                "MJKAL JAFAR3",
            ),
            (
                "MCO via BITTE JAFAR3 STOP RRTE ZJAYX GRNCH5 VOLUME:VOLUME EXCL:PROPS 0030-0300 ZJX:ZTL",
                "BITTE JAFAR3",
            ),
        ] {
            let entry = line_1212(raw);
            let stop = stop(&entry);
            assert_eq!(stop.fixes, list(&[route]), "{raw}");
            // the reroute stays text
            assert_eq!(stop.reroute.as_deref(), Some("ZJAYX GRNCH5"), "{raw}");
            assert_eq!(entry.warnings, [Warning::NoHeader], "{raw}");
        }
        // on the board, both stops stay active with the route as one fix
        let board_0145 = board(&posts_1212(), at("2026-12-12T01:45:00Z"));
        let grnch5: Vec<(&Fixes, LegStatus)> = board_0145
            .stops
            .iter()
            .filter(|leg| leg.reroute.as_deref() == Some("ZJAYX GRNCH5"))
            .map(|leg| (&leg.fixes, leg.status))
            .collect();
        assert_eq!(
            grnch5,
            [
                (&list(&["MJKAL JAFAR3"]), LegStatus::Active),
                (&list(&["BITTE JAFAR3"]), LegStatus::Active),
            ]
        );

        // plain fixes separated by spaces alone stay two items
        let ddany = entries("1571627131614527509")
            .into_iter()
            .find(|entry| entry.raw.contains("FLL via DDANY CUUDA"))
            .unwrap();
        assert_eq!(restriction(&ddany).fixes, list(&["DDANY", "CUUDA"]));

        // a comma or a slash before the STAR keeps two items; a STAR alone is one
        for (content, fixes) in [
            (
                "21/0000 MCO via HONID, JAFAR3 20 MIT VOLUME:VOLUME 0030-0300 ZJX:ZTL",
                &["HONID", "JAFAR3"][..],
            ),
            (
                "21/0000 MCO via HONID,JAFAR3 20 MIT VOLUME:VOLUME 0030-0300 ZJX:ZTL",
                &["HONID", "JAFAR3"],
            ),
            (
                "21/0000 MCO via HONID/JAFAR3 20 MIT VOLUME:VOLUME 0030-0300 ZJX:ZTL",
                &["HONID", "JAFAR3"],
            ),
            (
                "21/0000 MCO via JAFAR3 20 MIT VOLUME:VOLUME 0030-0300 ZJX:ZTL",
                &["JAFAR3"],
            ),
            (
                "21/0000 MCO via MJKAL JAFAR3, BITTE JAFAR3 20 MIT VOLUME:VOLUME 0030-0300 ZJX:ZTL",
                &["MJKAL JAFAR3", "BITTE JAFAR3"],
            ),
        ] {
            let parsed = parse(content);
            assert_eq!(parsed.entries.len(), 1, "{content}");
            let entry = &parsed.entries[0];
            assert_eq!(restriction(entry).fixes, list(fixes), "{content}");
            assert!(entry.warnings.is_empty(), "{content}: {:?}", entry.warnings);
        }
    }

    #[test]
    fn call_for_release() {
        // 04/2358    DCA via SITTR CFR VOLUME:VOLUME 2359-0300 ZID:CLT
        let entry = line_1212("04/2358    DCA via SITTR CFR VOLUME:VOLUME 2359-0300 ZID:CLT");
        assert_eq!(
            *cfr(&entry),
            Cfr {
                origin: None,
                scope: airports(&["DCA"]),
                fixes: list(&["SITTR"]),
                tags: vec![tag("VOLUME", "VOLUME")],
                window: resolve_window("2359-0300", at("2026-12-04T23:58:00Z")),
            }
        );
        assert_eq!(
            cfr(&entry).window.as_ref().map(|w| (w.start, w.end)),
            Some((at("2026-12-04T23:59:00Z"), at("2026-12-05T03:00:00Z")))
        );
        assert_eq!(entry.facilities, pair("ZID", &["CLT"]));
        assert!(entry.warnings.is_empty());

        // a header of the 4th on a post of the 5th at 01:12
        let entry = line_1212("04/0050    DCA via HVQ/SITTR CFR  VOLUME:VOLUME 2359-0300 ZID:BNA");
        let hvq = cfr(&entry);
        assert_eq!(hvq.fixes, list(&["HVQ", "SITTR"]));
        let window = hvq.window.clone().unwrap();
        assert_eq!(
            (window.start, window.end),
            (at("2026-12-04T23:59:00Z"), at("2026-12-05T03:00:00Z"))
        );
        assert_eq!(entry.facilities, pair("ZID", &["BNA"]));
        let header = entry.header.as_ref().unwrap();
        assert_eq!(header.time, Some(at("2026-12-04T00:50:00Z")));
        assert!(header.suspect);
        assert!(entry.warnings.is_empty());
    }

    #[test]
    fn call_for_release_without_via() {
        for (raw, origin, pair_) in [
            (
                "TPA DEPS TO MCO CFR VOLUME:VOLUME 0030-0300 TPA:F11",
                "TPA",
                pair("TPA", &["F11"]),
            ),
            (
                "JAX DEPS TO MCO CFR VOLUME:VOLUME 0030-0300 JAX:ZJX",
                "JAX",
                pair("JAX", &["ZJX"]),
            ),
        ] {
            let entry = line_1212(raw);
            let cfr = cfr(&entry);
            assert_eq!(cfr.origin.as_deref(), Some(origin), "{raw}");
            assert_eq!(cfr.scope, airports(&["MCO"]));
            assert_eq!(cfr.fixes, Fixes::All);
            assert_eq!(cfr.tags, [tag("VOLUME", "VOLUME")]);
            let window = cfr.window.clone().unwrap();
            assert_eq!(
                (window.start, window.end),
                (at("2026-12-12T00:30:00Z"), at("2026-12-12T03:00:00Z"))
            );
            assert_eq!(entry.facilities, pair_);
            assert_eq!(entry.warnings, [Warning::NoHeader]);
        }
    }

    #[test]
    fn delay_report() {
        // 27/2353    ZBW A/D for BOS +45/2353/7+  FIX/NAVAID:SEETS VOLUME:VOLUME
        let entry =
            line_1212("27/2353    ZBW A/D for BOS +45/2353/7+  FIX/NAVAID:SEETS VOLUME:VOLUME");
        let EntryKind::Delay(delay) = &entry.kind else {
            panic!("not a delay: {entry:?}");
        };
        assert_eq!(
            *delay,
            Delay {
                facility: "ZBW".to_string(),
                delay_type: "A/D".to_string(),
                airport: "BOS".to_string(),
                report: "+45/2353/7+".to_string(),
                trend: Some("+".to_string()),
                minutes: Some(45),
                as_of: Some("2353".to_string()),
                as_of_time: Some(at("2026-11-27T23:53:00Z")),
                count: Some(7),
                count_plus: true,
                fixes: list(&["SEETS"]),
                tags: vec![tag("VOLUME", "VOLUME")],
            }
        );
        assert_eq!(entry.facilities, None);
        assert!(entry.warnings.is_empty());

        // posted at 00:00 on the 28th: 2358 is the 27th
        let entry =
            line_1212("28/0000    ZBW A/D for BOS +30/2358/5  FIX/NAVAID:PROVI VOLUME:VOLUME");
        let EntryKind::Delay(delay) = &entry.kind else {
            panic!("not a delay: {entry:?}");
        };
        assert_eq!(delay.minutes, Some(30));
        assert_eq!(delay.as_of_time, Some(at("2026-11-27T23:58:00Z")));
        assert_eq!((delay.count, delay.count_plus), (Some(5), false));
        assert_eq!(delay.fixes, list(&["PROVI"]));
        assert!(entry.warnings.is_empty());
    }

    #[test]
    fn fixes_joined_by_a_slash() {
        for (raw, fixes) in [
            (
                "04/2247 DCA via FIMPA/POMYK 80 MIT (40 NO COMP) PER ROUTE EXCL:PROPS VOLUME:VOLUME 2330-0400 ZDC:ZID",
                &["FIMPA", "POMYK"][..],
            ),
            (
                "MCO via PRICY/JOKRS 30 MIT AS ONE VOLUME:VOLUME EXCL:PROPS 2359-0300 ZJX:ZMA",
                &["PRICY", "JOKRS"],
            ),
            (
                "MCO via ZJX78COMBINED/ZJX17COMBINED 25 MIT AS ONE VOLUME:VOLUME EXCL:PROPS 0030-0300 ZJX:ZTL",
                &["ZJX78COMBINED", "ZJX17COMBINED"],
            ),
            (
                "MCO via SNFLD/GTOUT 25 MIT VOLUME:VOLUME EXCL:PROPS 0140-0300 F11:ZJX",
                &["SNFLD", "GTOUT"],
            ),
        ] {
            assert_eq!(restriction(&line_1212(raw)).fixes, list(fixes), "{raw}");
        }
    }

    #[test]
    fn origin_deps_to() {
        let entry = line_1212(
            "CLT DEPS TO MCO via ZJX66COMBINED 20 MIT AS ONE VOLUME:VOLUME EXCL:NONE 0030-0300 ZJX:CLT",
        );
        let clt = restriction(&entry);
        assert_eq!(clt.origin.as_deref(), Some("CLT"));
        assert_eq!(clt.scope, airports(&["MCO"]));
        assert_eq!(clt.fixes, list(&["ZJX66COMBINED"]));
        assert_eq!((clt.miles, clt.spacing.clone()), (20, Some(Spacing::AsOne)));
        assert_eq!(clt.tags, [tag("VOLUME", "VOLUME"), tag("EXCL", "NONE")]);
        assert_eq!(entry.facilities, pair("ZJX", &["CLT"]));
        // the origin is left out of the JSON of a line without one
        let mco = line_1212(
            "MCO via ZJX66COMBINED 40 MIT AS ONE VOLUME:VOLUME EXCL:PROPS 0030-0300 ZJX:ZTL",
        );
        assert_eq!(restriction(&mco).origin, None);
        assert!(
            serde_json::to_value(&mco.kind)
                .unwrap()
                .get("origin")
                .is_none()
        );
        assert_eq!(
            serde_json::to_value(&entry.kind).unwrap()["origin"],
            serde_json::json!("CLT")
        );
    }

    /// Spaces around the dash are a small typo (the owner, 2026-12-13): the
    /// window reads and shows as `HHMM-HHMM`.
    #[test]
    fn window_with_spaces_around_the_dash() {
        for (raw, text, start, end) in [
            (
                "06/0000   MSY via MCB 10 MIT EXCL:PROPS VOLUME:VOLUME 0000 - 0300 ZHU:ZME",
                "0000-0300",
                "2026-12-07T00:00:00Z",
                "2026-12-07T03:00:00Z",
            ),
            (
                "06/0023   MSY via LSU 15 MIT EXCL:PROPS VOLUME:VOLUME 0030- 0300 ZHU:ZFW",
                "0030-0300",
                "2026-12-07T00:30:00Z",
                "2026-12-07T03:00:00Z",
            ),
            (
                "06/0130   MSY via SJI 15 MIT AS ONE EXCL:PROPS VOLUME:VOLUME 0130 - 0230 ZHU:ZTL",
                "0130-0230",
                "2026-12-07T01:30:00Z",
                "2026-12-07T02:30:00Z",
            ),
        ] {
            let entry = line_1212(raw);
            let window = restriction(&entry).window.clone().unwrap();
            assert_eq!(
                (window.text.as_str(), window.start, window.end),
                (text, at(start), at(end)),
                "{raw}"
            );
            // the line itself keeps the spaces
            assert_eq!(entry.raw, raw);
            assert!(entry.warnings.is_empty(), "{raw}");
        }
        // invented: `-` glued to the end, and a bad time as written
        let message = parse(
            "21/0100 DEN via TOMSN 20 MIT 0100 -0300 ZDV:ZKC\n21/0100 DEN via TOMSN 20 MIT 0100 - 2500 ZDV:ZKC",
        );
        assert_eq!(
            restriction(&message.entries[0])
                .window
                .as_ref()
                .unwrap()
                .text,
            "0100-0300"
        );
        assert_eq!(restriction(&message.entries[1]).window, None);
        assert_eq!(
            message.entries[1].warnings,
            [Warning::BadTime {
                text: "0100 - 2500".to_string()
            }]
        );
    }

    #[test]
    fn several_requesters() {
        for raw in [
            "05/0330 IAD via ALL CANCEL MIT ZDC,PCT:ALL",
            "05/0330 BWI via ALL CANCEL MIT ZDC,PCT:ALL",
            "05/0340 DCA via ALL CANCEL MIT ZDC,PCT:ALL",
        ] {
            let entry = line_1212(raw);
            assert_eq!(cancel(&entry).fixes, Fixes::All, "{raw}");
            assert_eq!(entry.facilities, requesters(&["ZDC", "PCT"], &["ALL"]));
            assert!(entry.warnings.is_empty(), "{raw}");
        }
        let entry = line_1212("06/0300   MSY via ALL CANCEL MIT ZHU,MSY:ZFW,ZME,ZTL,ZJX");
        assert_eq!(cancel(&entry).scope, airports(&["MSY"]));
        assert_eq!(
            entry.facilities,
            requesters(&["ZHU", "MSY"], &["ZFW", "ZME", "ZTL", "ZJX"])
        );
        let pair = entry.facilities.as_ref().unwrap();
        assert_eq!(pair.requesters().collect::<Vec<_>>(), ["ZHU", "MSY"]);
        // a pair with one requester has no `more_requesters` in its JSON
        assert_eq!(
            serde_json::to_string(&FacilityPair {
                requester: "ZDC".to_string(),
                more_requesters: Vec::new(),
                providers: strings(&["ALL"]),
            })
            .unwrap(),
            r#"{"requester":"ZDC","providers":["ALL"]}"#
        );
    }

    #[test]
    fn forms_seen_once() {
        // no colon after DEP: not a config, kept as a note
        let entry = line_1212("06/0040   MSY IMC  ARR:20 DEP29 AAR(Strat):45 ADR:45");
        assert_eq!(
            note_text(&entry),
            "MSY IMC ARR:20 DEP29 AAR(Strat):45 ADR:45"
        );
        assert_eq!(entry.facilities, None);
        assert!(entry.warnings.is_empty());
        // an alternate in parentheses: 80 MIT, the rest left unread
        let entry = line_1212(
            "04/2247 DCA via FIMPA/POMYK 80 MIT (40 NO COMP) PER ROUTE EXCL:PROPS VOLUME:VOLUME 2330-0400 ZDC:ZID",
        );
        let fimpa = restriction(&entry);
        assert_eq!(
            (fimpa.miles, fimpa.spacing.clone(), fimpa.alt.clone()),
            (80, None, None)
        );
        assert_eq!(fimpa.tags, [tag("EXCL", "PROPS"), tag("VOLUME", "VOLUME")]);
        assert_eq!(entry.facilities, pair("ZDC", &["ZID"]));
        assert_eq!(
            entry.warnings,
            [Warning::UnreadText {
                text: "(40 NO COMP) PER ROUTE".to_string()
            }]
        );
    }

    #[test]
    fn forms_that_already_worked() {
        // provider CZYZ, four airports
        let entry = line_1212(
            "27/2300 BOS,JFK,LGA,EWR via ALL 25 MIT PER STREAM EXCL:PROPS VOLUME:VOLUME 2359-0330 ZOB:CZYZ",
        );
        assert_eq!(
            restriction(&entry).scope,
            airports(&["BOS", "JFK", "LGA", "EWR"])
        );
        assert_eq!(entry.facilities, pair("ZOB", &["CZYZ"]));
        // EXCL:NONE, requester PCT
        let entry =
            line_1212("04/2247 DCA via CLIPR 35 MIT EXCL:NONE VOLUME:VOLUME 2330-0400 PCT:ZNY");
        assert_eq!(restriction(&entry).tags[0], tag("EXCL", "NONE"));
        assert_eq!(entry.facilities, pair("PCT", &["ZNY"]));
        // requester A90
        let entry = line_1212("28/0030    BOS via JFUND 10 MIT VOLUME:VOLUME 0030-0400 A90:ZBW");
        assert_eq!(entry.facilities, pair("A90", &["ZBW"]));
        // requester EUG; a cancel for every provider
        let entry =
            line_1212("04/0215    EUG via CVO 20 MIT TYPE:JET VOLUME:VOLUME 0215-0400 EUG:ZSE");
        assert_eq!(entry.facilities, pair("EUG", &["ZSE"]));
        let entry = line_1212("04/0327 EUG via ALL CANCEL MIT ZSE:ALL");
        assert_eq!(entry.facilities, pair("ZSE", &["ALL"]));
        // a header of the 6th on a post of the 6th at 23:56, read as written
        let entry = line_1212("06/0000   MSY via TBD 15 MIT EXCL:PROPS 0000 - 0300 MSY:ZHU");
        let header = entry.header.as_ref().unwrap();
        assert_eq!(header.time, Some(at("2026-12-06T00:00:00Z")));
        assert!(header.suspect);
        // the config and the resume
        let entry =
            line_1212("28/0029    BOS    LVMC    ARR:22L/27 DEP:22L/22R    AAR(Strat):42 ADR:42");
        assert_eq!(config(&entry).dep, strings(&["22L", "22R"]));
        let entry = line_1212("06/0105   RESUME MSY via HRV 10 MIT 0114 MSY:ZHU");
        let EntryKind::Resume(resume) = &entry.kind else {
            panic!("not a resume: {entry:?}");
        };
        assert_eq!(resume.from, Some(at("2026-12-07T01:14:00Z")));
        assert!(entry.warnings.is_empty());
    }

    // 9. the 2026-12-12 export replayed

    /// `(requester, provider, status)` of each restriction leg whose raw text has `raw`.
    fn leg_states(board: &Board, raw: &str) -> Vec<(String, String, LegStatus)> {
        legs(board, raw)
            .iter()
            .map(|leg| {
                (
                    leg.requester.clone().unwrap(),
                    leg.provider.clone().unwrap(),
                    leg.status,
                )
            })
            .collect()
    }

    fn stop_states(board: &Board, raw: &str) -> Vec<(String, String, LegStatus)> {
        board
            .stops
            .iter()
            .filter(|leg| leg.raw.contains(raw))
            .map(|leg| {
                (
                    leg.requester.clone().unwrap(),
                    leg.provider.clone().unwrap(),
                    leg.status,
                )
            })
            .collect()
    }

    fn cfr_states(board: &Board, raw: &str) -> Vec<(String, String, LegStatus)> {
        board
            .cfrs
            .iter()
            .filter(|leg| leg.raw.contains(raw))
            .map(|leg| {
                (
                    leg.requester.clone().unwrap(),
                    leg.provider.clone().unwrap(),
                    leg.status,
                )
            })
            .collect()
    }

    fn state(requester: &str, provider: &str, status: LegStatus) -> (String, String, LegStatus) {
        (requester.to_string(), provider.to_string(), status)
    }

    #[test]
    fn replay_eug_cancel_for_all_providers() {
        // 04/0215 EUG via OED ... ZSE:ZOA, 04/0215 EUG via CVO ... EUG:ZSE,
        // then 04/0327 EUG via ALL CANCEL MIT ZSE:ALL
        let board = board(&posts_1212(), at("2026-12-04T03:30:00Z"));
        assert_eq!(
            leg_states(&board, "EUG via"),
            [
                state("ZSE", "ZOA", LegStatus::Cancelled),
                state("EUG", "ZSE", LegStatus::Active),
            ]
        );
        assert_eq!(
            legs(&board, "EUG via OED")[0]
                .ended_by
                .as_ref()
                .unwrap()
                .message_id,
            "1578251076761817182"
        );
    }

    #[test]
    fn replay_inside_the_psb_stops() {
        let posts = posts_1212();
        // 04/2350 IAD (and DCA) via PSB STOP VOLUME:VOLUME 2300-0300 ZOB:ZAU
        let board_0100 = board(&posts, at("2026-12-05T01:00:00Z"));
        assert_eq!(
            stop_states(&board_0100, "via PSB STOP"),
            [
                state("ZOB", "ZAU", LegStatus::Active),
                state("ZOB", "ZAU", LegStatus::Active),
            ]
        );
        assert_eq!(
            leg_states(&board_0100, "DCA via PSB 60 MIT"),
            [state("ZOB", "ZYZ", LegStatus::Active)]
        );
        // 04/2358 DCA via SITTR CFR 2359-0300 ZID:CLT; HVQ/SITTR is posted at 01:12
        assert_eq!(
            cfr_states(&board_0100, "CFR"),
            [state("ZID", "CLT", LegStatus::Active)]
        );
        let board_0115 = board(&posts, at("2026-12-05T01:15:00Z"));
        assert_eq!(
            cfr_states(&board_0115, "CFR"),
            [
                state("ZID", "CLT", LegStatus::Active),
                state("ZID", "BNA", LegStatus::Active),
            ]
        );
        // the window ends at 03:00
        let board_0310 = board(&posts, at("2026-12-05T03:10:00Z"));
        assert_eq!(
            stop_states(&board_0310, "via PSB STOP"),
            [
                state("ZOB", "ZAU", LegStatus::Expired),
                state("ZOB", "ZAU", LegStatus::Expired),
            ]
        );
        assert!(
            board_0310
                .cfrs
                .iter()
                .all(|leg| leg.status == LegStatus::Expired)
        );
    }

    #[test]
    fn replay_cancels_with_two_requesters() {
        let posts = posts_1212();
        let iad_cancel = "1578615131368067072";
        let dca_cancel = "1578616674179883146";
        let of = |board: &Board, airport: &str, requesters: &[&str]| -> Vec<RestrictionLeg> {
            board
                .restrictions
                .iter()
                .filter(|leg| leg.posted_at >= at("2026-12-04T00:00:00Z"))
                .filter(|leg| leg.scope == airports(&[airport]))
                .filter(|leg| requesters.contains(&leg.requester.as_deref().unwrap()))
                .cloned()
                .collect()
        };
        // 05/0330 IAD via ALL CANCEL MIT ZDC,PCT:ALL (and BWI, which has no legs)
        let board_0335 = board(&posts, at("2026-12-05T03:35:00Z"));
        let iad = of(&board_0335, "IAD", &["ZDC", "PCT"]);
        assert_eq!(iad.len(), 10);
        for leg in &iad {
            assert_eq!(leg.status, LegStatus::Cancelled, "{}", leg.raw);
            assert_eq!(leg.ended_by.as_ref().unwrap().message_id, iad_cancel);
        }
        // ZOB asked for IAD via BRNDN 20 MIT: not ZDC's or PCT's to cancel
        assert_eq!(
            leg_states(&board_0335, "IAD via BRNDN 20 MIT"),
            [state("ZOB", "ZID", LegStatus::Active)]
        );
        // DCA isn't cancelled until 03:39
        let dca = of(&board_0335, "DCA", &["ZDC", "PCT"]);
        assert_eq!(dca.len(), 15);
        assert!(dca.iter().all(|leg| leg.status != LegStatus::Cancelled));
        assert_eq!(
            leg_states(&board_0335, "05/0240 DCA via JOOLI"),
            [state("ZDC", "ZTL", LegStatus::Active)]
        );
        assert_eq!(
            leg_states(&board_0335, "04/2247 DCA via JOOLI"),
            [state("ZDC", "ZTL", LegStatus::Superseded)]
        );
        assert!(
            board_0335
                .restrictions
                .iter()
                .all(|leg| !leg.raw.contains("BWI"))
        );

        // 05/0340 DCA via ALL CANCEL MIT ZDC,PCT:ALL
        let board_0345 = board(&posts, at("2026-12-05T03:45:00Z"));
        let dca = of(&board_0345, "DCA", &["ZDC", "PCT"]);
        assert_eq!(dca.len(), 15);
        for leg in &dca {
            assert_eq!(leg.status, LegStatus::Cancelled, "{}", leg.raw);
            assert_eq!(leg.ended_by.as_ref().unwrap().message_id, dca_cancel);
        }
        assert_eq!(
            leg_states(&board_0345, "04/2350   DCA via BUCKO 60 MIT"),
            [state("ZOB", "ZID", LegStatus::Active)]
        );
    }

    #[test]
    fn replay_after_the_deleted_post() {
        let posts = posts_1212();
        let deleted = "1579299857863155745";
        let post = posts
            .iter()
            .find(|post| post.message_id == deleted)
            .unwrap();
        assert!(post.parsed.deleted && post.parsed.entries.is_empty());
        let log = full_log(&posts);
        let lines: Vec<&LogLine> = log
            .iter()
            .filter(|line| line.message_id == deleted)
            .collect();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].deleted && lines[0].entry.is_none());

        // posted at 00:53 on the 7th; nothing on the board comes from it
        let board_0100 = board(&posts, at("2026-12-07T01:00:00Z"));
        assert!(
            board_0100
                .restrictions
                .iter()
                .all(|leg| leg.entry.message_id != deleted)
        );
        assert!(
            board_0100
                .stops
                .iter()
                .all(|leg| leg.entry.message_id != deleted)
        );
        assert!(
            board_0100
                .cfrs
                .iter()
                .all(|leg| leg.entry.message_id != deleted)
        );
        assert!(
            board_0100
                .notes
                .iter()
                .all(|note| note.entry.message_id != deleted)
        );
        let msy: Vec<(String, String, LegStatus)> = leg_states(&board_0100, "MSY via");
        assert_eq!(
            msy,
            [
                state("ZHU", "ZME", LegStatus::Active),
                state("ZHU", "ZTL", LegStatus::Active),
                state("MSY", "ZHU", LegStatus::Active),
                state("MSY", "ZHU", LegStatus::Active),
                state("MSY", "ZHU", LegStatus::Active),
                state("ZHU", "ZFW", LegStatus::Active),
                state("ZHU", "ZJX", LegStatus::Active),
            ]
        );
        assert!(stop_states(&board_0100, "MSY").is_empty());
        // the DEP29 line is the one recent note
        let notes: Vec<&str> = board_0100.notes.iter().map(|n| n.text.as_str()).collect();
        assert_eq!(notes, ["MSY IMC ARR:20 DEP29 AAR(Strat):45 ADR:45"]);

        // 06/0105 RESUME MSY via HRV 10 MIT 0114 MSY:ZHU: no stop to resume
        let board_0120 = board(&posts, at("2026-12-07T01:20:00Z"));
        assert_eq!(
            leg_states(&board_0120, "RESUME MSY via HRV"),
            [state("MSY", "ZHU", LegStatus::Active)]
        );
        assert!(stop_states(&board_0120, "MSY").is_empty());
    }

    #[test]
    fn replay_msy_cancel_with_two_requesters() {
        // 06/0300 MSY via ALL CANCEL MIT ZHU,MSY:ZFW,ZME,ZTL,ZJX (posted 02:57)
        let board = board(&posts_1212(), at("2026-12-07T02:58:00Z"));
        let cancel = "1579331067356123259";
        assert_eq!(
            leg_states(&board, "MSY via"),
            [
                // MCB, SJI 10 MIT 0000 - 0300
                state("ZHU", "ZME", LegStatus::Cancelled),
                state("ZHU", "ZTL", LegStatus::Cancelled),
                // AWDAD, LGECY, TBD: ZHU provides them, and isn't a provider of the cancel
                state("MSY", "ZHU", LegStatus::Active),
                state("MSY", "ZHU", LegStatus::Active),
                state("MSY", "ZHU", LegStatus::Active),
                // LSU, MURRY
                state("ZHU", "ZFW", LegStatus::Cancelled),
                state("ZHU", "ZJX", LegStatus::Cancelled),
                // RESUME MSY via HRV 10 MIT 0114 MSY:ZHU
                state("MSY", "ZHU", LegStatus::Active),
                // SJI 15 and 20 MIT ended at 02:30, SJI 40 MIT runs to 03:00
                state("ZHU", "ZTL", LegStatus::Expired),
                state("ZHU", "ZTL", LegStatus::Expired),
                state("ZHU", "ZTL", LegStatus::Cancelled),
            ]
        );
        assert!(
            board
                .restrictions
                .iter()
                .filter(|leg| leg.status == LegStatus::Cancelled && leg.raw.contains("MSY"))
                .all(|leg| leg.ended_by.as_ref().unwrap().message_id == cancel)
        );
    }

    #[test]
    fn replay_mco_stops_and_superseded_mit() {
        let posts = posts_1212();
        let board_0145 = board(&posts, at("2026-12-12T01:45:00Z"));
        // six stops from ZJX to ZTL with a reroute, one to ZDC, one to ZHU, one from F11
        let stops: Vec<(String, String, LegStatus, Option<&str>)> = board_0145
            .stops
            .iter()
            .filter(|leg| leg.scope == airports(&["MCO"]))
            .map(|leg| {
                (
                    leg.requester.clone().unwrap(),
                    leg.provider.clone().unwrap(),
                    leg.status,
                    leg.reroute.as_deref(),
                )
            })
            .collect();
        let active = |requester: &str, provider: &str, reroute: &'static str| {
            (
                requester.to_string(),
                provider.to_string(),
                LegStatus::Active,
                Some(reroute),
            )
        };
        assert_eq!(
            stops,
            [
                active("ZJX", "ZDC", "SNFLD/GTOUT"),
                active("ZJX", "ZTL", "ZJAYX"),
                active("ZJX", "ZTL", "ZJAYX"),
                active("ZJX", "ZTL", "ZJAYX"),
                active("ZJX", "ZTL", "ZJAYX"),
                active("ZJX", "ZTL", "ZJAYX GRNCH5"),
                active("ZJX", "ZTL", "ZJAYX GRNCH5"),
                active("ZJX", "ZHU", "BLVNS Y280 CHRGE PRICY5"),
                active("F11", "ZJX", "SNFLD"),
            ]
        );
        // F11:ZJX SNFLD/GTOUT 20, then 15 from 01:06, then 25 from 01:40
        let snfld: Vec<(u16, LegStatus)> = legs(&board_0145, "via SNFLD/GTOUT")
            .iter()
            .filter(|leg| leg.requester.as_deref() == Some("F11"))
            .map(|leg| (leg.miles, leg.status))
            .collect();
        assert_eq!(
            snfld,
            [
                (20, LegStatus::Superseded),
                (15, LegStatus::Superseded),
                (25, LegStatus::Active),
            ]
        );
        assert!(
            legs(&board_0145, "via SNFLD/GTOUT")
                .iter()
                .filter(|leg| leg.status == LegStatus::Superseded)
                .all(|leg| leg.ended_by.as_ref().unwrap().message_id == "1581123666610102365")
        );
        // ZJX:ZDC's 40 MIT on the same fixes is another pair
        assert_eq!(
            leg_states(&board_0145, "SNFLD/GTOUT 40 MIT"),
            [state("ZJX", "ZDC", LegStatus::Active)]
        );
        assert_eq!(
            cfr_states(&board_0145, "DEPS TO MCO CFR"),
            [
                state("TPA", "F11", LegStatus::Active),
                state("JAX", "ZJX", LegStatus::Active),
            ]
        );

        // at 01:10 the 15 MIT replaced the 20 MIT on SNFLD/GTOUT; GRNCH's 15 starts at 01:15
        let board_0110 = board(&posts, at("2026-12-12T01:10:00Z"));
        let f11 = |board: &Board, fixes: &str| -> Vec<(u16, LegStatus)> {
            legs(board, fixes)
                .iter()
                .filter(|leg| leg.requester.as_deref() == Some("F11"))
                .map(|leg| (leg.miles, leg.status))
                .collect()
        };
        assert_eq!(
            f11(&board_0110, "via SNFLD/GTOUT"),
            [(20, LegStatus::Superseded), (15, LegStatus::Active)]
        );
        assert_eq!(
            f11(&board_0110, "via GRNCH"),
            [(20, LegStatus::Active), (15, LegStatus::Upcoming)]
        );
    }

    #[test]
    fn delays_are_shown_like_notes() {
        let posts = posts_1212();
        // 27/2353 ... +45/2353/7+ FIX/NAVAID:SEETS (posted 23:54), 28/0000 ... PROVI (00:00)
        let fixes = |board: &Board| -> Vec<Fixes> {
            board.delays.iter().map(|d| d.delay.fixes.clone()).collect()
        };
        let board_0005 = board(&posts, at("2026-11-28T00:05:00Z"));
        assert_eq!(fixes(&board_0005), [list(&["PROVI"]), list(&["SEETS"])]);
        assert_eq!(
            fixes(&board(&posts, at("2026-11-28T03:58:00Z"))),
            [list(&["PROVI"])]
        );
        assert!(board(&posts, at("2026-11-28T04:05:00Z")).delays.is_empty());
        // ZDV's panel leaves out ZBW's delays for BOS
        assert!(zdv_board(&board_0005, &["KDEN"]).delays.is_empty());
        assert_eq!(facility_board(&board_0005, &["ZBW"], &[]).delays.len(), 2);
        assert_eq!(facility_board(&board_0005, &[], &["KBOS"]).delays.len(), 2);
    }

    #[test]
    fn zdv_panel_2026_12_12() {
        // no line names ZDV or an IDS airport
        let posts = posts_1212();
        let ids_airports = [
            "KDEN", "KAPA", "KASE", "KBJC", "KCFO", "KCOS", "KCYS", "KEGE", "KFMN", "KFNL", "KGJT",
            "KGUR", "KPUB", "KRAP", "KCPR",
        ];
        for now in [
            "2026-11-28T00:05:00Z",
            "2026-12-04T03:30:00Z",
            "2026-12-05T01:00:00Z",
            "2026-12-05T03:35:00Z",
            "2026-12-07T01:00:00Z",
            "2026-12-07T02:58:00Z",
            "2026-12-12T01:45:00Z",
        ] {
            let full = board(&posts, at(now));
            let zdv = zdv_board(&full, &ids_airports);
            assert!(zdv.restrictions.is_empty(), "{now}");
            assert!(zdv.stops.is_empty(), "{now}");
            assert!(zdv.cfrs.is_empty(), "{now}");
            assert!(zdv.configs.is_empty(), "{now}");
            assert!(zdv.delays.is_empty(), "{now}");
            assert_eq!(zdv.notes, full.notes, "{now}");
        }
    }

    // 10. invented variants of the new forms

    fn post(message_id: &str, posted_at: &str, content: &str) -> Post {
        let posted_at = at(posted_at);
        Post {
            message_id: message_id.to_string(),
            posted_at,
            parsed: parse_message(content, posted_at),
        }
    }

    #[test]
    fn headerless_line_after_a_header() {
        // a stop or cancel without a header is its own entry; a note continues
        let message = parse(
            "```21/0100 DEN via TOMSN 20 MIT 0100-0300 ZDV:ZKC\nDEN via RAMMS STOP 0100-0300 ZDV:ZKC\nDEN via ALL CANCEL MIT ZDV:ZKC\n21/0105 ZDV EXPECT\nDELAYS```",
        );
        let kinds: Vec<&str> = message.entries.iter().map(|e| kind_name(&e.kind)).collect();
        assert_eq!(kinds, ["restriction", "stop", "cancel", "note"]);
        let lines: Vec<u16> = message.entries.iter().map(|e| e.line).collect();
        assert_eq!(lines, [0, 1, 2, 3]);
        assert_eq!(message.entries[1].header, None);
        assert_eq!(message.entries[1].warnings, [Warning::NoHeader]);
        assert_eq!(message.entries[3].raw, "21/0105 ZDV EXPECT\nDELAYS");
    }

    #[test]
    fn a_leg_per_requester() {
        let posts = [
            post(
                "1",
                "2026-11-21T01:00:00Z",
                "21/0100 DEN via TOMSN 20 MIT 0100-0300 ZDV,D01:ZKC",
            ),
            post(
                "2",
                "2026-11-21T01:30:00Z",
                "21/0130 DEN via ALL CANCEL MIT D01:ZKC",
            ),
        ];
        let board = board(&posts, at("2026-11-21T01:45:00Z"));
        assert_eq!(
            leg_states(&board, "TOMSN"),
            [
                state("ZDV", "ZKC", LegStatus::Active),
                state("D01", "ZKC", LegStatus::Cancelled),
            ]
        );
    }

    /// `CLT DEPS TO MCO via ...` is CLT departures only, and a cancel without
    /// an origin also ends it (the owner, 2026-12-13: "I would say so yeah").
    #[test]
    fn a_cancel_with_an_origin() {
        let restrictions = "MCO via ZJX66COMBINED 40 MIT 0030-0300 ZJX:CLT\nCLT DEPS TO MCO via ZJX66COMBINED 20 MIT 0030-0300 ZJX:CLT";
        let posted = "2026-12-12T00:00:00Z";
        let now = at("2026-12-12T01:00:00Z");
        // only the CLT departures
        let posts = [
            post("1", posted, restrictions),
            post(
                "2",
                "2026-12-12T00:40:00Z",
                "CLT DEPS TO MCO via ALL CANCEL MIT ZJX:CLT",
            ),
        ];
        let miles: Vec<(u16, LegStatus)> = board(&posts, now)
            .restrictions
            .iter()
            .map(|leg| (leg.miles, leg.status))
            .collect();
        assert_eq!(miles, [(40, LegStatus::Active), (20, LegStatus::Cancelled)]);
        assert_eq!(
            cancel(&posts[1].parsed.entries[0]).origin.as_deref(),
            Some("CLT")
        );
        // a cancel without an origin: every origin
        let posts = [
            post("1", posted, restrictions),
            post(
                "2",
                "2026-12-12T00:40:00Z",
                "MCO via ALL CANCEL MIT ZJX:CLT",
            ),
        ];
        assert!(
            board(&posts, now)
                .restrictions
                .iter()
                .all(|leg| leg.status == LegStatus::Cancelled)
        );
    }

    /// A `CANCEL MIT` does not lift a call for release (the owner,
    /// 2026-12-13: "I don't believe it does").
    #[test]
    fn cancel_mit_leaves_stops_and_calls_for_release() {
        let posts = [
            post(
                "1",
                "2026-12-12T00:00:00Z",
                "MCO via ALYNA STOP 0030-0300 ZJX:ZDC\nMCO via ALYNA CFR 0030-0300 ZJX:ZDC\nMCO via ALYNA 20 MIT 0030-0300 ZJX:ZDC",
            ),
            post(
                "2",
                "2026-12-12T00:40:00Z",
                "MCO via ALL CANCEL MIT ZJX:ALL",
            ),
        ];
        let board = board(&posts, at("2026-12-12T01:00:00Z"));
        assert_eq!(board.restrictions[0].status, LegStatus::Cancelled);
        assert_eq!(board.stops[0].status, LegStatus::Active);
        assert_eq!(board.cfrs[0].status, LegStatus::Active);
    }

    #[test]
    fn a_later_call_for_release_replaces_one() {
        let posts = [
            post(
                "1",
                "2026-12-04T23:58:00Z",
                "04/2358 DCA via SITTR CFR 2359-0300 ZID:CLT",
            ),
            post(
                "2",
                "2026-12-05T01:00:00Z",
                "05/0100 DCA via SITTR CFR 0100-0400 ZID:CLT",
            ),
        ];
        let at_0030 = board(&posts, at("2026-12-05T00:30:00Z"));
        assert_eq!(
            cfr_states(&at_0030, "SITTR"),
            [state("ZID", "CLT", LegStatus::Active)]
        );
        let at_0130 = board(&posts, at("2026-12-05T01:30:00Z"));
        assert_eq!(
            cfr_states(&at_0130, "SITTR"),
            [
                state("ZID", "CLT", LegStatus::Superseded),
                state("ZID", "CLT", LegStatus::Active),
            ]
        );
        assert_eq!(at_0130.cfrs[0].ended_by.as_ref().unwrap().message_id, "2");
    }

    #[test]
    fn delay_variants() {
        // a minus, no count plus, a fix list, and a report that doesn't read
        let message = parse(
            "21/0100 ZDV D/D for DEN -15/0055/3 FIX/NAVAID:TOMSN/RAMMS\n21/0100 ZDV A/D for DEN SOON",
        );
        let EntryKind::Delay(delay) = &message.entries[0].kind else {
            panic!("not a delay: {:?}", message.entries[0]);
        };
        assert_eq!(delay.delay_type, "D/D");
        assert_eq!(delay.trend.as_deref(), Some("-"));
        assert_eq!(
            (delay.minutes, delay.count, delay.count_plus),
            (Some(15), Some(3), false)
        );
        assert_eq!(delay.as_of_time, Some(at("2026-11-21T00:55:00Z")));
        assert_eq!(delay.fixes, list(&["TOMSN", "RAMMS"]));
        assert!(message.entries[0].warnings.is_empty());
        let EntryKind::Delay(delay) = &message.entries[1].kind else {
            panic!("not a delay: {:?}", message.entries[1]);
        };
        assert_eq!((delay.minutes, delay.as_of.as_deref()), (None, None));
        assert_eq!(delay.fixes, Fixes::All);
        assert_eq!(
            message.entries[1].warnings,
            [Warning::UnreadText {
                text: "SOON".to_string()
            }]
        );
        // not a delay: no `for`, or a type that isn't X/D
        let message = parse("21/0100 ZDV A/D DEN +15/0055/3\n21/0100 ZDV A/B for DEN +15/0055/3");
        assert!(message.entries.iter().all(|e| kind_name(&e.kind) == "note"));
    }
}
