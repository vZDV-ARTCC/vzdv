//! The SQLite database the site, the bot and the tasks share.
//!
//! The three are separate processes (containers, in production) with one database
//! file, so every connection is opened here, with the same settings:
//!
//! - WAL journal mode: readers never wait for the writer, nor it for them. The `-wal`
//!   and `-shm` files beside the database are part of it, and all processes must see
//!   the same ones: mount the directory, not the file, and only from a local disk.
//! - A busy timeout: SQLite has one writer at a time, so a write waits for its turn
//!   instead of failing with `SQLITE_BUSY`.
//!
//! A transaction starts with [`begin_write`], never with `Pool::begin` (`clippy.toml`
//! refuses it).

use crate::{config::Config, sql};
use anyhow::Result;
use log::{info, warn};
use sqlx::{
    Executor, Sqlite, SqlitePool, Transaction,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteSynchronous},
};
use std::{path::Path, time::Duration};
use tokio::time::{Instant, sleep, timeout};

/// Longest wait of a write for the other processes' writes to finish.
///
/// Below the site's 30-second request timeout, so a request that can't write says so.
pub const BUSY_TIMEOUT: Duration = Duration::from_secs(10);

/// Longest wait, when stopping, for the statements still running.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

/// The settings of every connection to the database file.
fn connect_options(path: &Path) -> SqliteConnectOptions {
    SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .busy_timeout(BUSY_TIMEOUT)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
}

/// Connect to the SQLite file at the destination, if it exists. If it does
/// not, a new file is created and statements to create tables are executed.
///
/// Safe to call from several processes at once, on a new file too.
pub async fn load_db(config: &Config) -> Result<SqlitePool> {
    let path = Path::new(&config.database.file);
    if !path.exists() {
        warn!("Creating new database file");
    }
    let pool = connect(path).await?;
    create_tables(&pool).await?;

    // SQLite keeps the old mode, without an error, where it can't use WAL
    let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(&pool)
        .await?;
    if mode == "wal" {
        info!("Database open in WAL mode, busy timeout {BUSY_TIMEOUT:?}");
    } else {
        warn!(
            "The database is in journal mode \"{mode}\", not WAL: is it on a network filesystem? Processes sharing it will block each other."
        );
    }
    Ok(pool)
}

/// Open the pool, trying again while another process has the file locked.
///
/// The switch of a new file to WAL is the one lock SQLite doesn't wait for itself.
async fn connect(path: &Path) -> sqlx::Result<SqlitePool> {
    let deadline = Instant::now() + BUSY_TIMEOUT;
    loop {
        match SqlitePool::connect_with(connect_options(path)).await {
            Err(e) if is_busy(&e) && Instant::now() < deadline => {
                sleep(Duration::from_millis(50)).await;
            }
            result => return result,
        }
    }
}

/// Whether the error is SQLite's `SQLITE_BUSY` or one of its extended codes.
fn is_busy(error: &sqlx::Error) -> bool {
    const SQLITE_BUSY: i32 = 5;
    error
        .as_database_error()
        .and_then(|e| e.code())
        .and_then(|code| code.parse::<i32>().ok())
        .is_some_and(|code| code & 0xff == SQLITE_BUSY)
}

/// Create the tables in a database that has none, all of them or none of them.
///
/// Of several processes that start on a new file, one creates them while the others
/// wait for its transaction.
async fn create_tables(db: &SqlitePool) -> sqlx::Result<()> {
    const HAS_TABLES: &str = "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table')";
    if sqlx::query_scalar(HAS_TABLES).fetch_one(db).await? {
        return Ok(());
    }
    let mut tx = begin_write(db).await?;
    if !sqlx::query_scalar(HAS_TABLES).fetch_one(&mut *tx).await? {
        tx.execute(sql::CREATE_TABLES).await?;
    }
    tx.commit().await
}

/// Start a transaction that writes.
///
/// `BEGIN IMMEDIATE` waits for its turn to write (up to [`BUSY_TIMEOUT`]) before the
/// first statement. `Pool::begin` starts as a reader: if it reads first and another
/// process writes before it does, its own write fails at once with
/// `SQLITE_BUSY_SNAPSHOT`, whatever the busy timeout.
///
/// Nothing else can write until it ends, so no network call belongs inside one.
pub async fn begin_write(db: &SqlitePool) -> sqlx::Result<Transaction<'static, Sqlite>> {
    db.begin_with("BEGIN IMMEDIATE").await
}

/// Close the database before the process exits, once the statements still running end.
///
/// The last process to close it writes the WAL back into the database file.
pub async fn close(db: &SqlitePool) {
    if timeout(CLOSE_TIMEOUT, db.close()).await.is_err() {
        warn!("Still using the database after {CLOSE_TIMEOUT:?}, stopping anyway");
    }
}

#[cfg(test)]
mod tests {
    use super::{BUSY_TIMEOUT, begin_write, close, is_busy, load_db};
    use crate::config::Config;
    use sqlx::SqlitePool;
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU32, Ordering},
    };

    /// A new directory for one test's database, removed at the end.
    struct Dir(PathBuf);

    impl Dir {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("vzdv-db-{}-{n}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        /// Open the directory's database the way each service does.
        async fn open(&self) -> SqlitePool {
            let mut config = Config::default();
            config.database.file = self.0.join("vzdv.sqlite").display().to_string();
            load_db(&config).await.unwrap()
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    async fn set(db: impl sqlx::SqliteExecutor<'_>, value: &str) -> sqlx::Result<()> {
        sqlx::query("INSERT INTO kvs VALUES ('k', $1) ON CONFLICT DO UPDATE SET value = $1")
            .bind(value)
            .execute(db)
            .await
            .map(|_| ())
    }

    async fn get(db: impl sqlx::SqliteExecutor<'_>) -> Option<String> {
        sqlx::query_scalar("SELECT value FROM kvs WHERE key = 'k'")
            .fetch_optional(db)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn every_connection_has_the_settings() {
        let dir = Dir::new();
        let db = dir.open().await;
        let mut connections = Vec::new();
        for _ in 0..3 {
            connections.push(db.acquire().await.unwrap());
        }
        for connection in &mut connections {
            let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
                .fetch_one(&mut **connection)
                .await
                .unwrap();
            let busy: i64 = sqlx::query_scalar("PRAGMA busy_timeout")
                .fetch_one(&mut **connection)
                .await
                .unwrap();
            assert_eq!(
                (mode.as_str(), busy),
                ("wal", BUSY_TIMEOUT.as_millis() as i64)
            );
        }
    }

    /// Services that start together on an empty volume all get the whole schema.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn services_can_start_together_on_a_new_file() {
        for _ in 0..10 {
            let dir = Dir::new();
            let opened = tokio::join!(dir.open(), dir.open(), dir.open(), dir.open());
            for db in [opened.0, opened.1, opened.2, opened.3] {
                set(&db, "x").await.unwrap();
                close(&db).await;
            }
        }
    }

    /// Why `begin_write` exists: the same transaction, read first and then write, with
    /// another service's write in between.
    #[tokio::test]
    async fn a_transaction_that_reads_first_can_still_write() {
        let dir = Dir::new();
        let (tasks, site) = (dir.open().await, dir.open().await);
        set(&site, "first").await.unwrap();

        // deferred: it fails at once, without waiting
        #[allow(clippy::disallowed_methods)]
        let mut tx = tasks.begin().await.unwrap();
        assert_eq!(get(&mut *tx).await.as_deref(), Some("first"));
        set(&site, "second").await.unwrap();
        let error = set(&mut *tx, "third").await.unwrap_err();
        assert!(is_busy(&error), "{error}");
        drop(tx);

        // immediate: the other write waits for it, and both are kept
        let mut tx = begin_write(&tasks).await.unwrap();
        assert_eq!(get(&mut *tx).await.as_deref(), Some("second"));
        let other = tokio::spawn(async move { set(&site, "fourth").await });
        set(&mut *tx, "third").await.unwrap();
        assert_eq!(get(&mut *tx).await.as_deref(), Some("third"));
        tx.commit().await.unwrap();
        other.await.unwrap().unwrap();
        assert_eq!(get(&tasks).await.as_deref(), Some("fourth"));
    }
}
