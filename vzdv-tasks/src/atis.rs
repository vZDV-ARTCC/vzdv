//! Background task for deleting stale ATIS data from the database.

use anyhow::{Result, bail};
use chrono::{DateTime, TimeDelta, Utc};
use log::{debug, error};
use serde_json::json;
use sqlx::{Pool, Sqlite};
use std::{collections::HashSet, time::Duration};
use vatsim_utils::live_api::Vatsim;
use vzdv::sql::{self, Atis};

/// `kvs` key of the latest check of which ATISes are online on VATSIM.
const ONLINE_ATIS_KEY: &str = "online_atis";
/// How old an ATIS update must be before it can be deleted.
const MAX_AGE: TimeDelta = TimeDelta::hours(1);
/// How recent the online check must be for the cleanup to act on it.
const MAX_CHECK_AGE: TimeDelta = TimeDelta::minutes(15);

/// Record which ATISes are online on VATSIM, for [`cleanup`].
pub async fn check_online(db: &Pool<Sqlite>) -> Result<()> {
    let fetch = async { anyhow::Ok(Vatsim::new().await?.get_v3_data().await?) };
    let Ok(data) = tokio::time::timeout(Duration::from_secs(30), fetch).await else {
        bail!("timed out getting the VATSIM feed");
    };
    let callsigns: HashSet<String> = data?.atis.into_iter().map(|a| a.callsign).collect();
    let online = json!({ "checked": Utc::now(), "callsigns": callsigns });
    sqlx::query(sql::UPSERT_KVS_ENTRY)
        .bind(ONLINE_ATIS_KEY)
        .bind(online.to_string())
        .execute(db)
        .await?;
    Ok(())
}

/// The ATIS callsigns of the latest online check, if it's recent.
async fn recently_online(db: &Pool<Sqlite>, now: DateTime<Utc>) -> Result<Option<HashSet<String>>> {
    let Some((_, value)): Option<(String, String)> = sqlx::query_as(sql::GET_KVS_ENTRY)
        .bind(ONLINE_ATIS_KEY)
        .fetch_optional(db)
        .await?
    else {
        return Ok(None);
    };
    let mut online: serde_json::Value = serde_json::from_str(&value)?;
    let checked: DateTime<Utc> = serde_json::from_value(online["checked"].take())?;
    if now - checked > MAX_CHECK_AGE {
        return Ok(None);
    }
    Ok(Some(serde_json::from_value(online["callsigns"].take())?))
}

/// Delete ATIS data over an hour old whose station isn't online on VATSIM,
/// e.g. after vATIS crashed without sending its disconnect update.
///
/// vATIS only sends an update when the ATIS changes, so an online station's
/// data can be any age. Nothing is deleted without a recent online check.
pub async fn cleanup(db: &Pool<Sqlite>) -> Result<()> {
    let now = Utc::now();
    let Some(online) = recently_online(db, now).await? else {
        debug!("No recent check of online ATISes; not deleting any");
        return Ok(());
    };
    let data: Vec<Atis> = sqlx::query_as(sql::GET_ALL_ATIS_ENTRIES)
        .fetch_all(db)
        .await?;
    let expired: Vec<_> = data
        .iter()
        .filter(|e| {
            now - e.timestamp >= MAX_AGE && !online.contains(&e.atis_type.callsign(&e.facility))
        })
        .map(|e| e.id)
        .collect();
    for index in expired {
        if let Err(e) = sqlx::query(sql::DELETE_ATIS_ENTRY)
            .bind(index)
            .execute(db)
            .await
        {
            error!("Could not delete stale ATIS {index}: {e}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::{Executor, sqlite::SqlitePoolOptions};
    use vzdv::ids::AtisType;

    async fn test_db() -> Pool<Sqlite> {
        let db = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        db.execute(sql::CREATE_TABLES).await.unwrap();
        db
    }

    /// An ATIS is kept for as long as its station is online on VATSIM, however
    /// old its last update is; a station that went offline loses its ATIS.
    #[tokio::test]
    async fn cleanup_keeps_atis_while_station_online() {
        let db = test_db().await;
        let received = Utc::now() - TimeDelta::minutes(90);
        for facility in ["KDEN", "KAPA"] {
            sqlx::query(sql::UPSERT_ATIS_ENTRY)
                .bind(facility)
                .bind("PRESET")
                .bind("A")
                .bind(AtisType::Combined)
                .bind("")
                .bind("")
                .bind(received)
                .bind("")
                .bind("")
                .execute(&db)
                .await
                .unwrap();
        }
        // the latest check of the VATSIM feed lists KDEN's ATIS but not KAPA's
        let online = serde_json::json!({ "checked": Utc::now(), "callsigns": ["KDEN_ATIS"] });
        sqlx::query(sql::UPSERT_KVS_ENTRY)
            .bind("online_atis")
            .bind(online.to_string())
            .execute(&db)
            .await
            .unwrap();

        cleanup(&db).await.unwrap();

        let left: Vec<Atis> = sqlx::query_as(sql::GET_ALL_ATIS_ENTRIES)
            .fetch_all(&db)
            .await
            .unwrap();
        let left: Vec<&str> = left.iter().map(|a| a.facility.as_str()).collect();
        assert!(
            left.contains(&"KDEN"),
            "KDEN is still online but its ATIS was deleted (left: {left:?})"
        );
        assert!(
            !left.contains(&"KAPA"),
            "KAPA went offline but its ATIS was kept (left: {left:?})"
        );
    }

    /// Without a recent check of the VATSIM feed, no ATIS is deleted.
    #[tokio::test]
    async fn cleanup_needs_a_recent_online_check() {
        let db = test_db().await;
        sqlx::query(sql::UPSERT_ATIS_ENTRY)
            .bind("KAPA")
            .bind("PRESET")
            .bind("A")
            .bind(AtisType::Combined)
            .bind("")
            .bind("")
            .bind(Utc::now() - TimeDelta::hours(2))
            .bind("")
            .bind("")
            .execute(&db)
            .await
            .unwrap();
        let count = || async {
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM atis")
                .fetch_one(&db)
                .await
                .unwrap()
        };

        cleanup(&db).await.unwrap();
        assert_eq!(count().await, 1, "deleted without any online check");

        let stale = json!({ "checked": Utc::now() - TimeDelta::minutes(30), "callsigns": [] });
        sqlx::query(sql::UPSERT_KVS_ENTRY)
            .bind(ONLINE_ATIS_KEY)
            .bind(stale.to_string())
            .execute(&db)
            .await
            .unwrap();
        cleanup(&db).await.unwrap();
        assert_eq!(count().await, 1, "deleted after a stale online check");
    }
}
