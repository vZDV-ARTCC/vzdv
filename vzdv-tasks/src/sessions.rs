//! Delete expired website sessions from the database.
//!
//! The site keeps its sessions in the `tower_sessions` table, which its session
//! store (tower-sessions' `SqliteStore`) creates. The store skips an expired session
//! when it loads one, but nothing deletes the row, so without this job the table
//! keeps every session ever made.

use log::{Level, log};
use sqlx::SqlitePool;

/// Delete every session whose expiry has passed; return how many rows were deleted.
///
/// The same rows as `SqliteStore::delete_expired` in tower-sessions-sqlx-store: its
/// default table, compared through `datetime()` so the RFC 3339 text in `expiry_date`
/// compares as a time. A live session is not touched.
///
/// It is one short statement. The database is in WAL mode, so the site and the bot
/// keep reading while it runs, and a write from them waits for it (up to the pool's
/// 5-second busy timeout) instead of failing.
pub async fn delete_expired(db: &SqlitePool) -> Result<u64, sqlx::Error> {
    let result =
        sqlx::query("DELETE FROM tower_sessions WHERE datetime(expiry_date) < datetime('now')")
            .execute(db)
            .await?;
    Ok(result.rows_affected())
}

/// The job: delete the expired sessions and log one line saying how many went.
///
/// A database error is logged, not returned, so the scheduler runs the job again
/// at its next time.
pub async fn purge_expired(db: &SqlitePool) {
    let (level, line) = log_line(&delete_expired(db).await);
    log!(level, "{line}");
}

/// The one log line of a run: its level and its text.
fn log_line(result: &Result<u64, sqlx::Error>) -> (Level, String) {
    match result {
        Ok(deleted) => (
            Level::Info,
            format!("Session purge: {deleted} expired sessions deleted"),
        ),
        Err(e) => (Level::Error, format!("Session purge failed: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::{delete_expired, log_line, purge_expired};
    use log::Level;
    use sqlx::{SqlitePool, sqlite::SqlitePoolOptions};
    use std::collections::HashMap;
    use tower_sessions::{
        SessionStore,
        cookie::time::{Duration, OffsetDateTime},
        session::{Id, Record},
    };
    use tower_sessions_sqlx_store::SqliteStore;

    /// The session key the site keeps the signed-in user under
    /// (`SESSION_USER_INFO_KEY` in vzdv-site).
    const USER_INFO_KEY: &str = "USER_INFO";

    /// The session key the site keeps the time of its last extension under, in Unix
    /// seconds (`SESSION_LAST_EXTENDED_KEY` in vzdv-site's middleware).
    const LAST_EXTENDED_KEY: &str = "LAST_EXTENDED";

    /// An empty in-memory database. One connection: each connection to
    /// `sqlite::memory:` is its own database.
    async fn memory_db() -> SqlitePool {
        SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap()
    }

    /// The site's session store on `db`, with its table created the way the site does.
    async fn session_store(db: &SqlitePool) -> SqliteStore {
        let store = SqliteStore::new(db.clone());
        store.migrate().await.unwrap();
        store
    }

    /// A session of a signed-in controller that expires at `expiry_date`, shaped as the
    /// site writes it: its user, and when it was last extended (the 24-hour inactivity
    /// window before `expiry_date`).
    fn signed_in_session(cid: u32, expiry_date: OffsetDateTime) -> Record {
        let mut data = HashMap::new();
        data.insert(USER_INFO_KEY.to_string(), serde_json::json!({ "cid": cid }));
        data.insert(
            LAST_EXTENDED_KEY.to_string(),
            serde_json::json!((expiry_date - Duration::hours(24)).unix_timestamp()),
        );
        Record {
            id: Id::default(),
            data,
            expiry_date,
        }
    }

    async fn session_ids(db: &SqlitePool) -> Vec<String> {
        sqlx::query_scalar("SELECT id FROM tower_sessions")
            .fetch_all(db)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn test_delete_expired() {
        let db = memory_db().await;
        let store = session_store(&db).await;
        let now = OffsetDateTime::now_utc();
        let mut expired = [
            signed_in_session(1000001, now - Duration::days(30)),
            signed_in_session(1000002, now - Duration::minutes(1)),
        ];
        let mut live = signed_in_session(1000003, now + Duration::hours(23));
        for session in &mut expired {
            store.create(session).await.unwrap();
        }
        store.create(&mut live).await.unwrap();

        assert_eq!(delete_expired(&db).await.unwrap(), 2);

        // only the live session's row is left
        assert_eq!(session_ids(&db).await, [live.id.to_string()]);

        // and it still signs its controller in: the store loads it whole,
        // as the site's session layer does on every request
        let loaded = store
            .load(&live.id)
            .await
            .unwrap()
            .expect("the live session was deleted");
        assert_eq!(loaded.data, live.data);

        // the next run finds nothing more to delete
        assert_eq!(delete_expired(&db).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn test_failed_run_is_logged_and_next_run_goes_on() {
        // no `tower_sessions` table yet, so the delete fails
        let db = memory_db().await;
        let (level, line) = log_line(&delete_expired(&db).await);
        assert_eq!(level, Level::Error);
        assert!(
            line.starts_with("Session purge failed: ") && line.contains("no such table"),
            "{line}"
        );
        // the job logs that and returns, so the scheduler keeps it for its next time
        purge_expired(&db).await;

        // the next run works once the table is there
        let store = session_store(&db).await;
        let mut expired =
            signed_in_session(1000001, OffsetDateTime::now_utc() - Duration::hours(1));
        store.create(&mut expired).await.unwrap();
        purge_expired(&db).await;
        assert!(session_ids(&db).await.is_empty());
    }

    #[test]
    fn test_log_line() {
        assert_eq!(
            log_line(&Ok(6487)),
            (
                Level::Info,
                "Session purge: 6487 expired sessions deleted".to_string()
            )
        );
        assert_eq!(
            log_line(&Ok(0)),
            (
                Level::Info,
                "Session purge: 0 expired sessions deleted".to_string()
            )
        );
    }
}
