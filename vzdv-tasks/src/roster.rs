//! Background task for updating the roster from VATUSA.

use anyhow::{Result, bail};
use chrono::DateTime;
use itertools::Itertools;
use log::{debug, error, info, warn};
use sqlx::{Pool, Row, Sqlite, sqlite::SqliteRow};
use std::{fmt, future::Future, time::Duration};
use vzdv::{
    GENERAL_HTTP_CLIENT,
    config::Config,
    generate_operating_initials_for, retrieve_all_in_use_ois,
    roster_log::{self, Kind, RosterWatch},
    sql::{self, Certification, Controller, IPC},
    vatusa::{self, MembershipType, RosterMember, VatusaError},
};

/// Logged and posted to the errors webhook when VATUSA's roster answer lists no controllers.
const EMPTY_ROSTER_ANSWER: &str = "Full roster sync stopped: VATUSA's roster answer listed no \
     controllers, so nobody was taken off the roster. The next full sync tries again in 2 hours.";

/// The roles VATUSA manages: the sync adds them when VATUSA lists them and removes them
/// when it no longer does. Every other role is set only on the site, and the sync keeps it.
const VATUSA_MANAGED_ROLES: [&str; 5] = ["ATM", "DATM", "TA", "MTR", "INS"];

/// What made a change and why, in its log line.
const FULL_SYNC_LISTED: &str = "the full roster sync: listed in VATUSA's roster answer";
const FULL_SYNC_NOT_LISTED: &str = "the full roster sync: not listed in VATUSA's roster answer";
const QUICK_SYNC: &str =
    "the quick VATUSA sync requested on the site: from VATUSA's record of them";

/// The time between two VATUSA lookups of removed controllers, and the most lookups after
/// one sync: 12 a minute. VATUSA's own deployment config (VATUSA/gitops) sets no limit on
/// the API version used here and 60 requests a minute per address on its v3.
const LOOKUP_PAUSE: Duration = Duration::from_secs(5);
const MAX_LOOKUPS: usize = 20;

/// The most CIDs in one Discord message, to stay under its 2000 characters.
const MAX_POSTED_CIDS: usize = 100;

/// What one full sync did, for its summary line.
#[derive(Debug, Default)]
struct SyncTally {
    added: usize,
    /// The controllers taken off the roster, as they are removed.
    removed: Vec<u32>,
    changed: usize,
    /// Already off the roster, but with something left in their record that was cleared.
    cleared_off_roster: usize,
    /// Controllers whose update failed, or whose record could not be read for the log.
    failed: usize,
}

impl SyncTally {
    fn count(&mut self, cid: u32, kind: Kind) {
        match kind {
            Kind::Added => self.added += 1,
            Kind::Removed => self.removed.push(cid),
            Kind::Changed => self.changed += 1,
            Kind::Unchanged => {}
            Kind::Unknown => self.failed += 1,
        }
    }
}

impl fmt::Display for SyncTally {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} added, {} removed, {} changed, {} already off the roster with something cleared, \
             {} failed",
            self.added,
            self.removed.len(),
            self.changed,
            self.cleared_off_roster,
            self.failed
        )
    }
}

/// How many controllers are on the roster, for the summary line.
async fn roster_size(db: &Pool<Sqlite>) -> String {
    match sqlx::query(sql::GET_ALL_ROSTER_CONTROLLER_CIDS)
        .fetch_all(db)
        .await
    {
        Ok(rows) => rows.len().to_string(),
        Err(e) => {
            warn!("Could not count the controllers on the roster: {e}");
            "unknown".to_owned()
        }
    }
}

/// Update a single controller's stored data and log what that changed.
async fn update_and_log(
    db: &Pool<Sqlite>,
    controller: &RosterMember,
    cause: &str,
) -> (Kind, Result<()>) {
    let mut watch = RosterWatch::start(db, controller.cid).await;
    let result = update_controller_record(db, controller).await;
    // also after an error, which can come after some of the writes
    (watch.log(db, cause).await, result)
}

/// Update a single controller's stored data.
async fn update_controller_record(db: &Pool<Sqlite>, controller: &RosterMember) -> Result<()> {
    // VATUSA doesn't handle Jr staff roles well, so ignore them in the sync, but do keep Mentors
    let roles_to_match = &["ATM", "DATM", "TA", "MTR"];
    let roles = {
        let mut roles: Vec<_> = controller
            .roles
            .iter()
            .filter(|role| role.facility == "ZDV")
            .flat_map(|role| {
                let n = &role.role;
                if roles_to_match.contains(&n.as_str()) {
                    Some(n.clone())
                } else {
                    None
                }
            })
            .collect();
        // add in home controllers with Instructor network rating
        if controller.facility == "ZDV" && [8, 9, 10].contains(&controller.rating) {
            roles.push(String::from("INS"));
        }
        roles
    };

    // pull the existing DB data
    let controller_record: Option<Controller> = sqlx::query_as(sql::GET_CONTROLLER_BY_CID)
        .bind(controller.cid)
        .fetch_optional(db)
        .await?;

    // Keep the existing roles, except the VATUSA-managed ones VATUSA no longer lists, and add
    // the listed ones. INS is only added for a home Instructor, but VATUSA listing INS at ZDV
    // also keeps it.
    let vatusa_lists_ins = controller
        .roles
        .iter()
        .any(|role| role.facility == "ZDV" && role.role == "INS");
    let roles = match &controller_record {
        Some(cr) => {
            let keep = |role: &str| {
                !VATUSA_MANAGED_ROLES.contains(&role)
                    || roles.iter().any(|listed| listed == role)
                    || (role == "INS" && vatusa_lists_ins)
            };
            let mut all_roles: Vec<String> = Vec::new();
            for role in cr
                .roles
                .split(',')
                .filter(|role| !role.is_empty() && keep(role))
                .map(str::to_owned)
                .chain(roles.iter().cloned())
            {
                if !all_roles.contains(&role) {
                    all_roles.push(role);
                }
            }
            all_roles
        }
        None => roles,
    };

    // update main record
    sqlx::query(sql::UPSERT_USER_TASK)
        .bind(controller.cid)
        .bind(&controller.first_name)
        .bind(&controller.last_name)
        .bind(&controller.email)
        .bind(controller.rating)
        .bind(&controller.facility)
        // controller will be on the roster since that's what the VATSIM API is showing
        .bind(true)
        .bind(DateTime::parse_from_rfc3339(&controller.facility_join)?)
        .bind(roles.join(","))
        .execute(db)
        .await?;
    // for controllers new to the ARTCC, also set their default OIs
    if controller_record.is_none() || !controller_record.unwrap().is_on_roster {
        let in_use = retrieve_all_in_use_ois(db).await?;
        let new_ois = generate_operating_initials_for(
            &in_use,
            &controller.first_name,
            &controller.last_name,
        )?;
        sqlx::query(sql::UPDATE_CONTROLLER_OIS)
            .bind(controller.cid)
            .bind(&new_ois)
            .execute(db)
            .await?;
        debug!("{} added to DB with OIs {new_ois}", controller.cid);
    } else {
        debug!(
            "{} {} ({}) updated in DB",
            &controller.first_name, &controller.last_name, controller.cid
        );
    }
    Ok(())
}

/// Update the stored roster with fresh data from VATUSA.
///
/// The CIDs taken off the roster are added to `removed`, also when the sync then fails.
pub async fn update_roster(
    config: &Config,
    db: &Pool<Sqlite>,
    removed: &mut Vec<u32>,
) -> Result<()> {
    let roster_data = vatusa::get_roster("ZDV", MembershipType::Both).await?;
    debug!("Got roster response");
    let (tally, result) = apply_roster(config, db, &roster_data).await;
    removed.extend(tally.removed);
    result
}

/// Store VATUSA's roster answer with [`store_roster`] and log one summary line, however
/// that ended.
async fn apply_roster(
    config: &Config,
    db: &Pool<Sqlite>,
    roster_data: &[RosterMember],
) -> (SyncTally, Result<()>) {
    let before = roster_size(db).await;
    let mut tally = SyncTally::default();
    let result = store_roster(config, db, roster_data, &mut tally).await;
    info!(
        "Full roster sync {}: {} controllers in VATUSA's answer; {before} on the roster before, \
         {} after; {tally}",
        if result.is_ok() {
            "finished"
        } else {
            "stopped early"
        },
        roster_data.len(),
        roster_size(db).await
    );
    (tally, result)
}

/// Store VATUSA's roster answer and take everyone it does not list off the roster.
///
/// An answer that lists no controllers at all is an upstream fault, not an empty
/// facility: nothing is changed, the error is logged and posted to the errors
/// webhook, and an error is returned.
async fn store_roster(
    config: &Config,
    db: &Pool<Sqlite>,
    roster_data: &[RosterMember],
    tally: &mut SyncTally,
) -> Result<()> {
    /*
     * Don't use a transaction here; instead, attempt to update every controller's
     * data. Don't error-out unless VATUSA doesn't give any data.
     */
    if roster_data.is_empty() {
        error!("{EMPTY_ROSTER_ANSWER}");
        post_to_webhook(
            "errors",
            &config.discord.webhooks.errors,
            EMPTY_ROSTER_ANSWER,
        )
        .await;
        bail!("VATUSA's roster answer listed no controllers");
    }
    for controller in roster_data {
        let (kind, result) = update_and_log(db, controller, FULL_SYNC_LISTED).await;
        tally.count(controller.cid, kind);
        if let Err(e) = result {
            error!("Error updating controller {} in DB: {e}", controller.cid);
            if kind != Kind::Unknown {
                tally.failed += 1;
            }
        };
    }

    debug!("Checking for removed controllers");
    let current_controllers: Vec<_> = roster_data
        .iter()
        .map(|controller| controller.cid)
        .collect();
    let db_controllers: Vec<SqliteRow> = sqlx::query(sql::GET_ALL_CONTROLLER_CIDS)
        .fetch_all(db)
        .await?;
    let mut not_on_roster = Vec::new();
    for row in db_controllers {
        let cid: u32 = row.try_get("cid")?;
        if !current_controllers.contains(&cid) {
            not_on_roster.push(cid);
            let mut watch = RosterWatch::start(db, cid).await;
            let was_on_roster = watch.was_on_roster();
            let result = take_off_roster(db, cid).await;
            // also after an error, which can come after some of the writes
            match watch.log(db, FULL_SYNC_NOT_LISTED).await {
                Kind::Changed if !was_on_roster => tally.cleared_off_roster += 1,
                kind => tally.count(cid, kind),
            }
            result?;
        }
    }
    debug!(
        "The following controllers are in the DB but not on the roster: {}",
        not_on_roster.iter().map(|n| n.to_string()).join(", ")
    );

    Ok(())
}

/// Take a controller that VATUSA's roster answer does not list off the roster.
async fn take_off_roster(db: &Pool<Sqlite>, cid: u32) -> Result<()> {
    if let Err(e) = sqlx::query(sql::UPDATE_REMOVED_FROM_ROSTER)
        .bind(cid)
        .execute(db)
        .await
    {
        error!("Error updating controller {cid} to show off-roster: {e}")
    }
    // strip certs
    let certs: Vec<Certification> = sqlx::query_as(sql::GET_ALL_CERTIFICATIONS_FOR)
        .bind(cid)
        .fetch_all(db)
        .await?;
    if !certs.is_empty() {
        info!(
            "Controller {cid} has certs for: {}",
            certs
                .iter()
                .filter(|c| &c.value == "certified")
                .map(|c| &c.name)
                .join(",")
        );
        if let Err(e) = sqlx::query(sql::DELETE_CERTIFICATIONS_FOR)
            .bind(cid)
            .execute(db)
            .await
        {
            error!("Error removing certs for removed controller {cid}: {e}");
        }
    }
    Ok(())
}

/// Tell staff on Discord who a full sync took off the roster, and log what VATUSA now
/// lists for them. Changes nothing, and a failure is only logged.
///
/// The lookups are spaced out, so don't hold the roster semaphore meanwhile.
pub async fn report_removed(config: &Config, removed: &[u32]) {
    if removed.is_empty() {
        return;
    }
    post_removed(config, removed).await;
    log_vatusa_records(removed, LOOKUP_PAUSE, |cid| {
        // no API key: only what VATUSA makes public
        vatusa::get_controller_info(cid, None)
    })
    .await;
}

/// Post the removed controllers' CIDs to the audit webhook, or to the errors webhook when
/// there is no audit webhook.
async fn post_removed(config: &Config, removed: &[u32]) {
    let webhooks = &config.discord.webhooks;
    let (name, url) = if webhooks.audit.is_empty() {
        ("errors", &webhooks.errors)
    } else {
        ("audit", &webhooks.audit)
    };
    let more = removed.len().saturating_sub(MAX_POSTED_CIDS);
    let message = format!(
        "The roster sync took {} controller{} off the roster, not listed in VATUSA's roster \
         answer: {}{}",
        removed.len(),
        if removed.len() == 1 { "" } else { "s" },
        removed.iter().take(MAX_POSTED_CIDS).join(", "),
        if more == 0 {
            String::new()
        } else {
            format!(" and {more} more, see the log")
        }
    );
    post_to_webhook(name, url, &message).await;
}

/// Log what `lookup` says about each removed controller, so that a transfer shows.
///
/// Waits `pause` between lookups, makes at most [`MAX_LOOKUPS`], and stops when VATUSA
/// answers that there were too many requests.
async fn log_vatusa_records<F, Fut>(removed: &[u32], pause: Duration, lookup: F)
where
    F: Fn(u32) -> Fut,
    Fut: Future<Output = Result<RosterMember>>,
{
    let mut done = 0;
    for &cid in removed.iter().take(MAX_LOOKUPS) {
        if done > 0 {
            tokio::time::sleep(pause).await;
        }
        done += 1;
        match lookup(cid).await {
            Ok(controller) => info!("{}", vatusa_record_line(&controller)),
            Err(e) => {
                warn!(
                    "{} {cid} was removed. What VATUSA now lists for them could not be read: {e}",
                    roster_log::PREFIX
                );
                if let Some(VatusaError::Unknown(429, _)) = e.downcast_ref() {
                    break;
                }
            }
        }
    }
    let skipped = &removed[done..];
    if !skipped.is_empty() {
        info!(
            "{} not looked up at VATUSA after their removal, to keep the number of requests \
             down: {}",
            roster_log::PREFIX,
            skipped.iter().join(", ")
        );
    }
}

/// VATUSA's public record of a removed controller: facilities and rating, never the name.
fn vatusa_record_line(controller: &RosterMember) -> String {
    let date = |timestamp: &str| timestamp.chars().take(10).collect::<String>();
    let visiting = controller
        .visiting_facilities
        .iter()
        .flatten()
        .map(|visit| visit.facility.as_str())
        .join(",");
    roster_log::one_line(&format!(
        "{} {} was removed. VATUSA now lists home facility {} since {}, rating {}, visiting {}.",
        roster_log::PREFIX,
        controller.cid,
        controller.facility,
        date(&controller.facility_join),
        controller.rating_short,
        if visiting.is_empty() {
            "nowhere"
        } else {
            &visiting
        }
    ))
}

/// Post `message` to the Discord webhook at `url`, if one is set; a failed post is only
/// logged, without the URL, which is a secret.
async fn post_to_webhook(name: &str, url: &str, message: &str) {
    if url.is_empty() {
        return;
    }
    let posted = GENERAL_HTTP_CLIENT
        .post(url)
        .json(&serde_json::json!({ "content": message }))
        .send()
        .await
        .and_then(|resp| resp.error_for_status());
    if let Err(e) = posted {
        error!("Could not post to the {name} webhook: {}", e.without_url());
    }
}

async fn partial_update_roster_single(db: &Pool<Sqlite>, message: &IPC) -> Result<()> {
    // update just this member in the roster
    let cid = message.data.parse()?;
    let controller = vatusa::get_controller_info(cid, None).await?;
    let (_, result) = update_and_log(db, &controller, QUICK_SYNC).await;
    result?;
    info!("Quick-updated roster for {cid}");
    Ok(())
}

/// Partially update the roster, just for CIDs that have been requested
/// by users of the site for a quick update.
pub async fn partial_update_roster(db: &Pool<Sqlite>) -> Result<()> {
    let ipc_messages: Vec<IPC> = sqlx::query_as(sql::GET_IPC_MESSAGES).fetch_all(db).await?;
    for message in ipc_messages {
        if message.action == "VATUSA_SYNC" {
            if let Err(e) = partial_update_roster_single(db, &message).await {
                error!("Error partially updating roster for a controller: {e}");
            }
            // delete the IPC message regardless of success or failure
            if let Err(e) = sqlx::query(sql::DELETE_IPC_MESSAGE)
                .bind(&message.uuid)
                .execute(db)
                .await
            {
                error!("Could not delete IPC message {}: {e}", message.uuid);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::tests::{capture_logs, logged};
    use serde_json::{Value, json};
    use sqlx::{Executor, sqlite::SqlitePoolOptions};
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        sync::mpsc,
        thread,
        time::Duration,
    };

    async fn test_db() -> Pool<Sqlite> {
        let db = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        db.execute(sql::CREATE_TABLES).await.unwrap();
        db
    }

    /// Controllers with CIDs 1 to `count`, each on the roster with operating initials.
    async fn add_roster(db: &Pool<Sqlite>, count: u32) {
        for cid in 1..=count {
            let ois = format!(
                "{}{}",
                char::from(b'A' + (cid / 26) as u8),
                char::from(b'A' + (cid % 26) as u8)
            );
            sqlx::query(
                "INSERT INTO controller (cid, first_name, last_name, email, operating_initials, \
                 rating, status, home_facility, is_on_roster, roles, join_date) \
                 VALUES ($1, 'First', 'Last', '', $2, 4, 'active', 'ZDV', TRUE, '', \
                 '2024-01-01T00:00:00Z')",
            )
            .bind(cid)
            .bind(ois)
            .execute(db)
            .await
            .unwrap();
        }
    }

    /// One controller as VATUSA's roster answer lists it.
    fn member(cid: u32) -> Value {
        json!({
            "cid": cid,
            "fname": "First",
            "lname": "Last",
            "facility": "ZDV",
            "rating": 4,
            "created_at": "2024-01-01T00:00:00+00:00",
            "updated_at": "2024-01-01T00:00:00+00:00",
            "flag_needbasic": false,
            "flag_xferOverride": false,
            "facility_join": "2024-01-01T00:00:00+00:00",
            "flag_homecontroller": true,
            "lastactivity": "2024-01-01T00:00:00+00:00",
            "last_cert_sync": "2024-01-01T00:00:00+00:00",
            "flag_nameprivacy": false,
            "roles": [],
            "rating_short": "S3",
            "isMentor": false,
            "isSupIns": false
        })
    }

    /// One controller as VATUSA's roster answer lists them, with this home facility,
    /// rating and `(facility, role)` roles.
    fn member_with(cid: u32, facility: &str, rating: i8, roles: &[(&str, &str)]) -> Value {
        let mut member = member(cid);
        member["facility"] = json!(facility);
        member["rating"] = json!(rating);
        member["flag_homecontroller"] = json!(facility == "ZDV");
        member["roles"] = roles
            .iter()
            .enumerate()
            .map(|(id, (facility, role))| {
                json!({
                    "id": id,
                    "cid": cid,
                    "facility": facility,
                    "role": role,
                    "created_at": "2024-01-01T00:00:00+00:00"
                })
            })
            .collect();
        member
    }

    async fn set_roles(db: &Pool<Sqlite>, cid: u32, roles: &str) {
        sqlx::query("UPDATE controller SET roles=$2 WHERE cid=$1")
            .bind(cid)
            .bind(roles)
            .execute(db)
            .await
            .unwrap();
    }

    async fn roles_of(db: &Pool<Sqlite>, cid: u32) -> String {
        sqlx::query_scalar("SELECT roles FROM controller WHERE cid=$1")
            .bind(cid)
            .fetch_one(db)
            .await
            .unwrap()
    }

    /// The controllers in a VATUSA roster answer, read as `vatusa::get_roster` reads it.
    fn roster_answer(body: Value) -> Vec<RosterMember> {
        serde_json::from_value(body["data"].clone()).unwrap()
    }

    /// The CIDs that are on the roster with their operating initials.
    async fn on_roster(db: &Pool<Sqlite>) -> Vec<u32> {
        sqlx::query_scalar(
            "SELECT cid FROM controller WHERE is_on_roster=TRUE \
             AND operating_initials IS NOT NULL ORDER BY cid",
        )
        .fetch_all(db)
        .await
        .unwrap()
    }

    /// A local errors webhook; each request's body arrives on the receiver.
    fn errors_webhook() -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://{}/api/webhooks/1/token",
            listener.local_addr().unwrap()
        );
        let (bodies, received) = mpsc::channel();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let stream = stream.unwrap();
                let mut reader = BufReader::new(&stream);
                let mut length = 0;
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                    line.clear();
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let _ = bodies.send(String::from_utf8(body).unwrap());
                (&stream)
                    .write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n")
                    .unwrap();
            }
        });
        (url, received)
    }

    #[tokio::test]
    async fn an_empty_roster_answer_removes_nobody() {
        capture_logs();
        let db = test_db().await;
        add_roster(&db, 100).await;
        let (url, posts) = errors_webhook();
        let mut config = Config::default();
        config.discord.webhooks.errors = url;

        let (_, result) = apply_roster(&config, &db, &roster_answer(json!({ "data": [] }))).await;

        assert!(result.is_err(), "the sync reports the empty answer");
        assert_eq!(on_roster(&db).await, (1..=100).collect::<Vec<u32>>());
        let errors = logged("listed no controllers");
        assert!(
            errors.iter().any(|line| line.starts_with("ERROR")),
            "{errors:?}"
        );
        let post: Value =
            serde_json::from_str(&posts.recv_timeout(Duration::from_secs(5)).unwrap()).unwrap();
        assert_eq!(post["content"], EMPTY_ROSTER_ANSWER);
    }

    #[tokio::test]
    async fn a_roster_answer_with_controllers_still_removes_the_missing_one() {
        let db = test_db().await;
        add_roster(&db, 3).await;
        // the missing controller is the ATM (vzdv-work#64 AC1)
        sqlx::query("UPDATE controller SET roles='ATM' WHERE cid=2")
            .execute(&db)
            .await
            .unwrap();

        let (_, result) = apply_roster(
            &Config::default(),
            &db,
            &roster_answer(json!({ "data": [member(1), member(3)] })),
        )
        .await;

        assert!(result.is_ok(), "{result:?}");
        assert_eq!(on_roster(&db).await, vec![1, 3]);
        let removed: (bool, Option<String>, String) = sqlx::query_as(
            "SELECT is_on_roster, operating_initials, roles FROM controller WHERE cid=2",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(removed, (false, None, String::new()));
    }

    /// vzdv-work#64: the sync keeps the VATUSA-managed roles VATUSA still lists and
    /// removes the ones it no longer lists; every role set only on the site stays.
    #[tokio::test]
    async fn the_sync_removes_the_vatusa_roles_vatusa_no_longer_lists() {
        let db = test_db().await;
        add_roster(&db, 4).await;
        set_roles(&db, 1, "ATM,WM").await;
        set_roles(&db, 2, "ATM,WM,FE").await;
        set_roles(
            &db,
            3,
            "ATM,DATM,TA,MTR,INS,FE,EC,WM,ATA,AFE,AEC,AWM,FACCBT",
        )
        .await;
        // no stored roles: no empty entry is added
        set_roles(&db, 4, "").await;

        let (_, result) = apply_roster(
            &Config::default(),
            &db,
            &roster_answer(json!({ "data": [
                member_with(1, "ZDV", 5, &[("ZDV", "ATM")]),
                member_with(2, "ZDV", 5, &[]),
                // a role at another facility is not one at ZDV
                member_with(3, "ZDV", 5, &[("ZAB", "ATM"), ("ZAB", "MTR")]),
                member_with(4, "ZDV", 5, &[("ZDV", "ATM")]),
            ] })),
        )
        .await;

        assert!(result.is_ok(), "{result:?}");
        assert_eq!(roles_of(&db, 1).await, "ATM,WM");
        assert_eq!(roles_of(&db, 2).await, "WM,FE");
        assert_eq!(roles_of(&db, 3).await, "FE,EC,WM,ATA,AFE,AEC,AWM,FACCBT");
        assert_eq!(roles_of(&db, 4).await, "ATM");
        assert_eq!(on_roster(&db).await, vec![1, 2, 3, 4]);
    }

    /// vzdv-work#64: INS stays for a home Instructor and for a visitor VATUSA lists as INS
    /// at ZDV, and is removed for a visitor with neither. VATUSA listing INS does not add it.
    #[tokio::test]
    async fn the_sync_keeps_ins_only_for_instructors() {
        let db = test_db().await;
        add_roster(&db, 4).await;
        for cid in 1..=3 {
            set_roles(&db, cid, "INS").await;
        }

        let (_, result) = apply_roster(
            &Config::default(),
            &db,
            &roster_answer(json!({ "data": [
                // a home I1
                member_with(1, "ZDV", 8, &[]),
                // visitors
                member_with(2, "ZAB", 8, &[("ZDV", "INS")]),
                member_with(3, "ZAB", 8, &[("ZAB", "INS")]),
                member_with(4, "ZAB", 8, &[("ZDV", "INS")]),
            ] })),
        )
        .await;

        assert!(result.is_ok(), "{result:?}");
        assert_eq!(roles_of(&db, 1).await, "INS");
        assert_eq!(roles_of(&db, 2).await, "INS");
        assert_eq!(roles_of(&db, 3).await, "");
        assert_eq!(roles_of(&db, 4).await, "");
    }

    /// vzdv-work#64: a controller missing from an answer that lists others loses their
    /// certifications; a listed controller keeps theirs.
    #[tokio::test]
    async fn a_controller_missing_from_the_answer_loses_their_certifications() {
        let db = test_db().await;
        add_roster(&db, 3).await;
        for cid in [1, 2] {
            for name in ["GC T1", "LC T1"] {
                sqlx::query(
                    "INSERT INTO certification (cid, name, value, changed_on, set_by) \
                     VALUES ($1, $2, 'certified', '2024-01-01T00:00:00Z', 3)",
                )
                .bind(cid)
                .bind(name)
                .execute(&db)
                .await
                .unwrap();
            }
        }

        let (_, result) = apply_roster(
            &Config::default(),
            &db,
            &roster_answer(json!({ "data": [member(1), member(3)] })),
        )
        .await;

        assert!(result.is_ok(), "{result:?}");
        let certified: Vec<(u32, String)> =
            sqlx::query_as("SELECT cid, name FROM certification ORDER BY cid, name")
                .fetch_all(&db)
                .await
                .unwrap();
        assert_eq!(
            certified,
            vec![(1, "GC T1".to_owned()), (1, "LC T1".to_owned())]
        );
    }

    /// vzdv-work#64: an answer that lists no controllers removes no role and changes nothing.
    #[tokio::test]
    async fn an_empty_roster_answer_removes_no_role() {
        let db = test_db().await;
        add_roster(&db, 3).await;
        set_roles(&db, 1, "ATM").await;
        sqlx::query(
            "INSERT INTO certification (cid, name, value, changed_on, set_by) \
             VALUES (1, 'GC T1', 'certified', '2024-01-01T00:00:00Z', 2)",
        )
        .execute(&db)
        .await
        .unwrap();
        let snapshot = async || {
            let controllers: Vec<(u32, bool, String, String, Option<String>)> = sqlx::query_as(
                "SELECT cid, is_on_roster, roles, home_facility, operating_initials \
                 FROM controller ORDER BY cid",
            )
            .fetch_all(&db)
            .await
            .unwrap();
            let certifications: Vec<(u32, String, String)> =
                sqlx::query_as("SELECT cid, name, value FROM certification ORDER BY id")
                    .fetch_all(&db)
                    .await
                    .unwrap();
            (controllers, certifications)
        };
        let before = snapshot().await;

        let (_, result) = apply_roster(
            &Config::default(),
            &db,
            &roster_answer(json!({ "data": [] })),
        )
        .await;

        assert!(result.is_err(), "the sync reports the empty answer");
        assert_eq!(snapshot().await, before);
        assert_eq!(roles_of(&db, 1).await, "ATM");
        assert_eq!(before.1.len(), 1);
    }

    /// A row for a controller the logging tests use, with a name and email to look for.
    async fn add_controller(
        db: &Pool<Sqlite>,
        cid: u32,
        on_roster: bool,
        roles: &str,
        initials: Option<&str>,
        certifications: &[&str],
    ) {
        sqlx::query(
            "INSERT INTO controller (cid, first_name, last_name, email, operating_initials, \
             rating, status, home_facility, is_on_roster, roles, join_date) \
             VALUES ($1, 'Secretfirst', 'Secretlast', 'secret@example.com', $2, 4, 'active', $3, \
             $4, $5, '2024-01-01T00:00:00Z')",
        )
        .bind(cid)
        .bind(initials)
        .bind(if on_roster { "ZDV" } else { "" })
        .bind(on_roster)
        .bind(roles)
        .execute(db)
        .await
        .unwrap();
        for name in certifications {
            sqlx::query(sql::CREATE_CERTIFICATION)
                .bind(cid)
                .bind(name)
                .bind("certified")
                .bind(chrono::Utc::now())
                .bind(1)
                .execute(db)
                .await
                .unwrap();
        }
    }

    /// One controller as VATUSA lists them, with a name and email to look for.
    fn listed(cid: u32, facility: &str, role: Option<&str>) -> Value {
        let mut listed = member(cid);
        listed["fname"] = json!("Secretfirst");
        listed["lname"] = json!("Secretlast");
        listed["email"] = json!("secret@example.com");
        listed["facility"] = json!(facility);
        if let Some(role) = role {
            listed["roles"] = json!([{
                "id": 1,
                "cid": cid,
                "facility": "ZDV",
                "role": role,
                "created_at": "2024-01-01T00:00:00+00:00"
            }]);
        }
        listed
    }

    /// The one log line about `cid`, without its level.
    fn change_line(cid: u32) -> String {
        let lines = logged(&format!("Roster change: {cid} "));
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(!lines[0].contains("Secret"), "no names: {lines:?}");
        assert!(!lines[0].contains('@'), "no emails: {lines:?}");
        lines[0].strip_prefix("INFO ").unwrap().to_owned()
    }

    /// vzdv-work#117 AC1, AC3, AC4: a full sync logs each controller it removes, adds and
    /// changes, and one summary line.
    #[tokio::test]
    async fn a_full_sync_logs_each_change_and_a_summary() {
        capture_logs();
        let db = test_db().await;
        // removed; added; added again; changed; the same as before
        add_controller(&db, 8_200_001, true, "WM,MTR", Some("AB"), &["GC T1"]).await;
        add_controller(&db, 8_200_003, false, "", None, &[]).await;
        add_controller(&db, 8_200_004, true, "", Some("CD"), &[]).await;
        add_controller(&db, 8_200_005, true, "WM", Some("EF"), &["GC T1"]).await;
        // off the roster already: one with something left, one with nothing to clear
        add_controller(&db, 8_200_006, false, "WM", Some("GH"), &["GC T1", "LC T1"]).await;
        add_controller(&db, 8_200_007, false, "", None, &[]).await;

        let (tally, result) = apply_roster(
            &Config::default(),
            &db,
            &roster_answer(json!({ "data": [
                listed(8_200_002, "ZDV", None),
                listed(8_200_003, "ZAB", None),
                listed(8_200_004, "ZAB", Some("MTR")),
                listed(8_200_005, "ZDV", None),
            ] })),
        )
        .await;

        assert!(result.is_ok(), "{result:?}");
        assert_eq!(tally.removed, vec![8_200_001]);
        assert_eq!(
            change_line(8_200_001),
            "Roster change: 8200001 removed by the full roster sync: not listed in VATUSA's \
             roster answer. Before: on the roster, home, rating S3, roles MTR,WM, initials AB, \
             1 certification (GC T1 certified). Cleared: roles MTR,WM, initials AB, \
             1 certification (GC T1 certified), home facility ZDV. Kept: nothing."
        );
        let added = "added by the full roster sync: listed in VATUSA's roster answer. Before:";
        let line = change_line(8_200_002);
        assert!(
            line.starts_with(&format!(
                "Roster change: 8200002 {added} no record. Now: on the roster, home, rating S3, \
                 no roles, 0 certifications, initials "
            )),
            "{line}"
        );
        let line = change_line(8_200_003);
        assert!(
            line.starts_with(&format!(
                "Roster change: 8200003 {added} off the roster, rating S3, no roles, no \
                 initials, 0 certifications. Now: on the roster, visitor from ZAB, rating S3, "
            )),
            "{line}"
        );
        assert_eq!(
            change_line(8_200_004),
            "Roster change: 8200004 changed by the full roster sync: listed in VATUSA's roster \
             answer. on the roster, home -> on the roster, visitor from ZAB; roles added MTR."
        );
        assert_eq!(
            change_line(8_200_006),
            "Roster change: 8200006 changed by the full roster sync: not listed in VATUSA's \
             roster answer. roles removed WM; initials GH -> none; removed 2 certifications (GC T1 \
             certified, LC T1 certified)."
        );
        for cid in [8_200_005, 8_200_007] {
            assert_eq!(logged(&format!("Roster change: {cid} ")).len(), 0, "{cid}");
        }
        let summary = "INFO Full roster sync finished: 4 controllers in VATUSA's answer; 3 on the \
                       roster before, 4 after; 2 added, 1 removed, 1 changed, 1 already off the \
                       roster with something cleared, 0 failed";
        assert_eq!(logged(summary), vec![summary]);
    }

    /// vzdv-work#117 AC4: a sync that stops early still ends with its summary line.
    #[tokio::test]
    async fn a_sync_that_stops_early_logs_a_summary() {
        capture_logs();
        let db = test_db().await;
        add_roster(&db, 41).await;

        let (_, result) = apply_roster(&Config::default(), &db, &[]).await;

        assert!(result.is_err());
        assert_eq!(
            logged("41 on the roster before"),
            vec![
                "INFO Full roster sync stopped early: 0 controllers in VATUSA's answer; 41 on the \
                 roster before, 41 after; 0 added, 0 removed, 0 changed, 0 already off the roster \
                 with something cleared, 0 failed"
            ]
        );
    }

    /// vzdv-work#117 AC3: the quick sync staff ask for logs what it changed, and that it
    /// was the one that did.
    #[tokio::test]
    async fn a_quick_sync_logs_its_change() {
        capture_logs();
        let db = test_db().await;
        add_controller(&db, 8_200_010, true, "", Some("AB"), &[]).await;
        let controller = &roster_answer(json!({ "data": [listed(8_200_010, "ZAB", None)] }))[0];

        let (kind, result) = update_and_log(&db, controller, QUICK_SYNC).await;

        assert!(result.is_ok(), "{result:?}");
        assert_eq!(kind, Kind::Changed);
        assert_eq!(
            change_line(8_200_010),
            "Roster change: 8200010 changed by the quick VATUSA sync requested on the site: from \
             VATUSA's record of them. on the roster, home -> on the roster, visitor from ZAB."
        );
    }

    /// vzdv-work#117 AC6: one short message with the count and CIDs, to the audit webhook
    /// or else to the errors webhook.
    #[tokio::test]
    async fn removals_are_posted_to_one_webhook() {
        let content = |posts: &mpsc::Receiver<String>| {
            let post = posts.recv_timeout(Duration::from_secs(5)).unwrap();
            let post: Value = serde_json::from_str(&post).unwrap();
            post["content"].as_str().unwrap().to_owned()
        };
        let (errors, errors_posts) = errors_webhook();
        let (audit, audit_posts) = errors_webhook();
        let mut config = Config::default();
        config.discord.webhooks.errors = errors;

        post_removed(&config, &[8_200_020]).await;
        assert_eq!(
            content(&errors_posts),
            "The roster sync took 1 controller off the roster, not listed in VATUSA's roster \
             answer: 8200020"
        );

        config.discord.webhooks.audit = audit;
        let many: Vec<u32> = (0..500).map(|i| 8_300_000 + i).collect();
        post_removed(&config, &many).await;
        let message = content(&audit_posts);
        assert!(
            message.starts_with("The roster sync took 500 controllers off the roster, "),
            "{message}"
        );
        assert!(
            message.ends_with("8300099 and 400 more, see the log"),
            "{message}"
        );
        assert!(message.len() < 2000, "Discord's limit: {}", message.len());
        assert!(errors_posts.try_recv().is_err(), "only one webhook is used");
    }

    /// vzdv-work#117 AC2: what VATUSA now lists for a removed controller is logged, a
    /// lookup that fails is logged too, and the lookups are spaced out.
    #[tokio::test]
    async fn removed_controllers_are_looked_up_at_vatusa() {
        capture_logs();
        let started = std::time::Instant::now();
        let pause = Duration::from_millis(50);

        log_vatusa_records(&[8_200_030, 8_200_031, 8_200_032], pause, async |cid| {
            if cid == 8_200_031 {
                return Err(VatusaError::Unknown(500, "controller info").into());
            }
            let mut record = listed(cid, "ZAB", None);
            record["facility_join"] = json!("2026-12-21T01:02:03+00:00");
            if cid == 8_200_032 {
                record["visiting_facilities"] = json!([{
                    "id": 1,
                    "cid": cid,
                    "facility": "ZLA",
                    "created_at": "2024-01-01T00:00:00+00:00",
                    "updated_at": "2024-01-01T00:00:00+00:00"
                }]);
            }
            Ok(serde_json::from_value(record).unwrap())
        })
        .await;

        assert!(started.elapsed() >= pause * 2, "{:?}", started.elapsed());
        assert_eq!(
            change_line(8_200_030),
            "Roster change: 8200030 was removed. VATUSA now lists home facility ZAB since \
             2026-12-21, rating S3, visiting nowhere."
        );
        assert_eq!(
            logged("Roster change: 8200031 "),
            vec![
                "WARN Roster change: 8200031 was removed. What VATUSA now lists for them could \
                 not be read: A 500 unknown error was returned by the VATUSA controller info API"
            ]
        );
        assert!(change_line(8_200_032).ends_with("rating S3, visiting ZLA."));
    }

    /// vzdv-work#117 AC2: at most [`MAX_LOOKUPS`] lookups after a sync, and none after
    /// VATUSA answered 429.
    #[tokio::test]
    async fn vatusa_lookups_stay_few() {
        capture_logs();
        let asked = std::sync::Mutex::new(Vec::new());
        let removed: Vec<u32> = (0..25).map(|i| 8_200_100 + i).collect();
        log_vatusa_records(&removed, Duration::ZERO, async |cid| {
            asked.lock().unwrap().push(cid);
            Ok(serde_json::from_value(listed(cid, "ZAB", None)).unwrap())
        })
        .await;
        assert_eq!(*asked.lock().unwrap(), removed[..20]);
        assert_eq!(
            logged("8200124").len(),
            1,
            "the ones not looked up are logged"
        );

        asked.lock().unwrap().clear();
        log_vatusa_records(&[8_200_201, 8_200_202], Duration::ZERO, async |cid| {
            asked.lock().unwrap().push(cid);
            Err(VatusaError::Unknown(429, "controller info").into())
        })
        .await;
        assert_eq!(*asked.lock().unwrap(), vec![8_200_201]);
    }
}
