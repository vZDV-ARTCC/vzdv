# vzdv

![lang](https://img.shields.io/badge/lang-rust-orange)
![licensing](https://img.shields.io/badge/license-MIT_or_Apache_2.0-blue)
![status](https://img.shields.io/badge/project_status-production-green)
![CI](https://github.com/vzdv-artcc/vzdv/actions/workflows/pr-ci.yml/badge.svg)

New vZDV website.

This site is not affiliated with the Federal Aviation Administration, actual Denver ARTCC, or any real-world governing aviation body.
All content herein is solely for use on the [VATSIM network](https://vatsim.net/).

## Project goals

- Provide a website solution for the vZDV VATUSA ARTCC.
- Be both fast and lightweight.
- Be easy to use.
- Follow good software development practices.
- Be easy to develop, deploy, and run.

## Building

### Requirements

- Git
- A recent version of [Rust](https://www.rust-lang.org/tools/install)

### Steps

```sh
git clone https://github.com/vzdv-artcc/vzdv
cd vzdv
cargo build
```

This app follows all [Clippy](https://doc.rust-lang.org/clippy/) lints on _Nightly Rust_. You can use either both a stable and nightly toolchain, or just a nightly (probably; I use the dual setup). If using both, execute clippy with `cargo +nightly clippy`. You do not need this for _running_ the app, just developing on it.

## Running

This project contains multiple binaries. From the project root, you can run `cargo run --bin vzdv-site` to start the site. If you build and export the binaries (`cargo b --release`, ...), just execute the correct binary.

You'll need to create a configuration file. An empty layout example is supplied [here](./vzdv.sample.toml). You can put this file anywhere on the system and point to it with the `--config <path>` flag; if the file is in the same directory as the binary and named "vzdv.toml", you do not need to supply the flag.

Additional CLI parameters can be found by running each binary with the `--help` flag.

## IDS runway data

`runways.json` at the project root lists the runways of every airport in `vzdv.example.toml`'s `[airports] all`, with a true heading for each runway end; airports without runway data are listed in its `missing`. `vzdv/src/runways.rs` reads it to estimate the runway in use from the METAR wind.

It is made from [OurAirports](https://ourairports.com/data/) data, which is in the public domain, by `scripts/runways/make_runways.py` (Python 3.11 or newer, standard library only). The script's docstring explains how airports are matched and where each heading comes from. To refresh it, from the project root:

```sh
mkdir -p /tmp/ourairports
curl -fsSL -o /tmp/ourairports/airports.csv https://davidmegginson.github.io/ourairports-data/airports.csv
curl -fsSL -o /tmp/ourairports/runways.csv https://davidmegginson.github.io/ourairports-data/runways.csv
python3 scripts/runways/make_runways.py --airports-csv /tmp/ourairports/airports.csv --runways-csv /tmp/ourairports/runways.csv
```

Read the coverage summary it prints and the diff, then commit `runways.json` (not the CSVs). Run it again after changing `[airports] all`: a test checks that every airport there is in the file.

`vzdv-site` reads it once at start-up, from `runways.json` in its working directory, or from the path given with `--runways <path>`; deploy it next to `ids.json`. If it can't be read, the site logs an error and still starts, and the IDS shows "No runway data" for every airport without an IDS procedure.

The IDS lists an airport without an IDS procedure while a flight plan or prefile in the VATSIM data feed departs from or arrives at it (an alternate doesn't count), and for `[ids] traffic_linger_minutes` (30 when left out) after the last one.

## Deploying

This app makes few assertions about how it should be ran. You can run it directly, run triggered by a systemd unit file, run in a Docker container, etc. You _will_ need to have this app behind some sort of reverse proxy that provides HTTPS, like [Caddy](https://caddyserver.com/), as handling TLS termination is not something that this app does or will handle.

## License

Licensed under either of

- Apache License, Version 2.0, ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

Loading indicator from [SamHerbert/SVG-Loaders](https://github.com/SamHerbert/SVG-Loaders). Geo boundary data from [vatspy-data-project](https://github.com/vatsimnetwork/vatspy-data-project). Runway data from [OurAirports](https://ourairports.com/data/) (public domain). HTML table sorting JS from [kryogenix.org](https://www.kryogenix.org/code/browser/sorttable). See 'Cargo.toml' files for a list of used Rust libraries.

## Contributing

This repo is happily FOSS, but any contributions will need to fall in line with my vision of how the site looks and works.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
