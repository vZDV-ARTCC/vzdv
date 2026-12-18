-- vZDV schema migration 02: pre-release -> ids (the IDS, PR #45).
-- Takes a database at pre-release's schema to ids's CREATE_TABLES
-- (vzdv/src/sql.rs). A database still at master's schema needs
-- 01-master-to-pre-release.sql first.
--
-- CREATE_TABLES only runs when the database file does not exist yet, so an
-- existing database needs this script once, before the new binaries start:
--   1. Stop vzdv-site, vzdv-tasks and vzdv-bot.
--   2. Back up vzdv_data.sqlite together with its -wal and -shm files.
--   3. Copy this file to the server and run it with the sqlite3 CLI
--      (3.37 or newer, for STRICT tables), in /home/zdv/vzdv:
--        sqlite3 -bail vzdv_data.sqlite < 02-pre-release-to-ids.sql
--   4. Run ops/update.sh, which swaps in the new binaries and starts them.
--
-- It runs in one transaction: all of it is applied, or none of it.
-- Everything but the last statement can run again. A second run stops at the
-- ALTER ("duplicate column name: text_atis") and changes nothing.

BEGIN IMMEDIATE;

-- #20 (vATIS): one row per facility and ATIS type. Keep only the newest row of
-- each, so the unique index can be built. The site rebuilds these rows from
-- vATIS updates.
DELETE FROM atis WHERE id NOT IN (SELECT MAX(id) FROM atis GROUP BY facility, atis_type);
-- The site reads atis_type as one of: combined, departure, arrival.
DELETE FROM atis WHERE atis_type NOT IN ('combined', 'departure', 'arrival');
-- The vATIS upsert (ON CONFLICT (facility, atis_type)) needs this index.
CREATE UNIQUE INDEX IF NOT EXISTS atis_facility_type ON atis (facility, atis_type);

-- #44, #54 (NTML): the parsed vATCSCC #ntml posts. vzdv-bot writes them when
-- [discord] ntml_channel is set.
CREATE TABLE IF NOT EXISTS ntml_message (
    message_id TEXT PRIMARY KEY NOT NULL,
    source_message_id TEXT,
    content TEXT NOT NULL,
    posted_at TEXT NOT NULL,
    edited_at TEXT,
    deleted_at TEXT
) STRICT;
CREATE INDEX IF NOT EXISTS ntml_message_posted_at ON ntml_message (posted_at);

-- #20: the text ATIS. Last, because it is the one statement that cannot run
-- twice.
ALTER TABLE atis ADD COLUMN text_atis TEXT NOT NULL DEFAULT '';

COMMIT;
