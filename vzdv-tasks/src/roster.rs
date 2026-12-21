//! Background task for updating the roster from VATUSA.

use anyhow::{Result, bail};
use chrono::DateTime;
use itertools::Itertools;
use log::{debug, error, info};
use sqlx::{Pool, Row, Sqlite, sqlite::SqliteRow};
use vzdv::{
    GENERAL_HTTP_CLIENT,
    config::Config,
    generate_operating_initials_for, retrieve_all_in_use_ois,
    sql::{self, Certification, Controller, IPC},
    vatusa::{self, MembershipType, RosterMember},
};

/// Logged and posted to the errors webhook when VATUSA's roster answer lists no controllers.
const EMPTY_ROSTER_ANSWER: &str = "Full roster sync stopped: VATUSA's roster answer listed no \
     controllers, so nobody was taken off the roster. The next full sync tries again in 2 hours.";

/// The roles VATUSA manages: the sync adds them when VATUSA lists them and removes them
/// when it no longer does. Every other role is set only on the site, and the sync keeps it.
const VATUSA_MANAGED_ROLES: [&str; 5] = ["ATM", "DATM", "TA", "MTR", "INS"];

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
        info!(
            "{} {} ({}) added to DB with OIs {new_ois}",
            &controller.first_name, &controller.last_name, controller.cid
        );
    } else {
        debug!(
            "{} {} ({}) updated in DB",
            &controller.first_name, &controller.last_name, controller.cid
        );
    }
    Ok(())
}

/// Update the stored roster with fresh data from VATUSA.
pub async fn update_roster(config: &Config, db: &Pool<Sqlite>) -> Result<()> {
    let roster_data = vatusa::get_roster("ZDV", MembershipType::Both).await?;
    debug!("Got roster response");
    apply_roster(config, db, &roster_data).await
}

/// Store VATUSA's roster answer and take everyone it does not list off the roster.
///
/// An answer that lists no controllers at all is an upstream fault, not an empty
/// facility: nothing is changed, the error is logged and posted to the errors
/// webhook, and an error is returned.
async fn apply_roster(
    config: &Config,
    db: &Pool<Sqlite>,
    roster_data: &[RosterMember],
) -> Result<()> {
    /*
     * Don't use a transaction here; instead, attempt to update every controller's
     * data. Don't error-out unless VATUSA doesn't give any data.
     */
    if roster_data.is_empty() {
        error!("{EMPTY_ROSTER_ANSWER}");
        post_to_errors_webhook(config, EMPTY_ROSTER_ANSWER).await;
        bail!("VATUSA's roster answer listed no controllers");
    }
    for controller in roster_data {
        if let Err(e) = update_controller_record(db, controller).await {
            error!("Error updating controller {} in DB: {e}", controller.cid);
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
        }
    }
    debug!(
        "The following controllers are in the DB but not on the roster: {}",
        not_on_roster.iter().map(|n| n.to_string()).join(", ")
    );

    Ok(())
}

/// Post `message` to the errors Discord webhook, if one is set; a failed post is only logged.
async fn post_to_errors_webhook(config: &Config, message: &str) {
    if config.discord.webhooks.errors.is_empty() {
        return;
    }
    let posted = GENERAL_HTTP_CLIENT
        .post(&config.discord.webhooks.errors)
        .json(&serde_json::json!({ "content": message }))
        .send()
        .await
        .and_then(|resp| resp.error_for_status());
    if let Err(e) = posted {
        error!("Could not post to the errors webhook: {e}");
    }
}

async fn partial_update_roster_single(db: &Pool<Sqlite>, message: &IPC) -> Result<()> {
    // update just this member in the roster
    let cid = message.data.parse()?;
    let controller = vatusa::get_controller_info(cid, None).await?;
    update_controller_record(db, &controller).await?;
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

        let result = apply_roster(&config, &db, &roster_answer(json!({ "data": [] }))).await;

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

        let result = apply_roster(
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

        let result = apply_roster(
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

        let result = apply_roster(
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

        let result = apply_roster(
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

        let result = apply_roster(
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
}
