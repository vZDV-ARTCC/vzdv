//! Delete expired sessions from the database.
//!
//! tower-sessions skips an expired session when it loads one, but nothing deletes
//! the row, so without this the `tower_sessions` table keeps every session ever made.

use log::{error, info};
use sqlx::SqlitePool;
use std::time::Duration;
use tokio::time::{MissedTickBehavior, interval};

/// Delete every session whose expiry has passed; return how many rows were deleted.
///
/// The same rows as `SqliteStore::delete_expired` in tower-sessions-sqlx-store: its
/// default table, compared through `datetime()` so the RFC 3339 text in `expiry_date`
/// compares as a time. A live session is not touched.
pub async fn delete_expired_sessions(db: &SqlitePool) -> Result<u64, sqlx::Error> {
    let result =
        sqlx::query("DELETE FROM tower_sessions WHERE datetime(expiry_date) < datetime('now')")
            .execute(db)
            .await?;
    Ok(result.rows_affected())
}

/// Delete expired sessions at start-up and then once every `period`, for as long as
/// the site runs.
///
/// Each run writes one log line with the number of rows deleted. A failed run is
/// logged and the next one still happens. tower-sessions' own
/// `continuously_delete_expired` runs the same delete, but it does not say how many
/// rows went and it stops for good after its first error.
pub async fn purge_expired_sessions(db: SqlitePool, period: Duration) {
    let mut ticker = interval(period);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        // the first tick completes at once
        ticker.tick().await;
        match delete_expired_sessions(&db).await {
            Ok(deleted) => info!("Session purge: {deleted} expired sessions deleted"),
            Err(e) => error!("Session purge failed: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::delete_expired_sessions;
    use crate::shared::SESSION_USER_INFO_KEY;
    use sqlx::sqlite::SqlitePoolOptions;
    use std::collections::HashMap;
    use time::{Duration, OffsetDateTime};
    use tower_sessions::{
        SessionStore,
        session::{Id, Record},
    };
    use tower_sessions_sqlx_store::SqliteStore;

    /// A session of a signed-in controller that expires at `expiry_date`.
    fn signed_in_session(cid: u32, expiry_date: OffsetDateTime) -> Record {
        let mut data = HashMap::new();
        data.insert(
            SESSION_USER_INFO_KEY.to_string(),
            serde_json::json!({ "cid": cid }),
        );
        Record {
            id: Id::default(),
            data,
            expiry_date,
        }
    }

    #[tokio::test]
    async fn test_delete_expired_sessions() {
        // one connection: each connection to `sqlite::memory:` is its own database
        let db = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        let store = SqliteStore::new(db.clone());
        store.migrate().await.unwrap();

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

        assert_eq!(delete_expired_sessions(&db).await.unwrap(), 2);

        // only the live session's row is left
        let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM tower_sessions")
            .fetch_all(&db)
            .await
            .unwrap();
        assert_eq!(ids, [live.id.to_string()]);

        // and it still signs its controller in: the store loads it with its user
        let loaded = store
            .load(&live.id)
            .await
            .unwrap()
            .expect("the live session was deleted");
        assert_eq!(
            loaded.data[SESSION_USER_INFO_KEY],
            live.data[SESSION_USER_INFO_KEY]
        );

        // the next run finds nothing more to delete
        assert_eq!(delete_expired_sessions(&db).await.unwrap(), 0);
    }
}
