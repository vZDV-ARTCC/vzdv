#!/bin/sh
# The backup container: a copy of the database to BACKUP_TARGET (an rclone path), when
# it starts and then every hour, on the hour. `backup once` makes one and exits.
#
# The copy is SQLite's online backup, which is safe while the site, the bot and the
# tasks write; a plain copy of the file is not. The last one stays in /backup.
set -eu

export RCLONE_CONFIG=/config/rclone.conf
database=/data/vzdv_data.sqlite
copy=/backup/vzdv_data.sqlite

log() {
	echo "[$(date -u +%FT%TZ)] $*"
}

backup() {
	# The read transaction keeps one state of the database for the whole copy, so that a
	# write in the middle doesn't start it over. `mode=rw`: never create the database.
	sqlite3 -bail "file:$database?mode=rw" ".timeout 10000" "BEGIN" \
		"SELECT count(*) FROM sqlite_schema" ".backup $copy" "COMMIT" >/dev/null &&
		[ "$(sqlite3 "$copy" 'PRAGMA integrity_check')" = ok ] &&
		rclone copyto --ignore-times "$copy" "$BACKUP_TARGET" &&
		log "Backed up $(stat -c %s "$copy") bytes to $BACKUP_TARGET" &&
		touch /tmp/last-backup
}

if [ "${1:-}" = once ]; then
	backup
	exit
fi
while :; do
	backup || log "BACKUP FAILED"
	sleep $((3600 - $(date +%s) % 3600))
done
