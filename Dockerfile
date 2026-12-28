# syntax=docker/dockerfile:1

# The images of compose.yaml, one per target: app (site, bot and tasks), proxy, backup.
# `just images` builds them; never on the droplet, which is too small for a Rust build.

FROM rust:1.94.0-slim-trixie AS build
RUN --mount=type=tmpfs,target=/var/lib/apt/lists \
    apt-get update && apt-get install -y --no-install-recommends pkg-config libssl-dev
WORKDIR /build
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY vzdv ./vzdv
COPY vzdv-site ./vzdv-site
COPY vzdv-bot ./vzdv-bot
COPY vzdv-tasks ./vzdv-tasks
# the site's build puts these into its program
COPY aircraft_types.json navdata.json procedures.json ./
COPY ids_routes ./ids_routes
# the image's own toolchain, without the lint components rust-toolchain.toml adds
ENV RUSTUP_TOOLCHAIN=$RUST_VERSION
RUN grep -qx "channel = \"$RUST_VERSION\"" rust-toolchain.toml \
    || { echo "Dockerfile's Rust $RUST_VERSION is not rust-toolchain.toml's" >&2; exit 1; }
# The caches keep the compiled dependencies for the next build on the same machine. Every
# checkout there shares them, and Cargo goes by file dates: without new dates, a build from
# an older checkout would find the other one's programs up to date, and ship those.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/build/target,sharing=locked \
    find . -path ./target -prune -o -type f -exec touch {} + \
    && cargo build --release --locked --features vzdv-site/bundled \
    && install -Dt /out target/release/vzdv-site target/release/vzdv-bot target/release/vzdv-tasks


FROM debian:trixie-slim AS app
RUN --mount=type=tmpfs,target=/var/lib/apt/lists \
    apt-get update && apt-get install -y --no-install-recommends ca-certificates curl
# the programs read these from the working directory
WORKDIR /app
COPY splits.json ids.json ids_documents.json runways.json ./
COPY static ./static
COPY --from=build /out/ /usr/local/bin/
ENV VZDV_LOG_DIR=/logs
USER 1000:1000


FROM caddy:2.11.2-alpine AS proxy
COPY docker/Caddyfile /etc/caddy/Caddyfile
COPY static/index.html /srv/maintenance/index.html
RUN caddy validate --config /etc/caddy/Caddyfile


FROM alpine:3.23 AS backup
RUN apk add --no-cache rclone sqlite tini
COPY --chmod=755 docker/backup.sh /usr/local/bin/backup
USER 1000:1000
ENTRYPOINT ["tini", "--", "backup"]
