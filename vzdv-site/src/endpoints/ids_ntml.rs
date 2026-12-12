//! The NTML panel on the IDS overview and the full log at `/ids/ntml`: what
//! the channel that follows vATCSCC's #ntml says, read from the messages
//! `vzdv-bot` stores (see `vzdv::ntml`). Rebuilt with each IDS snapshot.
//!
//! Kinds, statuses and warnings are shown by their serde names, so a kind the
//! parser learns later still shows up in the log, by its raw line.

use super::ids::{age, zulu};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::SqlitePool;
use std::collections::HashSet;
use vzdv::{
    ntml::{self, Board, EntryId, EntryKind, Fixes, LegStatus, Post, Scope},
    sql::{self, NtmlMessage},
};

/// What the IDS shows from the feed at one moment.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct NtmlView {
    pub panel: Panel,
    /// Newest post first; a post's entries in their order.
    pub log: Vec<LogRow>,
}

/// The overview's panel: ZDV's legs, the IDS airports' configs and the recent notes.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Panel {
    /// Active, then upcoming.
    pub legs: Vec<PanelLeg>,
    pub configs: Vec<PanelConfig>,
    pub notes: Vec<PanelNote>,
    /// "Last message 0045Z (12 min ago)", or that none came yet.
    pub last_message: String,
    /// How many entries of the last 36 hours were read as notes.
    pub read_as_notes: String,
}

/// One provider's part of a restriction or stop, where ZDV is requester or provider.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct PanelLeg {
    /// Unique in the panel.
    pub key: String,
    /// `active` or `upcoming`.
    pub status: String,
    pub status_label: String,
    /// "PHX", "ALL EXCL LAX, LAS, SAN", or "D10 to PHX" for a stop.
    pub destination: String,
    pub fixes: String,
    /// The MIT value with its spacing, or "STOP".
    pub restriction: String,
    /// "0030-0400Z", or "No window".
    pub window: String,
    /// "ZAB:ZDV".
    pub pair: String,
    pub raw: String,
}

/// The newest config of an IDS airport.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct PanelConfig {
    pub key: String,
    pub airport: String,
    /// "VMC · ARR 16L, 16R · DEP 25 · AAR 60 · ADR 40"
    pub text: String,
    pub time: String,
    pub stale: bool,
    pub raw: String,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct PanelNote {
    pub key: String,
    pub time: String,
    pub text: String,
    pub raw: String,
}

/// One line of the full log.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct LogRow {
    /// When the post was made: "21/0045Z".
    pub time: String,
    /// The post was deleted: this is its only line.
    pub deleted: bool,
    /// The parser's name for the entry's kind: `restriction`, `note`, ...
    pub kind: String,
    pub raw: String,
    pub status: String,
    pub warnings: Vec<String>,
}

/// The stored posts of the last [`ntml::DB_LOAD_WINDOW`] up to `now`, and
/// when the newest message up to `now` was posted.
pub(crate) async fn load(
    db: &SqlitePool,
    now: DateTime<Utc>,
) -> Result<(Vec<Post>, Option<DateTime<Utc>>), sqlx::Error> {
    let rows: Vec<NtmlMessage> = sqlx::query_as(sql::GET_NTML_MESSAGES_SINCE)
        .bind(now - ntml::DB_LOAD_WINDOW)
        .fetch_all(db)
        .await?;
    let latest: Option<NtmlMessage> = sqlx::query_as(sql::GET_LATEST_NTML_MESSAGE)
        .bind(now)
        .fetch_optional(db)
        .await?;
    let posts = rows
        .iter()
        .filter(|row| row.posted_at <= now)
        .map(Post::from_row)
        .collect();
    Ok((posts, latest.map(|row| row.posted_at)))
}

/// The panel and the log for `now`. `ids_airports` are ICAO ids.
pub(crate) fn view(
    posts: &[Post],
    latest: Option<DateTime<Utc>>,
    ids_airports: &[&str],
    now: DateTime<Utc>,
) -> NtmlView {
    let board = ntml::board(posts, now);
    NtmlView {
        panel: panel(&ntml::zdv_board(&board, ids_airports), posts, latest, now),
        log: log(posts, &board),
    }
}

/// A serde name as words: `per_stream` -> "per stream".
fn words(name: &str) -> String {
    name.replace('_', " ")
}

/// The serde name of a unit variant, or of the `type` of a tagged one.
fn serde_name(value: &impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(Value::String(name)) => name,
        Ok(Value::Object(map)) => map
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        _ => String::new(),
    }
}

/// A spacing as the log writes it: "PER STREAM", or the text of `other`.
fn spacing_text(spacing: &impl Serialize) -> String {
    match serde_json::to_value(spacing) {
        Ok(Value::String(name)) => words(&name).to_uppercase(),
        Ok(Value::Object(map)) => map
            .values()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}

/// A warning in words, with the text it is about: "bad number: 4O".
fn warning_text(warning: &impl Serialize) -> String {
    let Ok(Value::Object(map)) = serde_json::to_value(warning) else {
        return String::new();
    };
    let name = words(map.get("type").and_then(Value::as_str).unwrap_or("warning"));
    let details: Vec<&str> = map
        .iter()
        .filter(|(key, _)| *key != "type")
        .filter_map(|(_, value)| value.as_str())
        .collect();
    if details.is_empty() {
        name
    } else {
        format!("{name}: {}", details.join(" "))
    }
}

fn destination(scope: &Scope) -> String {
    match (scope.all, scope.except.is_empty()) {
        (true, true) => "ALL".to_string(),
        (true, false) => format!("ALL EXCL {}", scope.except.join(", ")),
        (false, _) => scope.airports.join(", "),
    }
}

fn fixes(fixes: &Fixes) -> String {
    match fixes {
        Fixes::List(list) => list.join(", "),
        Fixes::All => "ALL".to_string(),
    }
}

fn pair(requester: Option<&String>, provider: Option<&String>) -> String {
    match (requester, provider) {
        (Some(requester), Some(provider)) => format!("{requester}:{provider}"),
        (Some(requester), None) => requester.clone(),
        (None, _) => String::new(),
    }
}

fn window(window: Option<&String>, start: DateTime<Utc>, end: DateTime<Utc>) -> String {
    match window {
        Some(_) => format!("{}-{}Z", start.format("%H%M"), end.format("%H%M")),
        None => "No window".to_string(),
    }
}

/// Where a leg goes in the panel and what it says, if it is shown at all.
fn shown(status: LegStatus) -> Option<(u8, &'static str)> {
    match status {
        LegStatus::Active => Some((0, "Active")),
        LegStatus::Upcoming => Some((1, "Upcoming")),
        _ => None,
    }
}

/// Keys that stay unique even if two items would share one.
#[derive(Default)]
struct Keys(HashSet<String>);

impl Keys {
    fn unique(&mut self, key: String) -> String {
        let mut candidate = key.clone();
        let mut n = 1;
        while !self.0.insert(candidate.clone()) {
            n += 1;
            candidate = format!("{key}#{n}");
        }
        candidate
    }
}

fn entry_key(kind: &str, entry: &EntryId, provider: Option<&String>) -> String {
    format!(
        "{kind}:{}:{}:{}:{}",
        entry.message_id,
        entry.block,
        entry.line,
        provider.map_or("-", String::as_str)
    )
}

fn panel(zdv: &Board, posts: &[Post], latest: Option<DateTime<Utc>>, now: DateTime<Utc>) -> Panel {
    let mut keys = Keys::default();
    let mut legs: Vec<(u8, PanelLeg)> = Vec::new();
    // stops before restrictions with the same status
    for stop in &zdv.stops {
        let Some((rank, label)) = shown(stop.status) else {
            continue;
        };
        let to = destination(&stop.scope);
        let restriction = match &stop.reroute {
            Some(reroute) => format!("STOP, RRTE {reroute}"),
            None => "STOP".to_string(),
        };
        legs.push((
            rank,
            PanelLeg {
                key: keys.unique(entry_key("stop", &stop.entry, stop.provider.as_ref())),
                status: serde_name(&stop.status),
                status_label: label.to_string(),
                destination: match &stop.origin {
                    Some(origin) => format!("{origin} to {to}"),
                    None => to,
                },
                fixes: fixes(&stop.fixes),
                restriction,
                window: window(stop.window.as_ref(), stop.start, stop.end),
                pair: pair(stop.requester.as_ref(), stop.provider.as_ref()),
                raw: stop.raw.clone(),
            },
        ));
    }
    for leg in &zdv.restrictions {
        let Some((rank, label)) = shown(leg.status) else {
            continue;
        };
        let mut restriction = format!("{} MIT", leg.miles);
        if let Some(spacing) = &leg.spacing {
            restriction = format!("{restriction} {}", spacing_text(spacing));
        }
        if let Some(alt) = &leg.alt {
            restriction = format!("{restriction}, {} MIT", alt.miles);
            if let Some(condition) = &alt.condition {
                restriction = format!("{restriction} {condition}");
            }
        }
        legs.push((
            rank,
            PanelLeg {
                key: keys.unique(entry_key("mit", &leg.entry, leg.provider.as_ref())),
                status: serde_name(&leg.status),
                status_label: label.to_string(),
                destination: destination(&leg.scope),
                fixes: fixes(&leg.fixes),
                restriction,
                window: window(leg.window.as_ref(), leg.start, leg.end),
                pair: pair(leg.requester.as_ref(), leg.provider.as_ref()),
                raw: leg.raw.clone(),
            },
        ));
    }
    legs.sort_by_key(|(rank, _)| *rank);

    let configs = zdv
        .configs
        .iter()
        .map(|item| {
            let config = &item.config;
            let mut parts: Vec<String> = config.weather.iter().cloned().collect();
            if !config.arr.is_empty() {
                parts.push(format!("ARR {}", config.arr.join(", ")));
            }
            if !config.dep.is_empty() {
                parts.push(format!("DEP {}", config.dep.join(", ")));
            }
            if let Some(aar) = config.aar {
                parts.push(format!("AAR {aar}"));
            }
            if let Some(adr) = config.adr {
                parts.push(format!("ADR {adr}"));
            }
            PanelConfig {
                key: keys.unique(format!("config:{}", config.airport.to_ascii_uppercase())),
                airport: config.airport.clone(),
                text: parts.join(" · "),
                time: zulu(item.posted_at),
                stale: item.stale,
                raw: item.raw.clone(),
            }
        })
        .collect();
    let notes = zdv
        .notes
        .iter()
        .map(|note| PanelNote {
            key: keys.unique(entry_key("note", &note.entry, None)),
            time: zulu(note.posted_at),
            text: note.text.clone(),
            raw: note.raw.clone(),
        })
        .collect();

    let read_as_notes = posts
        .iter()
        .flat_map(|post| &post.parsed.entries)
        .filter(|entry| matches!(entry.kind, EntryKind::Note(_)))
        .count();
    Panel {
        legs: legs.into_iter().map(|(_, leg)| leg).collect(),
        configs,
        notes,
        last_message: match latest {
            Some(time) => format!("Last message {} ({})", zulu(time), age(time, now)),
            None => "No message received yet".to_string(),
        },
        read_as_notes: match read_as_notes {
            1 => "1 entry read as a note in 36 h".to_string(),
            n => format!("{n} entries read as notes in 36 h"),
        },
    }
}

/// What became of an entry, as the board says now.
fn status(id: &EntryId, kind: &EntryKind, board: &Board) -> String {
    if matches!(
        kind,
        EntryKind::Restriction(_) | EntryKind::Resume(_) | EntryKind::Stop(_)
    ) {
        // the status of each of its legs, providers grouped by status
        let legs = board
            .restrictions
            .iter()
            .filter(|leg| leg.entry == *id)
            .map(|leg| (leg.status, &leg.provider))
            .chain(
                board
                    .stops
                    .iter()
                    .filter(|stop| stop.entry == *id)
                    .map(|stop| (stop.status, &stop.provider)),
            );
        let mut groups: Vec<(String, Vec<String>)> = Vec::new();
        for (status, provider) in legs {
            let name = words(&serde_name(&status));
            let provider = provider.clone().unwrap_or_default();
            match groups.iter_mut().find(|(group, _)| *group == name) {
                Some((_, providers)) => providers.push(provider),
                None => groups.push((name, vec![provider])),
            }
        }
        return match groups.as_slice() {
            [(name, _)] => name.clone(),
            _ => groups
                .iter()
                .map(|(name, providers)| format!("{name} for {}", providers.join(", ")))
                .collect::<Vec<_>>()
                .join("; "),
        };
    }
    if matches!(kind, EntryKind::Config(_)) {
        return match board.configs.iter().find(|config| config.entry == *id) {
            Some(config) if config.stale => "current, stale".to_string(),
            Some(_) => "current".to_string(),
            None => "replaced".to_string(),
        };
    }
    if matches!(kind, EntryKind::Cancel(_)) {
        let ended = board
            .restrictions
            .iter()
            .filter(|leg| leg.ended_by.as_ref() == Some(id))
            .count();
        return match ended {
            0 => "matched no leg".to_string(),
            1 => "ended 1 leg".to_string(),
            n => format!("ended {n} legs"),
        };
    }
    if matches!(kind, EntryKind::Note(_)) && board.notes.iter().any(|note| note.entry == *id) {
        return "on the panel".to_string();
    }
    String::new()
}

fn log(posts: &[Post], board: &Board) -> Vec<LogRow> {
    let mut groups: Vec<Vec<LogRow>> = Vec::new();
    let mut current: Option<String> = None;
    for line in ntml::full_log(posts) {
        if current.as_ref() != Some(&line.message_id) {
            groups.push(Vec::new());
            current = Some(line.message_id.clone());
        }
        let time = line.posted_at.format("%d/%H%MZ").to_string();
        let row = match &line.entry {
            None => LogRow {
                time,
                deleted: true,
                kind: String::new(),
                raw: String::new(),
                status: String::new(),
                warnings: Vec::new(),
            },
            Some(entry) => {
                let id = EntryId {
                    message_id: line.message_id.clone(),
                    block: entry.block,
                    line: entry.line,
                };
                LogRow {
                    time,
                    deleted: false,
                    kind: serde_name(&entry.kind),
                    raw: entry.raw.clone(),
                    status: status(&id, &entry.kind, board),
                    warnings: entry.warnings.iter().map(warning_text).collect(),
                }
            }
        };
        if let Some(group) = groups.last_mut() {
            group.push(row);
        }
    }
    groups.into_iter().rev().flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// vATCSCC's #ntml as exported on 2026-11-21: 36 posts, 2026-11-13 to 2026-11-21.
    const FIXTURE: &str = include_str!("../../../vzdv/testdata/vatcscc-ntml-2026-11-21.jsonl");
    /// The IDS airports of `ids.json`.
    const IDS_AIRPORTS: [&str; 3] = ["KDEN", "KCOS", "KAPA"];

    fn time(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text).unwrap().to_utc()
    }

    async fn db() -> SqlitePool {
        let db = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::raw_sql(sql::CREATE_TABLES)
            .execute(&db)
            .await
            .unwrap();
        db
    }

    /// Store posts the way `vzdv-bot` does: a post whose original was
    /// deleted gets `deleted_at`.
    pub(crate) async fn store(db: &SqlitePool, posts: &[serde_json::Value]) {
        for post in posts {
            let at = |key: &str| post[key].as_str().map(time);
            sqlx::query(sql::INSERT_NTML_MESSAGE)
                .bind(post["id"].as_str())
                .bind(post["src_message_id"].as_str())
                .bind(post["content"].as_str())
                .bind(at("ts"))
                .bind(at("edited_ts"))
                .execute(db)
                .await
                .unwrap();
            if post["content"] == ntml::DELETED_MARKER {
                sqlx::query(sql::MARK_NTML_MESSAGE_DELETED)
                    .bind(post["id"].as_str())
                    .bind(at("edited_ts").or(at("ts")))
                    .execute(db)
                    .await
                    .unwrap();
            }
        }
    }

    fn fixture() -> Vec<serde_json::Value> {
        FIXTURE
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// Invented posts for what the fixture lacks near 2026-11-21 00:45Z:
    /// configs of IDS airports (one stale), a note and a deleted post.
    fn extras() -> Vec<serde_json::Value> {
        vec![
            json!({"id": "9000000000000000001", "ts": "2026-11-20T16:20:30Z",
                "content": "```20/1620    COS    IMC    ARR:17L DEP:17R    AAR:20 ADR:24```"}),
            json!({"id": "9000000000000000002", "ts": "2026-11-21T00:10:10Z", "edited_ts": "2026-11-21T00:12:40Z",
                "content": "[Original Message Deleted]"}),
            json!({"id": "9000000000000000003", "ts": "2026-11-21T00:35:20Z",
                "content": "```21/0035 DEN SNOW REMOVAL EXPECT AAR REDUCTION AFTER 0130```"}),
            json!({"id": "9000000000000000004", "ts": "2026-11-21T00:40:15Z",
                "content": "```21/0040    DEN    VMC    ARR:16L,16R DEP:25,34L    AAR(Strat):100    ADR:90```"}),
        ]
    }

    async fn view_at(posts: &[serde_json::Value], now: &str) -> NtmlView {
        let db = db().await;
        store(&db, posts).await;
        let now = time(now);
        let (posts, latest) = load(&db, now).await.unwrap();
        view(&posts, latest, &IDS_AIRPORTS, now)
    }

    fn legs(panel: &Panel) -> Vec<String> {
        panel
            .legs
            .iter()
            .map(|leg| {
                format!(
                    "{} | {} via {} | {} | {} | {}",
                    leg.status, leg.destination, leg.fixes, leg.restriction, leg.window, leg.pair
                )
            })
            .collect()
    }

    /// AC1: at 00:45Z the panel lists the fixture's three ZDV legs, two active and one upcoming.
    #[tokio::test]
    async fn panel_lists_zdvs_legs_at_0045() {
        let view = view_at(&fixture(), "2026-11-21T00:45:00Z").await;
        assert_eq!(
            legs(&view.panel),
            [
                "active | ALL EXCL LAX, LAS, SAN via ALL | 20 MIT PER STREAM | 0000-0400Z | ZLA:ZDV",
                "active | PHX via GUP | 30 MIT | 0030-0400Z | ZAB:ZDV",
                "upcoming | ABQ via DATME | 30 MIT | 0100-0400Z | ZAB:ZDV",
            ]
        );
        assert_eq!(view.panel.legs[2].status_label, "Upcoming");
        assert!(view.panel.legs[0].raw.contains("ZLA:ZOA, ZLC, ZDV, ZAB"));
        // the other providers' legs of the same line are not ZDV's
        assert!(view.panel.legs.iter().all(|leg| leg.pair.contains("ZDV")));
    }

    /// AC3: by 02:40Z the ZLA and PHX legs were cancelled (02:33Z, 02:38Z) and ABQ is active.
    #[tokio::test]
    async fn cancelled_legs_leave_the_panel() {
        let view = view_at(&fixture(), "2026-11-21T02:40:00Z").await;
        assert_eq!(
            legs(&view.panel),
            ["active | ABQ via DATME | 30 MIT | 0100-0400Z | ZAB:ZDV"]
        );
        // the log still has them, cancelled
        let zla = view
            .log
            .iter()
            .find(|row| row.raw.contains("ALL EXCL LAX, LAS, SAN"))
            .unwrap();
        assert_eq!(zla.status, "active for ZOA, ZLC; cancelled for ZDV, ZAB");
        let cancel = view
            .log
            .iter()
            .find(|row| row.raw.contains("ALL via ALL CANCEL MIT ZLA:ZAB, ZDV"))
            .unwrap();
        // LAS and SAN (ZLA:ZAB), and ZAB's and ZDV's legs of the line above; LAX was cancelled at 01:33Z
        assert_eq!(cancel.status, "ended 4 legs");
    }

    /// AC1: no cancelled, superseded or expired leg is in the panel.
    #[tokio::test]
    async fn only_active_and_upcoming_legs_are_shown() {
        let posts = [
            json!({"id": "1", "ts": "2026-11-21T00:00:00Z", "content":
                "21/0000 DEN via LANDR 30 MIT 0000-0400 ZDV:ZKC\n21/0000 DEN via SSKII 20 MIT 0000-0100 ZDV:ZKC\n21/0000 DEN via RAMMS 15 MIT 0000-0400 ZDV:ZKC"}),
            json!({"id": "2", "ts": "2026-11-21T00:30:00Z", "content":
                "21/0030 DEN via LANDR 20 MIT 0030-0400 ZDV:ZKC\n21/0030 DEN via RAMMS CANCEL MIT ZDV:ZKC\n21/0030 DEN via TOMSN 10 MIT 0300-0400 ZDV:ZMP"}),
        ];
        let view = view_at(&posts, "2026-11-21T02:00:00Z").await;
        assert_eq!(
            legs(&view.panel),
            [
                "active | DEN via LANDR | 20 MIT | 0030-0400Z | ZDV:ZKC",
                "upcoming | DEN via TOMSN | 10 MIT | 0300-0400Z | ZDV:ZMP",
            ]
        );
        let status = |fix: &str| {
            view.log
                .iter()
                .find(|row| row.raw.starts_with("21/0000") && row.raw.contains(fix))
                .unwrap()
                .status
                .clone()
        };
        assert_eq!(status("LANDR"), "superseded");
        assert_eq!(status("SSKII"), "expired");
        assert_eq!(status("RAMMS"), "cancelled");
    }

    /// AC2: newest config of each IDS airport (stale after 8 h), notes of the
    /// last 4 h, the last message and the count of entries read as notes.
    #[tokio::test]
    async fn panel_shows_configs_notes_and_the_last_message() {
        let mut posts = fixture();
        posts.extend(extras());
        let view = view_at(&posts, "2026-11-21T00:45:00Z").await;
        let panel = &view.panel;
        let configs: Vec<_> = panel
            .configs
            .iter()
            .map(|c| format!("{} {} {} stale={}", c.airport, c.text, c.time, c.stale))
            .collect();
        // PHX and ABQ (2026-11-20 23:45Z) are not IDS airports
        assert_eq!(
            configs,
            [
                "COS IMC · ARR 17L · DEP 17R · AAR 20 · ADR 24 1620Z stale=true",
                "DEN VMC · ARR 16L, 16R · DEP 25, 34L · AAR 100 · ADR 90 0040Z stale=false",
            ]
        );
        assert_eq!(panel.notes.len(), 1);
        assert_eq!(panel.notes[0].time, "0035Z");
        assert_eq!(
            panel.notes[0].text,
            "DEN SNOW REMOVAL EXPECT AAR REDUCTION AFTER 0130"
        );
        assert_eq!(panel.last_message, "Last message 0040Z (4 min ago)");
        assert_eq!(panel.read_as_notes, "1 entry read as a note in 36 h");
        // a note older than 4 h is not shown, but still counted
        let view = view_at(&posts, "2026-11-21T04:40:00Z").await;
        assert!(view.panel.notes.is_empty());
        assert_eq!(view.panel.read_as_notes, "1 entry read as a note in 36 h");
        // a fresh config goes stale after 8 h
        let view = view_at(&posts, "2026-11-21T08:41:00Z").await;
        assert!(view.panel.configs.iter().all(|c| c.stale));
    }

    /// AC4: every entry of the last 36 hours, newest post first, a deleted
    /// post as one line.
    #[tokio::test]
    async fn log_lists_the_last_36_hours_newest_first() {
        let mut posts = fixture();
        posts.extend(extras());
        let view = view_at(&posts, "2026-11-21T00:45:00Z").await;
        let log = &view.log;
        assert_eq!(log[0].time, "21/0040Z");
        assert_eq!(log[0].kind, "config");
        assert_eq!(log[0].status, "current");
        assert_eq!(log[1].kind, "note");
        assert_eq!(log[1].status, "on the panel");
        let deleted: Vec<_> = log.iter().filter(|row| row.deleted).collect();
        assert_eq!(deleted.len(), 1);
        assert_eq!(deleted[0].time, "21/0010Z");
        assert!(deleted[0].raw.is_empty());
        // 36 h back from 00:45Z is 2026-11-19 12:45Z; later posts are not there yet
        let first_day = log.iter().map(|row| row.time.as_str()).min().unwrap();
        assert!(first_day.starts_with("20/"), "{first_day}");
        assert!(log.iter().all(|row| row.time.as_str() <= "21/0045Z"));
        // a post's entries keep their order
        let phx = log
            .iter()
            .position(|row| row.raw.contains("PHX via SCOLE, HOGGZ"))
            .unwrap();
        assert!(log[phx + 1].raw.contains("PHX via WOTRO, TENTS"));
        assert!(log.iter().all(|row| row.deleted || !row.kind.is_empty()));
        // warnings are words
        let posts = [json!({"id": "1", "ts": "2026-11-21T00:00:00Z",
            "content": "21/0000 DEN via LANDR 30 MIT 0000-0400"})];
        let view = view_at(&posts, "2026-11-21T00:30:00Z").await;
        assert_eq!(view.log[0].warnings, ["no facility pair"]);
    }

    /// AC5: nothing stored yet.
    #[tokio::test]
    async fn empty_table() {
        let view = view_at(&[], "2026-11-21T00:45:00Z").await;
        assert!(view.panel.legs.is_empty() && view.panel.configs.is_empty());
        assert!(view.panel.notes.is_empty() && view.log.is_empty());
        assert_eq!(view.panel.last_message, "No message received yet");
        assert_eq!(view.panel.read_as_notes, "0 entries read as notes in 36 h");
    }

    #[test]
    fn keys_stay_unique() {
        let mut keys = Keys::default();
        assert_eq!(keys.unique("a".into()), "a");
        assert_eq!(keys.unique("a".into()), "a#2");
        assert_eq!(keys.unique("a".into()), "a#3");
    }

    #[test]
    fn names_and_warnings_as_words() {
        assert_eq!(serde_name(&LegStatus::Upcoming), "upcoming");
        assert_eq!(spacing_text(&ntml::Spacing::PerStream), "PER STREAM");
        assert_eq!(
            spacing_text(&ntml::Spacing::Other("PER LANE".into())),
            "PER LANE"
        );
        assert_eq!(
            warning_text(&ntml::Warning::NoFacilityPair),
            "no facility pair"
        );
        assert_eq!(
            warning_text(&ntml::Warning::EmptyTag { key: "EXCL".into() }),
            "empty tag: EXCL"
        );
    }
}
