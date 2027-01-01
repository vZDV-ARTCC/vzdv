# syntax=docker/dockerfile:1

# For CI, where every run is a new machine: carries the caches of ../Dockerfile's cargo
# build from one run to the next, as a tar file that GitHub keeps.

FROM debian:trixie-slim AS pack
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/build/target \
    tar -cf /cargo.tar --format=posix -C / usr/local/cargo/registry build/target

FROM scratch AS save
COPY --from=pack /cargo.tar /

FROM debian:trixie-slim AS load
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/build/target \
    --mount=type=bind,target=/saved \
    tar -xf /saved/cargo.tar -C /
