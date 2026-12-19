//! The #ntml channel: keeps its posts in `ntml_message` for the IDS.
//!
//! vATCSCC's #ntml is followed into the vZDV Discord, so each log post shows
//! up in the channel set as `[discord] ntml_channel` as a crosspost from the
//! follow webhook. The bot stores those posts raw as they are created, edited
//! and deleted, and on every connect and resume it reads the newest
//! [`CATCH_UP_LIMIT`] posts to catch up on what it missed while it was away.
//! `vzdv::ntml` parses the rows when the site reads them.
//!
//! Nothing here runs when the channel is not set, and a failure is logged as
//! one line and never returned, so the bot's other handlers and tasks are not
//! affected.

use chrono::{DateTime, Utc};
use log::{debug, error, info};
use serde::Deserialize;
use sqlx::{Pool, Sqlite};
use std::{
    collections::{HashMap, HashSet},
    fmt,
    ops::AddAssign,
};
use twilight_gateway::{Event, Intents};
use twilight_http::{Client, error::ErrorType};
use twilight_model::{
    channel::{Message, message::MessageFlags},
    gateway::CloseCode,
    id::{
        Id,
        marker::{ChannelMarker, MessageMarker, WebhookMarker},
    },
    util::Timestamp,
};
use vzdv::{
    ntml::DELETED_MARKER,
    sql::{self, NtmlMessage},
};

/// How many of the newest posts a catch-up reads: Discord's maximum for one request.
pub const CATCH_UP_LIMIT: u16 = 100;

/// The gateway intents. Server Members is always requested. Message events
/// and their text are requested only when the #ntml channel is set. Server
/// Members and Message Content are privileged intents: each must be switched
/// on for the bot in the Discord developer portal first.
pub fn intents(ntml_channel: Option<u64>) -> Intents {
    if ntml_channel.is_some() {
        Intents::GUILD_MEMBERS | Intents::GUILD_MESSAGES | Intents::MESSAGE_CONTENT
    } else {
        Intents::GUILD_MEMBERS
    }
}

/// The privileged intents among `intents`, named as the Discord developer
/// portal names them under Bot, Privileged Gateway Intents.
pub fn privileged_intent_names(intents: Intents) -> Vec<&'static str> {
    [
        (Intents::GUILD_PRESENCES, "Presence Intent"),
        (Intents::GUILD_MEMBERS, "Server Members Intent"),
        (Intents::MESSAGE_CONTENT, "Message Content Intent"),
    ]
    .into_iter()
    .filter(|(intent, _)| intents.contains(*intent))
    .map(|(_, name)| name)
    .collect()
}

/// What to log when Discord closes the gateway for good, if there is more to
/// say than the close code.
pub fn close_hint(close_code: CloseCode, ntml_channel: Option<u64>) -> Option<String> {
    (close_code == CloseCode::DisallowedIntents).then(|| disallowed_intents_message(ntml_channel))
}

/// The log line for close code 4014 (DisallowedIntents). Discord does not say
/// which intent it refused, so this names every privileged intent that
/// [`intents`] asks for with this `ntml_channel`, and where to switch them on.
pub fn disallowed_intents_message(ntml_channel: Option<u64>) -> String {
    let names = privileged_intent_names(intents(ntml_channel));
    let (intent, check) = if names.len() == 1 {
        ("intent", "it is")
    } else {
        ("intents", "each of them is")
    };
    let mut message = format!(
        "Discord refused the bot's intents (close code 4014, DisallowedIntents). The \
         privileged {intent} the bot asks for in this configuration: {}. Check that {check} \
         switched on for the bot in the Discord developer portal (Bot, Privileged Gateway \
         Intents).",
        names.join(", ")
    );
    if ntml_channel.is_some() {
        message.push_str(
            " Message Content Intent is asked for only because [discord] ntml_channel is set; \
             ntml_channel = 0 starts the bot without it.",
        );
    }
    message
}

/// A message as Discord sends it, reduced to what is stored. A gateway
/// create event and the REST list of a channel carry the same object.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ApiMessage {
    pub id: Id<MessageMarker>,
    pub channel_id: Id<ChannelMarker>,
    #[serde(default)]
    pub content: String,
    pub timestamp: Timestamp,
    pub edited_timestamp: Option<Timestamp>,
    pub flags: Option<MessageFlags>,
    pub message_reference: Option<Reference>,
    pub webhook_id: Option<Id<WebhookMarker>>,
}

/// The original a crosspost was copied from.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Reference {
    pub message_id: Option<Id<MessageMarker>>,
}

impl From<&Message> for ApiMessage {
    fn from(message: &Message) -> Self {
        Self {
            id: message.id,
            channel_id: message.channel_id,
            content: message.content.clone(),
            timestamp: message.timestamp,
            edited_timestamp: message.edited_timestamp,
            flags: message.flags,
            message_reference: message.reference.as_ref().map(|reference| Reference {
                message_id: reference.message_id,
            }),
            webhook_id: message.webhook_id,
        }
    }
}

impl ApiMessage {
    /// A post of the followed channel: a crosspost sent by the follow
    /// webhook. A person or another bot writing in the channel is not one.
    fn is_followed_post(&self) -> bool {
        self.webhook_id.is_some() && self.has_flag(MessageFlags::IS_CROSSPOST)
    }

    /// The original was deleted in vATCSCC's channel. Discord sets a flag
    /// and replaces the text; either is enough.
    fn source_deleted(&self) -> bool {
        self.has_flag(MessageFlags::SOURCE_MESSAGE_DELETED) || is_deleted_marker(&self.content)
    }

    fn has_flag(&self, flag: MessageFlags) -> bool {
        self.flags.is_some_and(|flags| flags.contains(flag))
    }

    /// When the deletion of the original was seen: Discord's edit time of
    /// the mirror post, which it sets when it replaces the text.
    fn deleted_at(&self, now: DateTime<Utc>) -> DateTime<Utc> {
        self.edited_timestamp.map(time).unwrap_or(now)
    }
}

fn is_deleted_marker(content: &str) -> bool {
    content.trim() == DELETED_MARKER
}

fn time(timestamp: Timestamp) -> DateTime<Utc> {
    DateTime::from_timestamp_micros(timestamp.as_micros()).unwrap_or_default()
}

/// What a handled event or a catch-up changed in the table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub inserted: u64,
    pub edited: u64,
    pub deleted: u64,
}

impl Changes {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

impl AddAssign for Changes {
    fn add_assign(&mut self, other: Self) {
        self.inserted += other.inserted;
        self.edited += other.edited;
        self.deleted += other.deleted;
    }
}

impl fmt::Display for Changes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} new, {} edited, {} deleted",
            self.inserted, self.edited, self.deleted
        )
    }
}

/// Why an NTML step failed. Its text names the cause, for one log line.
#[derive(Debug)]
pub enum NtmlError {
    /// Discord answered the request with an error status.
    Discord(u16),
    /// The request failed before Discord answered, or its answer did not read.
    Request(String),
    /// The database read or write failed.
    Database(sqlx::Error),
}

impl NtmlError {
    fn from_http(error: &twilight_http::Error) -> Self {
        match error.kind() {
            ErrorType::Response { status, .. } => Self::Discord(status.get()),
            _ => Self::Request(error.to_string()),
        }
    }
}

impl From<sqlx::Error> for NtmlError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

impl fmt::Display for NtmlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::Discord(403) => "Discord answered 403 Forbidden: the bot needs View Channel \
                 and Read Message History in the channel"
                .to_string(),
            Self::Discord(404) => {
                "Discord answered 404 Not Found: check the channel id in [discord] ntml_channel"
                    .to_string()
            }
            Self::Discord(status) => format!("Discord answered HTTP {status}"),
            Self::Request(cause) => format!("the request to Discord failed: {cause}"),
            Self::Database(cause) => format!("the database failed: {cause}"),
        };
        // one log line, whatever the cause's own text holds
        f.write_str(&text.split_whitespace().collect::<Vec<_>>().join(" "))
    }
}

/// What a gateway event asks of the table.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// A new post: store it.
    Store(ApiMessage),
    /// A post's text was edited.
    Edit {
        id: Id<MessageMarker>,
        content: String,
        edited_at: Timestamp,
    },
    /// Posts were deleted, or their original was: mark them, keep the rows.
    /// `at` is Discord's time when the event has one.
    Delete {
        ids: Vec<Id<MessageMarker>>,
        at: Option<Timestamp>,
    },
    /// The bot connected or resumed: read the newest posts.
    CatchUp,
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(message) => write!(f, "storing message {}", message.id),
            Self::Edit { id, .. } => write!(f, "edit of message {id}"),
            Self::Delete { ids, .. } => match ids.as_slice() {
                [id] => write!(f, "deletion of message {id}"),
                ids => write!(f, "deletion of {} messages", ids.len()),
            },
            Self::CatchUp => write!(f, "catch-up"),
        }
    }
}

/// What `event` asks of the table, if anything. Every event is ignored when
/// the channel is not set.
///
/// twilight 0.15's message update carries no flags, so a deleted original is
/// recognised there by its text; a create event and the catch-up read both.
pub fn action_for(event: &Event, channel: Option<Id<ChannelMarker>>) -> Option<Action> {
    let channel = channel?;
    match event {
        Event::MessageCreate(create) if create.channel_id == channel => {
            let message = ApiMessage::from(&create.0);
            message.is_followed_post().then_some(Action::Store(message))
        }
        Event::MessageUpdate(update) if update.channel_id == channel => {
            let content = update.content.clone()?;
            if is_deleted_marker(&content) {
                Some(Action::Delete {
                    ids: vec![update.id],
                    at: update.edited_timestamp,
                })
            } else {
                // without an edit time the text is unchanged (an embed was added)
                Some(Action::Edit {
                    id: update.id,
                    content,
                    edited_at: update.edited_timestamp?,
                })
            }
        }
        Event::MessageDelete(delete) if delete.channel_id == channel => Some(Action::Delete {
            ids: vec![delete.id],
            at: None,
        }),
        Event::MessageDeleteBulk(bulk) if bulk.channel_id == channel => Some(Action::Delete {
            ids: bulk.ids.clone(),
            at: None,
        }),
        Event::Ready(_) | Event::Resumed => Some(Action::CatchUp),
        _ => None,
    }
}

/// Handle one gateway event for the #ntml channel; nothing happens when the
/// channel is not set. A failure is logged as one line and not returned.
pub async fn handle_event(
    event: &Event,
    ntml_channel: Option<u64>,
    http: &Client,
    db: &Pool<Sqlite>,
) {
    let Some(channel) = ntml_channel.and_then(Id::new_checked) else {
        return;
    };
    let Some(action) = action_for(event, Some(channel)) else {
        return;
    };
    let what = action.to_string();
    match apply(action, channel, http, db, Utc::now()).await {
        Ok(changes) if changes.is_empty() => debug!("NTML {what} in channel {channel}: no change"),
        Ok(changes) => info!("NTML {what} in channel {channel}: {changes}"),
        Err(e) => error!("NTML {what} in channel {channel} failed: {e}"),
    }
}

async fn apply(
    action: Action,
    channel: Id<ChannelMarker>,
    http: &Client,
    db: &Pool<Sqlite>,
    now: DateTime<Utc>,
) -> Result<Changes, NtmlError> {
    Ok(match action {
        Action::Store(message) => insert(db, &message, now).await?,
        Action::Edit {
            id,
            content,
            edited_at,
        } => edit(db, id, &content, Some(time(edited_at))).await?,
        Action::Delete { ids, at } => mark_deleted(db, &ids, at.map(time).unwrap_or(now)).await?,
        Action::CatchUp => catch_up(http, db, channel, now).await?,
    })
}

/// Read the newest posts of the channel and bring the table in line with them.
pub async fn catch_up(
    http: &Client,
    db: &Pool<Sqlite>,
    channel: Id<ChannelMarker>,
    now: DateTime<Utc>,
) -> Result<Changes, NtmlError> {
    let answer = fetch_newest(http, channel).await?;
    Ok(reconcile(db, &answer, now).await?)
}

async fn fetch_newest(
    http: &Client,
    channel: Id<ChannelMarker>,
) -> Result<Vec<ApiMessage>, NtmlError> {
    let request = http
        .channel_messages(channel)
        .limit(CATCH_UP_LIMIT)
        .map_err(|e| NtmlError::Request(e.to_string()))?;
    let response = request.await.map_err(|e| NtmlError::from_http(&e))?;
    let body = response
        .bytes()
        .await
        .map_err(|e| NtmlError::Request(e.to_string()))?;
    serde_json::from_slice(&body)
        .map_err(|e| NtmlError::Request(format!("its answer did not read: {e}")))
}

/// Bring the table in line with Discord's answer to the newest-posts request:
/// insert the posts that are missing, update those whose text or edit time
/// changed, and mark as deleted those whose original was deleted and those
/// stored inside the answer's range that are no longer in it. The range runs
/// from the answer's oldest message to now. An empty answer changes nothing,
/// and the same answer a second time changes nothing.
pub async fn reconcile(
    db: &Pool<Sqlite>,
    answer: &[ApiMessage],
    now: DateTime<Utc>,
) -> Result<Changes, sqlx::Error> {
    let Some(oldest) = answer.iter().min_by_key(|message| message.id.get()) else {
        return Ok(Changes::default());
    };
    let stored: Vec<NtmlMessage> = sqlx::query_as(sql::GET_NTML_MESSAGES_SINCE)
        .bind(time(oldest.timestamp))
        .fetch_all(db)
        .await?;
    let stored: HashMap<u64, NtmlMessage> = stored
        .into_iter()
        .filter_map(|row| Some((row.message_id.parse().ok()?, row)))
        .filter(|(id, _)| *id >= oldest.id.get())
        .collect();

    let mut changes = Changes::default();
    for message in answer.iter().filter(|message| message.is_followed_post()) {
        let Some(row) = stored.get(&message.id.get()) else {
            changes += insert(db, message, now).await?;
            continue;
        };
        if row.deleted_at.is_some() {
            continue;
        }
        if message.source_deleted() {
            changes += mark_deleted(db, &[message.id], message.deleted_at(now)).await?;
            continue;
        }
        let edited_at = message.edited_timestamp.map(time);
        if row.content != message.content || row.edited_at != edited_at {
            changes += edit(db, message.id, &message.content, edited_at).await?;
        }
    }

    let present: HashSet<u64> = answer.iter().map(|message| message.id.get()).collect();
    let gone: Vec<Id<MessageMarker>> = stored
        .iter()
        .filter(|(id, row)| row.deleted_at.is_none() && !present.contains(*id))
        .filter_map(|(id, _)| Id::new_checked(*id))
        .collect();
    changes += mark_deleted(db, &gone, now).await?;
    Ok(changes)
}

/// Store a post; one already stored is left alone.
async fn insert(
    db: &Pool<Sqlite>,
    message: &ApiMessage,
    now: DateTime<Utc>,
) -> Result<Changes, sqlx::Error> {
    let source_id = message
        .message_reference
        .as_ref()
        .and_then(|reference| reference.message_id)
        .map(|id| id.to_string());
    let inserted = sqlx::query(sql::INSERT_NTML_MESSAGE)
        .bind(message.id.to_string())
        .bind(source_id)
        .bind(&message.content)
        .bind(time(message.timestamp))
        .bind(message.edited_timestamp.map(time))
        .execute(db)
        .await?
        .rows_affected();
    let mut changes = Changes {
        inserted,
        ..Changes::default()
    };
    if message.source_deleted() {
        changes += mark_deleted(db, &[message.id], message.deleted_at(now)).await?;
    }
    Ok(changes)
}

async fn edit(
    db: &Pool<Sqlite>,
    id: Id<MessageMarker>,
    content: &str,
    edited_at: Option<DateTime<Utc>>,
) -> Result<Changes, sqlx::Error> {
    let edited = sqlx::query(sql::UPDATE_NTML_MESSAGE_CONTENT)
        .bind(id.to_string())
        .bind(content)
        .bind(edited_at)
        .execute(db)
        .await?
        .rows_affected();
    Ok(Changes {
        edited,
        ..Changes::default()
    })
}

async fn mark_deleted(
    db: &Pool<Sqlite>,
    ids: &[Id<MessageMarker>],
    at: DateTime<Utc>,
) -> Result<Changes, sqlx::Error> {
    let mut deleted = 0;
    for id in ids {
        deleted += sqlx::query(sql::MARK_NTML_MESSAGE_DELETED)
            .bind(id.to_string())
            .bind(at)
            .execute(db)
            .await?
            .rows_affected();
    }
    Ok(Changes {
        deleted,
        ..Changes::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use sqlx::{
        Executor,
        sqlite::{SqliteConnectOptions, SqlitePoolOptions},
    };
    use std::{
        sync::{Mutex, Once},
        time::Duration,
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        task::JoinHandle,
    };
    use twilight_model::gateway::payload::incoming::{
        MessageCreate, MessageDelete, MessageDeleteBulk, Ready,
    };
    use vzdv::ntml::{Post, board, full_log};

    /// vZDV's channel that follows vATCSCC's #ntml.
    const CHANNEL: u64 = 1_570_618_021_616_025_730;
    /// The 37 posts of the channel after the parser's fixture, as Discord
    /// answered the list request on 2026-12-11: newest first, without the
    /// author. 9 are edited, and one is the deleted original (flags 10).
    const FIXTURE: &str = include_str!("../testdata/ntml-channel-2026-12-11.json");
    /// The path of a catch-up's request.
    const LIST_PATH: &str = "GET /api/v10/channels/1570618021616025730/messages?";
    const NEWEST: &str = "1581115168648204290";
    const DELETED_ORIGINAL: &str = "1579299857863155745";
    const OLDEST: &str = "1576009695380905995";

    /// The newest-100 request of a catch-up, as twilight writes it.
    fn is_list_request(request_line: &str) -> bool {
        request_line
            .strip_prefix(LIST_PATH)
            .and_then(|rest| rest.strip_suffix(" HTTP/1.1"))
            .is_some_and(|query| query.split('&').any(|pair| pair == "limit=100"))
    }

    fn channel() -> Id<ChannelMarker> {
        Id::new(CHANNEL)
    }

    fn at(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
    }

    fn now() -> DateTime<Utc> {
        at("2026-12-12T02:00:00Z")
    }

    fn fixture() -> Vec<Value> {
        serde_json::from_str(FIXTURE).unwrap()
    }

    fn fixture_message(id: &str) -> Value {
        fixture()
            .into_iter()
            .find(|message| message["id"] == id)
            .unwrap()
    }

    /// A gateway message create: the fixture's object with the author Discord adds.
    fn create(mut message: Value) -> Event {
        message["author"] = json!({
            "id": "1570618142697193612",
            "username": "vATCSCC #ntml",
            "discriminator": "0000",
            "avatar": null,
            "bot": true
        });
        Event::MessageCreate(Box::new(MessageCreate(
            serde_json::from_value(message).unwrap(),
        )))
    }

    fn update(id: &str, content: &str, edited: Option<&str>) -> Event {
        Event::MessageUpdate(Box::new(
            serde_json::from_value(json!({
                "id": id,
                "channel_id": CHANNEL.to_string(),
                "content": content,
                "edited_timestamp": edited,
            }))
            .unwrap(),
        ))
    }

    fn delete(id: &str) -> Event {
        Event::MessageDelete(MessageDelete {
            channel_id: channel(),
            guild_id: None,
            id: Id::new(id.parse().unwrap()),
        })
    }

    fn ready() -> Event {
        let ready: Ready = serde_json::from_value(json!({
            "application": {"id": "1", "flags": 0},
            "guilds": [],
            "resume_gateway_url": "wss://gateway.discord.gg",
            "session_id": "session",
            "shard": [0, 1],
            "user": {
                "id": "1", "username": "vzdv-bot", "discriminator": "0000",
                "avatar": null, "bot": true, "mfa_enabled": false
            },
            "v": 10
        }))
        .unwrap();
        Event::Ready(Box::new(ready))
    }

    async fn test_db() -> Pool<Sqlite> {
        let db = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        db.execute(sql::CREATE_TABLES).await.unwrap();
        db
    }

    async fn rows(db: &Pool<Sqlite>) -> Vec<NtmlMessage> {
        sqlx::query_as(sql::GET_NTML_MESSAGES_SINCE)
            .bind(DateTime::<Utc>::UNIX_EPOCH)
            .fetch_all(db)
            .await
            .unwrap()
    }

    async fn row(db: &Pool<Sqlite>, id: &str) -> NtmlMessage {
        rows(db)
            .await
            .into_iter()
            .find(|row| row.message_id == id)
            .unwrap()
    }

    /// A client for a Discord API that is never asked.
    fn idle_client() -> Client {
        client("127.0.0.1:9".to_string())
    }

    fn client(address: String) -> Client {
        Client::builder()
            .token("not-a-token".to_string())
            .proxy(address, true)
            .ratelimiter(None)
            .timeout(Duration::from_secs(5))
            .build()
    }

    /// A stand-in for Discord's API on a local port that answers one request
    /// with `status` and `body`. The task returns the request line it got.
    async fn fake_discord(status: &'static str, body: String) -> (Client, JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 4096];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = stream.read(&mut buffer).await.unwrap();
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..read]);
            }
            let head = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(head.as_bytes()).await.unwrap();
            stream.write_all(body.as_bytes()).await.unwrap();
            stream.shutdown().await.unwrap();
            let request = String::from_utf8_lossy(&request);
            request.lines().next().unwrap_or_default().to_string()
        });
        (client(address), server)
    }

    static LOG_LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

    struct CaptureLog;

    impl log::Log for CaptureLog {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }

        fn log(&self, record: &log::Record) {
            LOG_LINES
                .lock()
                .unwrap()
                .push(format!("{} {}", record.level(), record.args()));
        }

        fn flush(&self) {}
    }

    fn capture_log() {
        static INSTALL: Once = Once::new();
        INSTALL.call_once(|| {
            log::set_logger(&CaptureLog).unwrap();
            log::set_max_level(log::LevelFilter::Debug);
        });
    }

    /// The error lines logged so far that contain `marker`.
    fn errors_with(marker: &str) -> Vec<String> {
        LOG_LINES
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.starts_with("ERROR") && line.contains(marker))
            .cloned()
            .collect()
    }

    // AC1
    #[test]
    fn intents_without_the_channel_are_only_guild_members() {
        assert_eq!(intents(None), Intents::GUILD_MEMBERS);
        let discord = vzdv::config::ConfigDiscord::default();
        assert_eq!(discord.ntml_channel, 0);
        assert_eq!(intents(discord.ntml_channel_id()), Intents::GUILD_MEMBERS);
    }

    // AC1
    #[tokio::test]
    async fn without_the_channel_nothing_is_stored_or_asked() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let http = client(listener.local_addr().unwrap().to_string());
        let db = test_db().await;
        let events = [
            create(fixture_message(NEWEST)),
            update(
                NEWEST,
                "```12/0110 EDITED```",
                Some("2026-12-12T01:10:00.000000+00:00"),
            ),
            delete(NEWEST),
            ready(),
            Event::Resumed,
        ];
        for event in &events {
            assert_eq!(action_for(event, None), None);
            handle_event(event, None, &http, &db).await;
            handle_event(event, Some(0), &http, &db).await;
        }
        assert!(rows(&db).await.is_empty());
        let asked = tokio::time::timeout(Duration::from_millis(300), listener.accept()).await;
        assert!(asked.is_err(), "no request may reach Discord");
    }

    // AC2
    #[test]
    fn intents_with_the_channel_add_messages_and_their_text() {
        assert_eq!(
            intents(Some(CHANNEL)),
            Intents::GUILD_MEMBERS | Intents::GUILD_MESSAGES | Intents::MESSAGE_CONTENT
        );
    }

    // AC3
    #[tokio::test]
    async fn a_followed_post_is_stored() {
        let db = test_db().await;
        let message = fixture_message(NEWEST);
        handle_event(&create(message.clone()), Some(CHANNEL), &idle_client(), &db).await;

        let rows = rows(&db).await;
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.message_id, NEWEST);
        assert_eq!(
            row.source_message_id.as_deref(),
            message["message_reference"]["message_id"].as_str()
        );
        assert_eq!(row.content, message["content"].as_str().unwrap());
        assert_eq!(row.posted_at, at("2026-12-12T01:07:11.905Z"));
        assert_eq!((row.edited_at, row.deleted_at), (None, None));
    }

    // AC3
    #[tokio::test]
    async fn other_channels_and_other_writers_are_ignored() {
        let db = test_db().await;
        let mut elsewhere = fixture_message(NEWEST);
        elsewhere["channel_id"] = json!("1037127123330150434");
        let mut typed = fixture_message(NEWEST);
        typed["flags"] = json!(0);
        for key in ["webhook_id", "message_reference"] {
            typed.as_object_mut().unwrap().remove(key);
        }
        let mut other_webhook = fixture_message(NEWEST);
        other_webhook["flags"] = json!(0);

        for message in [elsewhere, typed, other_webhook] {
            let event = create(message);
            assert_eq!(action_for(&event, Some(channel())), None);
            handle_event(&event, Some(CHANNEL), &idle_client(), &db).await;
        }
        assert!(rows(&db).await.is_empty());
    }

    // AC4
    #[tokio::test]
    async fn an_edit_replaces_the_text_in_the_same_row() {
        let db = test_db().await;
        let http = idle_client();
        handle_event(&create(fixture_message(NEWEST)), Some(CHANNEL), &http, &db).await;
        let edited = "```12/0110 MCO via SNFLD 30 MIT VOLUME:VOLUME 0110-0300 ZJX:ZTL```";
        let event = update(NEWEST, edited, Some("2026-12-12T01:10:05.123000+00:00"));
        handle_event(&event, Some(CHANNEL), &http, &db).await;

        let rows = rows(&db).await;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].content, edited);
        assert_eq!(rows[0].edited_at, Some(at("2026-12-12T01:10:05.123Z")));
        assert_eq!(rows[0].deleted_at, None);

        // an update without an edit time (an embed was added) changes nothing
        handle_event(&update(NEWEST, "embed", None), Some(CHANNEL), &http, &db).await;
        assert_eq!(row(&db, NEWEST).await.content, edited);
    }

    // AC5
    #[tokio::test]
    async fn a_deleted_original_marks_the_row_and_keeps_it() {
        let db = test_db().await;
        let http = idle_client();

        // by its text, on an update (twilight 0.15's update has no flags)
        let original = fixture_message(NEWEST);
        handle_event(&create(original.clone()), Some(CHANNEL), &http, &db).await;
        let event = update(
            NEWEST,
            DELETED_MARKER,
            Some("2026-12-12T01:30:00.000000+00:00"),
        );
        handle_event(&event, Some(CHANNEL), &http, &db).await;
        let row = row(&db, NEWEST).await;
        assert_eq!(row.deleted_at, Some(at("2026-12-12T01:30:00Z")));
        assert_eq!(row.content, original["content"].as_str().unwrap());

        // by its flag on a create: the real one, flags 10, edited when replaced
        let deleted = fixture_message(DELETED_ORIGINAL);
        assert_eq!(deleted["flags"], 10);
        handle_event(&create(deleted), Some(CHANNEL), &http, &db).await;
        let row = self::row(&db, DELETED_ORIGINAL).await;
        assert_eq!(row.deleted_at, Some(at("2026-12-07T01:13:16.064Z")));

        // by the flag alone, with the text not replaced yet, in a catch-up
        let mut flagged: ApiMessage = serde_json::from_value(fixture_message(OLDEST)).unwrap();
        handle_event(&create(fixture_message(OLDEST)), Some(CHANNEL), &http, &db).await;
        flagged.flags = Some(MessageFlags::IS_CROSSPOST | MessageFlags::SOURCE_MESSAGE_DELETED);
        flagged.edited_timestamp = Some(Timestamp::parse("2026-11-28T01:00:00+00:00").unwrap());
        let changes = reconcile(&db, &[flagged], now()).await.unwrap();
        assert_eq!(changes.deleted, 1);
        assert_eq!(
            self::row(&db, OLDEST).await.deleted_at,
            Some(at("2026-11-28T01:00:00Z"))
        );
        assert_eq!(rows(&db).await.len(), 3);
    }

    // AC5
    #[tokio::test]
    async fn a_deleted_mirror_post_marks_the_row_and_keeps_it() {
        let db = test_db().await;
        let http = idle_client();
        let ids: Vec<String> = fixture()[..3]
            .iter()
            .map(|message| message["id"].as_str().unwrap().to_string())
            .collect();
        for id in &ids {
            handle_event(&create(fixture_message(id)), Some(CHANNEL), &http, &db).await;
        }

        handle_event(&delete(&ids[0]), Some(CHANNEL), &http, &db).await;
        let bulk = Event::MessageDeleteBulk(MessageDeleteBulk {
            channel_id: channel(),
            guild_id: None,
            ids: ids[1..]
                .iter()
                .map(|id| Id::new(id.parse().unwrap()))
                .collect(),
        });
        handle_event(&bulk, Some(CHANNEL), &http, &db).await;

        let rows = rows(&db).await;
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|row| row.deleted_at.is_some()));
        let first = row(&db, &ids[0]).await.deleted_at;
        // a second delete keeps the first time and changes no row
        let changes = mark_deleted(&db, &[Id::new(ids[0].parse().unwrap())], now())
            .await
            .unwrap();
        assert_eq!(changes, Changes::default());
        assert_eq!(row(&db, &ids[0]).await.deleted_at, first);
    }

    // AC6
    #[tokio::test]
    async fn the_catch_up_stores_the_newest_posts_once() {
        let db = test_db().await;
        let (http, server) = fake_discord("200 OK", FIXTURE.to_string()).await;
        let changes = catch_up(&http, &db, channel(), now()).await.unwrap();
        let request = server.await.unwrap();
        assert!(is_list_request(&request), "{request}");
        assert_eq!(
            changes,
            Changes {
                inserted: 37,
                edited: 0,
                deleted: 1
            }
        );
        let first = rows(&db).await;
        assert_eq!(first.len(), 37);
        assert_eq!(
            first.iter().filter(|row| row.edited_at.is_some()).count(),
            9
        );
        let deleted: Vec<_> = first
            .iter()
            .filter(|row| row.deleted_at.is_some())
            .collect();
        assert_eq!(deleted.len(), 1);
        assert_eq!(deleted[0].message_id, DELETED_ORIGINAL);

        // a second run changes nothing
        let (http, server) = fake_discord("200 OK", FIXTURE.to_string()).await;
        let changes = catch_up(&http, &db, channel(), now()).await.unwrap();
        server.await.unwrap();
        assert_eq!(changes, Changes::default());
        assert_eq!(format!("{:?}", rows(&db).await), format!("{first:?}"));
    }

    // AC6
    #[tokio::test]
    async fn the_catch_up_marks_posts_missing_from_its_range() {
        let db = test_db().await;
        let answer: Vec<ApiMessage> = serde_json::from_str(FIXTURE).unwrap();
        reconcile(&db, &answer, now()).await.unwrap();

        // inside the range and gone from the answer: deleted
        let mut without = fixture();
        let gone = without.remove(5);
        let (http, server) = fake_discord("200 OK", Value::Array(without).to_string()).await;
        let changes = catch_up(&http, &db, channel(), now()).await.unwrap();
        server.await.unwrap();
        assert_eq!(
            changes,
            Changes {
                deleted: 1,
                ..Changes::default()
            }
        );
        let gone = row(&db, gone["id"].as_str().unwrap()).await;
        assert_eq!(gone.deleted_at, Some(now()));

        // older than the answer's range: left alone
        let mut newer = fixture();
        assert_eq!(newer.pop().unwrap()["id"], OLDEST);
        let newer: Vec<ApiMessage> = serde_json::from_value(Value::Array(newer)).unwrap();
        assert_eq!(
            reconcile(&db, &newer, now()).await.unwrap(),
            Changes::default()
        );
        assert_eq!(row(&db, OLDEST).await.deleted_at, None);

        // an empty answer changes nothing
        assert_eq!(
            reconcile(&db, &[], now()).await.unwrap(),
            Changes::default()
        );
        assert_eq!(rows(&db).await.len(), 37);
    }

    // AC6: on start (Ready) and on reconnect (Resumed)
    #[tokio::test]
    async fn connecting_and_resuming_run_the_catch_up() {
        assert_eq!(action_for(&ready(), Some(channel())), Some(Action::CatchUp));
        assert_eq!(
            action_for(&Event::Resumed, Some(channel())),
            Some(Action::CatchUp)
        );

        let db = test_db().await;
        let (http, server) = fake_discord("200 OK", FIXTURE.to_string()).await;
        handle_event(&Event::Resumed, Some(CHANNEL), &http, &db).await;
        let request = server.await.unwrap();
        assert!(is_list_request(&request), "{request}");
        assert_eq!(rows(&db).await.len(), 37);
    }

    // AC7
    #[tokio::test]
    async fn the_stored_posts_parse_into_a_board() {
        let db = test_db().await;
        let answer: Vec<ApiMessage> = serde_json::from_str(FIXTURE).unwrap();
        reconcile(&db, &answer, now()).await.unwrap();

        let posts: Vec<Post> = rows(&db).await.iter().map(Post::from_row).collect();
        let entries: usize = posts.iter().map(|post| post.parsed.entries.len()).sum();
        let log = full_log(&posts);
        let board = board(&posts, now());
        println!(
            "NTML: {} stored posts ({} deleted), {entries} entries, {} lines in the full log; \
             board at {}: {} configs, {} restriction legs, {} stops, {} notes",
            posts.len(),
            posts.iter().filter(|post| post.parsed.deleted).count(),
            log.len(),
            now(),
            board.configs.len(),
            board.restrictions.len(),
            board.stops.len(),
            board.notes.len(),
        );
        assert_eq!(posts.len(), 37);
        assert_eq!(posts.iter().filter(|post| post.parsed.deleted).count(), 1);
        assert!(entries >= 36);
    }

    // AC8
    #[tokio::test]
    async fn a_refused_catch_up_is_one_log_line_and_the_bot_goes_on() {
        capture_log();
        let refusals = [
            (
                "403 Forbidden",
                r#"{"message": "Missing Access", "code": 50001}"#,
                1_111_u64,
                "Discord answered 403 Forbidden: the bot needs View Channel and Read Message History",
            ),
            (
                "404 Not Found",
                r#"{"message": "Unknown Channel", "code": 10003}"#,
                2_222_u64,
                "Discord answered 404 Not Found: check the channel id in [discord] ntml_channel",
            ),
        ];
        for (status, body, channel, cause) in refusals {
            let db = test_db().await;
            let (http, server) = fake_discord(status, body.to_string()).await;
            handle_event(&Event::Resumed, Some(channel), &http, &db).await;
            server.await.unwrap();

            let lines = errors_with(&format!("in channel {channel} "));
            assert_eq!(lines.len(), 1, "{lines:?}");
            assert!(lines[0].starts_with("ERROR NTML catch-up"), "{}", lines[0]);
            assert!(lines[0].contains(cause), "{}", lines[0]);

            // the next event is handled as usual
            let mut message = fixture_message(NEWEST);
            message["channel_id"] = json!(channel.to_string());
            handle_event(&create(message), Some(channel), &http, &db).await;
            assert_eq!(rows(&db).await.len(), 1);
        }
    }

    // AC8
    #[tokio::test]
    async fn a_failed_database_write_is_one_log_line_and_the_bot_goes_on() {
        capture_log();
        let channel = 3_333_u64;
        let mut message = fixture_message(NEWEST);
        message["channel_id"] = json!(channel.to_string());
        let event = create(message);

        // a database without the table
        let broken = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        handle_event(&event, Some(channel), &idle_client(), &broken).await;
        let lines = errors_with(&format!("in channel {channel} "));
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].starts_with(&format!("ERROR NTML storing message {NEWEST}")),
            "{}",
            lines[0]
        );
        assert!(lines[0].contains("the database failed"), "{}", lines[0]);
        assert!(
            lines[0].contains("no such table: ntml_message"),
            "{}",
            lines[0]
        );

        // the same event on a working database is stored
        let db = test_db().await;
        handle_event(&event, Some(channel), &idle_client(), &db).await;
        assert_eq!(rows(&db).await.len(), 1);
    }

    // AC8
    #[test]
    fn refused_intents_name_the_portal_switch() {
        for channel in [None, Some(CHANNEL)] {
            let hint = close_hint(CloseCode::DisallowedIntents, channel).unwrap();
            assert_eq!(hint, disallowed_intents_message(channel));
            assert!(hint.contains("close code 4014"), "{hint}");
            assert!(
                hint.contains("Discord developer portal (Bot, Privileged Gateway Intents)"),
                "{hint}"
            );
            assert_eq!(close_hint(CloseCode::AuthenticationFailed, channel), None);
        }
    }

    #[test]
    fn privileged_intents_are_named_as_in_the_portal() {
        assert_eq!(
            privileged_intent_names(intents(None)),
            ["Server Members Intent"]
        );
        assert_eq!(
            privileged_intent_names(intents(Some(CHANNEL))),
            ["Server Members Intent", "Message Content Intent"]
        );
        assert_eq!(
            privileged_intent_names(Intents::GUILD_PRESENCES | Intents::GUILD_MESSAGES),
            ["Presence Intent"]
        );
        assert!(privileged_intent_names(Intents::GUILD_MESSAGES).is_empty());
    }

    #[test]
    fn refused_intents_with_the_channel_name_both_privileged_intents() {
        assert_eq!(
            disallowed_intents_message(Some(CHANNEL)),
            "Discord refused the bot's intents (close code 4014, DisallowedIntents). The \
             privileged intents the bot asks for in this configuration: Server Members Intent, \
             Message Content Intent. Check that each of them is switched on for the bot in the \
             Discord developer portal (Bot, Privileged Gateway Intents). Message Content \
             Intent is asked for only because [discord] ntml_channel is set; ntml_channel = 0 \
             starts the bot without it."
        );
    }

    #[test]
    fn refused_intents_without_the_channel_name_only_server_members() {
        let discord = vzdv::config::ConfigDiscord::default();
        assert_eq!(discord.ntml_channel, 0);
        let message = disallowed_intents_message(discord.ntml_channel_id());
        assert_eq!(
            message,
            "Discord refused the bot's intents (close code 4014, DisallowedIntents). The \
             privileged intent the bot asks for in this configuration: Server Members Intent. \
             Check that it is switched on for the bot in the Discord developer portal (Bot, \
             Privileged Gateway Intents)."
        );
        assert!(!message.contains("Message Content"));
    }

    /// Writes the rows of the catch-up to a new SQLite file for a look with
    /// `sqlite3`: `NTML_DEMO_DB=<new file> cargo t -p vzdv-bot write_demo_db
    /// -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "writes a file; run by hand for a demo"]
    async fn write_demo_db() {
        let path = std::env::var("NTML_DEMO_DB").expect("NTML_DEMO_DB names a new file");
        assert!(!std::path::Path::new(&path).exists(), "{path} exists");
        let options = SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true);
        let db = SqlitePoolOptions::new()
            .connect_with(options)
            .await
            .unwrap();
        db.execute(sql::CREATE_TABLES).await.unwrap();
        let (http, server) = fake_discord("200 OK", FIXTURE.to_string()).await;
        let changes = catch_up(&http, &db, channel(), now()).await.unwrap();
        server.await.unwrap();
        println!("NTML catch-up into {path}: {changes}");
    }
}
