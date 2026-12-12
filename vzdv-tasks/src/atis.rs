//! Backgroudn task for deleting stale ATIS data from the database.

use anyhow::Result;
use chrono::{TimeDelta, Utc};
use log::error;
use sqlx::{Pool, Sqlite};
use vzdv::sql::{self, Atis};

/// Delete stale ATIS data from the database.
pub async fn cleanup(db: &Pool<Sqlite>) -> Result<()> {
    let data: Vec<Atis> = sqlx::query_as(sql::GET_ALL_ATIS_ENTRIES)
        .fetch_all(db)
        .await?;
    let now = Utc::now();
    let expired: Vec<_> = data
        .iter()
        .filter(|e| (now - e.timestamp) >= TimeDelta::hours(1))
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
}
