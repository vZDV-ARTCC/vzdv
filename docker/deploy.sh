#!/usr/bin/env bash
# Runs vZDV on the droplet with Docker Compose, from this machine, over SSH.
#
#   docker/deploy.sh images     build the images here
#   docker/deploy.sh deploy     build, send and start them; if they don't start, go back
#   docker/deploy.sh rollback   go back to the images from before the last deploy
#
# The images are built here and sent through SSH, as the droplet is too small for a Rust
# build and this needs no registry. On the droplet each has up to three tags:
# `current` (what compose.yaml runs), `good` (the last that started), `rollback` (the
# good one before it).
set -euo pipefail
cd "$(dirname "$0")/.."

host=${VZDV_HOST:-ssh://zdv-droplet-1}
images=(vzdv vzdv-proxy vzdv-backup)
label=org.zdvartcc.vzdv

remote() {
	docker --host "$host" "$@"
}

say() {
	printf '\n== %s\n' "$*"
}

# Refuses to build when Docker here means another machine's, such as the droplet's.
build() {
	local revision endpoint
	endpoint=$(docker context inspect -f '{{.Endpoints.docker.Host}}')
	case $endpoint in
	unix://* | npipe://*) ;;
	*)
		echo "This would build on $endpoint: unset DOCKER_HOST, or \`docker context use default\`" >&2
		exit 1
		;;
	esac
	revision=$(git describe --always --dirty --abbrev=12 --exclude '*')
	say "Building $revision"
	docker build --platform linux/amd64 --label "$label" \
		--label "org.opencontainers.image.revision=$revision" --target app -t vzdv:new .
	docker build --platform linux/amd64 --label "$label" --target proxy -t vzdv-proxy:new .
	docker build --platform linux/amd64 --label "$label" --target backup -t vzdv-backup:new .
}

# Give every image on the droplet that has the tag $1 the tag $2 too.
retag() {
	local image
	for image in "${images[@]}"; do
		if remote image inspect "$image:$1" >/dev/null 2>&1; then
			remote tag "$image:$1" "$image:$2"
		fi
	done
}

# Send the images that are not the droplet's `current` ones already. Compared by content:
# an image's ID also depends on how each Docker stores its images.
send() {
	local image missing=()
	local content='{{.RootFS.Layers}} {{.Config.Env}} {{.Config.Entrypoint}} {{.Config.Cmd}} {{.Config.Labels}}'
	for image in "${images[@]}"; do
		if [ "$(docker image inspect -f "$content" "$image:new")" = "$(remote image inspect -f "$content" "$image:current" 2>/dev/null)" ]; then
			remote tag "$image:current" "$image:new"
		else
			missing+=("$image:new")
		fi
	done
	if ((${#missing[@]})); then
		say "Sending ${missing[*]}"
		docker save "${missing[@]}" | gzip -1 | remote load
	fi
}

# The mounts, seen by the new site image as its own user, before anything is stopped.
check_mounts() {
	remote compose run --rm --no-deps -T site sh -eu <<-'EOF'
		fail() { echo "NOT DEPLOYED: $*" >&2; exit 1; }
		test -s /data/vzdv_data.sqlite || fail "data/ on the droplet has no vzdv_data.sqlite"
		test -r /config/vzdv.toml || fail "config/vzdv.toml is not readable by uid $(id -u)"
		for path in /data /data/* /logs /logs/* /app/assets; do
			test ! -e "$path" || test -w "$path" || fail "$path is not writable by uid $(id -u)"
		done
		case $(stat -f -c %T /data) in
			nfs* | cifs | smb* | fuse* | v9fs | ceph | afs | gpfs | lustre)
				fail "data/ is on a network filesystem, which SQLite's WAL mode can't use" ;;
		esac
	EOF
}

# Start what `current` names, and wait until it runs. The site goes first and alone, as
# Compose starts nothing until everything it replaces has stopped, and the tasks may take
# a while. The backup isn't waited for: a deploy shouldn't depend on the bucket.
start() {
	remote compose up -d --no-build --wait --wait-timeout 60 site &&
		remote compose up -d --no-build --wait --wait-timeout 90 bot tasks proxy &&
		remote compose up -d --no-build backup
}

deploy() {
	build
	send
	retag new current
	say "Checking the droplet's directories"
	if ! check_mounts; then
		retag good current
		exit 1
	fi
	say "Starting"
	if ! start; then
		say "IT DID NOT START"
		remote compose ps -a
		remote compose logs --tail 20
		if ! remote image inspect vzdv:good >/dev/null 2>&1; then
			echo "There is no earlier image to go back to." >&2
			exit 1
		fi
		say "Going back to the last images that did"
		retag good current
		start
		exit 1
	fi
	retag good rollback
	retag current good
	# only this project's images that no tag names any more
	remote image prune -f --filter "label=$label" >/dev/null
	docker image prune -f --filter "label=$label" >/dev/null
	say "Deployed"
	remote compose ps
}

rollback() {
	local from=rollback
	# a deploy that was cut off left `current` on images that never got to be good
	if [ "$(remote image inspect -f '{{.Id}}' vzdv:current)" != "$(remote image inspect -f '{{.Id}}' vzdv:good)" ]; then
		from=good
	fi
	remote image inspect "vzdv:$from" >/dev/null
	say "Going back to $(remote image inspect -f '{{index .Config.Labels "org.opencontainers.image.revision"}}' "vzdv:$from")"
	retag "$from" current
	start
	retag current good
	remote compose ps
}

case ${1:-} in
images) build ;;
deploy) deploy ;;
rollback) rollback ;;
*)
	echo "usage: $0 images|deploy|rollback" >&2
	exit 2
	;;
esac
