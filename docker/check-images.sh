#!/usr/bin/env bash
# Checks the images `docker/deploy.sh images` built, on this machine: what is in them,
# and that the site starts, answers and stops. CI runs it on every pull request.
set -euo pipefail
cd "$(dirname "$0")/.."

fail() {
	echo "FAILED: $*" >&2
	exit 1
}

# the binaries find their libraries
for binary in vzdv-site vzdv-bot vzdv-tasks; do
	docker run --rm --network none vzdv:new "$binary" --version
done

# no config, database, upload or log in any image
for image in vzdv vzdv-proxy vzdv-backup; do
	found=$(docker run --rm --network none --user 0 --entrypoint find "$image:new" / -xdev -type f \
		\( -name 'vzdv*.toml' -o -name '*.sqlite*' -o -name 'rclone.conf' -o -name 'vzdv_*.log' -o -path '/app/assets/*' \))
	[ -z "$found" ] || fail "$image has $found"
done

# the site, as compose.yaml runs it, on a new database
VZDV_DIR=$(mktemp -d)
VZDV_TAG=new VZDV_UID=$(id -u) VZDV_GID=$(id -g)
export VZDV_DIR VZDV_TAG VZDV_UID VZDV_GID VZDV_PORT=0 COMPOSE_PROJECT_NAME=vzdv-check
mkdir "$VZDV_DIR"/{config,data,logs,assets}
sed 's|^file = .*|file = "/data/vzdv_data.sqlite"|' vzdv.empty.toml >"$VZDV_DIR/config/vzdv.toml"
trap 'docker compose down --timeout 5' EXIT
docker compose up -d --no-build --wait --wait-timeout 60 site || {
	docker compose logs
	fail "the site did not start"
}
address=$(docker compose port site 3000)
status() {
	curl -s -o /dev/null -w '%{http_code}' "http://$address$1"
}
[ "$(status /)" = 200 ] || fail "the home page"
[ "$(status /static/index.css)" = 200 ] || fail "a static file"
[ "$(status /auth/dev)" = 404 ] || fail "dev login is in the image"

docker compose stop site
[ "$(docker compose ps -a --format '{{.ExitCode}}' site)" = 0 ] || fail "the site did not stop by itself"
[ ! -e "$VZDV_DIR/data/vzdv_data.sqlite-wal" ] || fail "the site did not close its database"
echo "The images are good."
