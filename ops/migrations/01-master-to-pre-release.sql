-- vZDV schema migration 01: master -> pre-release.
-- Takes a database at master's schema to pre-release's CREATE_TABLES
-- (vzdv/src/sql.rs). pre-release adds one column over master:
-- resource.initials_since (#31).
--
-- CREATE_TABLES only runs when the database file does not exist yet, so an
-- existing database needs this script once, before the new binaries start:
--   1. Stop vzdv-site, vzdv-tasks and vzdv-bot.
--   2. Back up vzdv_data.sqlite together with its -wal and -shm files.
--   3. Copy this file to the server and run it with the sqlite3 CLI
--      (3.37 or newer, for STRICT tables), in /home/zdv/vzdv:
--        sqlite3 -bail vzdv_data.sqlite < 01-master-to-pre-release.sql
--   4. Run ops/update.sh, which swaps in the new binaries and starts them.
--
-- It runs in one transaction: all of it is applied, or none of it.
-- It cannot run twice: SQLite cannot skip a column that already exists, so a
-- second run stops at "duplicate column name: initials_since" and changes
-- nothing.

BEGIN IMMEDIATE;

-- #31: set when staff post a new version of a resource as not needing to be
-- read and initialed again. NULL (every existing row) means the current
-- version needs it.
ALTER TABLE resource ADD COLUMN initials_since TEXT;

COMMIT;
