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

### Dev login

For local development, the site can sign you in as any controller in its database, or as a new test controller you create, without the VATSIM OAuth flow. It's an authentication bypass, so it takes two steps to turn on:

1. Build the site with the `dev-login` feature: `cargo run -p vzdv-site --features dev-login -- --host 127.0.0.1`
2. Add this to the config file:

   ```toml
   [dev_login]
   enabled = true
   ```

Then open `/auth/dev` (the navbar's "Log in" link goes there). Sign out with "Log out" as usual. The site logs a warning at start, and every page shows a red banner, while dev login is on. A build with the feature but without the config key, or a config with the key but a build without the feature, has no dev login.

**Never turn this on in production.** Anyone who can reach the site can sign in as any controller. An optimized or release build with the `dev-login` feature refuses to compile, which is why `just build-release` builds with `--features vzdv-site/bundled` rather than `--all-features`. The site listens on `0.0.0.0` by default, so pass `--host 127.0.0.1` to keep a dev login site on your own machine. Use a scratch database with made-up test controllers, not a copy of the live one.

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

`vzdv-site` reads it once at start-up, from `runways.json` in its working directory, or from the path given with `--runways <path>`; the Docker image has it next to `ids.json`. If it can't be read, the site logs an error and still starts, and the IDS shows "No runway data" for every airport without an IDS procedure.

`ids_documents.json` at the project root lists, for each airport in `ids.json` (and any other config airport with an IDS page, like KRCA), the titles of its SOPs and LOAs as the resources page names them, without their order number (`BJC ATCT` for `BJC ATCT - 7110.10A`); its reserved key `ZDV`, not an airport, lists ZDV's LOAs with the neighbouring centers, which apply to every airport. Each airport's IDS page lists its own matching resources and then those, and the "SOPs and LOAs" button beside the IDS table's filters lists the external LOAs once and every airport's own. `vzdv-site` reads it at start-up from the directory of `ids.json` (where the Docker image has it); without it the site logs a warning, starts, and the IDS lists none.

`ids_routes/` at the project root holds the rules the IDS checks filed routes against, one JSON file per document (an SOP, an LOA, or a statement of the owner). A rule says in our own words what the document asks, and in which section and on which page; no text of a document goes into the files. A rule is confirmed by the owner's merge of its pull request. The module docs of `vzdv/src/routes/rules.rs` describe the format, and `cargo t` checks the files, naming the file and the rule of each fault. `vzdv/src/routes/check.rs` describes how a flight plan is checked against them and what a verdict says. `vzdv-site` loads the rules at start-up, leaves out what is faulty, and logs each problem and one line with the number of files, rules and drafts and the rules' version.

The route validation page (`/ids/routes`, opened with the button beside the filters of the IDS table, or from the flight plans of an airport's IDS page) lists the flight plans of the IDS lists, one line each, with what the rules say: Invalid (a required rule is broken), Warning (an advised one), Preferred route (ZDV prefers another), "Checked against N rules" (none of those is broken; other rules may still apply), "Could not validate" with the reason, or VFR, which is not checked. A flight that breaks a rule gets one route to file instead, with what differs from the filed one in green and a button that copies it, or what its rules accept where no single route follows from them. A route of more than 10 names (`DCT` is none) is shown as the parts it is about with 5 names around each, and "…" for the rest: a suggested route around what differs, a filed one around what is marked, where the whole route is the cell's tooltip. The button copies the whole suggested route. A new SID in it is always followed by the fix where it ends or by one of its transitions; where the FAA's data gives no single one, the page names the transitions to choose from. Where a flight must leave an area over one of its departure gates, or a rule names the ways it can go instead of a broken one (`fallback`), the suggested route takes the one that makes it the shortest. A route is only suggested if the check finds nothing against it, but apart from those the check doesn't know where fixes are: look at a suggestion for a detour before you use it (`vzdv/src/routes/suggest.rs`). The last column names each broken rule's document and section and links to its page; a preferred route is in no document. The page opens at all flight plans, those with a finding first, and has a tab with only those and one with those that could not be validated. It lists the flights of the airports chosen in those filters, a choice both share in that browser, or, opened from an airport's IDS page, that airport's flights. "Check a route" there checks a route someone types; the site keeps it nowhere, neither in the database nor in the log. A finding that is wrong comes from a rule that is wrong: correct the rule in `ids_routes/`.

The flight plan lists of the IDS (under "Show all flight plans" and on an airport's page) mark a route that is Invalid or not the preferred one: that word before the route, and the names it is about boxed and underlined in it. They mark nothing else, neither a Warning nor "Could not validate". The word opens the flight's card, as the callsign does. In every card "Route check" says what the check found: what is wrong in a few words, the route to file instead (a long one in part, as on the route validation page) with a button that copies it, and the document with section and page, or why the flight could not be validated; a link opens the route validation page at that flight. The button and the link to that page carry the number of Invalid routes among the flight plans the list shows at that moment, so after its switches and without the hidden ones. `/ids/data` and an airport's data have the same in `checks`, by the flight plan's key.

A mark in those lists has a tooltip: the suggested route, with what differs from the filed one in green and a button that copies the whole route, and the document with section and page; or, where there is no suggested route, what is wrong and the document. It opens when the pointer rests on the word or on a marked name, when the keyboard's focus comes to the word, and at a tap on either. So on a touch screen a tap on the word doesn't open the card; the callsign does. It stays open while the pointer is on it, and Escape closes it (`setUpPlanTip` in `static/ids_page.js`).

`aircraft_types.json` at the project root gives the engine class (jet, turboprop or piston) of each aircraft type, for the rules that depend on it. Aircraft types: FAA Aircraft Characteristics Database, October 2024. It is made from the [FAA's spreadsheet](https://www.faa.gov/airports/engineering/aircraft_char_database) by `scripts/aircraft_types/make_aircraft_types.py`, whose docstring says how to refresh it; commit the JSON, not the spreadsheet. A rule about engines isn't applied to a type that isn't in the list, and the verdict says so.

`procedures.json` at the project root gives the current revision, the transitions and the airports of KDEN's SIDs and of the other SIDs the rules name, and the current revision and the transitions of the STARs they name, for the routes the page suggests. When its cycle of 28 days has ended, the page says that the numbers may be old. A SID or STAR without a number is suggested as `NAME#`, with no button to copy the route. A SID whose transitions are not known is only suggested where a rule gives the whole route.

`navdata.json` at the project root says where fixes, navaids and airports are, and which points airways, SIDs and STARs pass, in ZDV and 200 nm around it (and farther away, what the rules name: the points of their procedures and routes, and their arrivals), for drawing a route on a map and for choosing between the ways a suggested route can go. Whether a route is valid never depends on it, and no address of the site serves the file; `vzdv/src/routes/navdata.rs` looks names up in it. `static/artcc_outlines.geojson` has the outlines of the five neighbouring centers.

`scripts/navdata/make_navdata.py` makes these three files, from one cycle of the FAA's data, in one command (Python 3.10 or newer, standard library only):

```sh
python3 scripts/navdata/make_navdata.py
```

It downloads the archives of the cycle in force into `scripts/navdata/downloads/`, which git ignores. Its docstring says what the files have. Run it again for each new cycle, after a rules file names a new SID, STAR, fix or arrival, and after changing `[airports] all` (after `make_runways.py`, whose `runways.json` it reads); read the diff, run `cargo t`, and commit the three files with the cycle's date below. When the cycle has ended, everything still works and the site logs that the data is out of date.

- Navigation data: FAA National Airspace System Resources, [28-day subscription](https://www.faa.gov/air_traffic/flight_info/aeronav/aero_data/NASR_Subscription/), cycle 2026-12-24. Not for real-world navigation. It is a work of the United States government, not subject to copyright in the United States (17 U.S.C. 105).
- Airport positions: [OurAirports](https://ourairports.com/data/), in the public domain.

A release (`just build-release`, the feature `bundled`) has `ids_routes/`, `aircraft_types.json`, `procedures.json` and `navdata.json` built in, so none of them is deployed, and a change to them needs a new build. Any other build reads them from the directory of `ids.json`. Without them the site logs a warning and still starts: without the rules no route can be validated.

The IDS lists an airport without an IDS procedure while a flight plan or prefile in the VATSIM data feed departs from or arrives at it (an alternate doesn't count), and for `[ids] traffic_linger_minutes` (30 when left out) after the last one.

The IDS table shows, for every airport it lists, how many of those flight plans and prefiles depart from it and arrive at it, and the total of the two (as three columns on wide screens, and as three figures beside or under the airport on narrower ones); each airport's IDS page shows the same counts. While the feed can't be read they show as unknown ("?"), not 0. The table is sorted by the total, highest first, then by identifier; a column heading sorts by that column and a second click reverses it, until the page is reloaded. KDEN (the airports in `ALWAYS_LISTED` in `static/ids_page.js`) always stays at the top, whatever the sort, and with "Show only airports with flight plans" on it is listed even without a flight plan.

The flight plans behind those counts are listed too: at the bottom of each airport's IDS page, and under the IDS table in "Show all flight plans", closed until opened, with the flight plans of the airports the table shows after its filters, each once. Both have the columns Callsign, Type, Departure, Arrival, Altitude and Route. Type is the aircraft type and the FAA equipment suffix as filed (B738/L, B738 without a suffix, a dash for neither), here and on the route validation page. The altitude is the filed cruise altitude in hundreds of feet, three digits, however it was filed (350 for 35000 or FL350, 095 for 9500), as filed when it isn't one clear value (VFR/085, a block like 350B370), and a dash for none. On both lists each callsign is coloured by the plan's side (on the overview, at the airports the table shows): green departing and red arriving, the colours of the departing and arriving counts (a plan there and back is coloured as departing), and purple for a local flight, one whose departure and arrival are both among the ZDV airports in `[airports] all`, whatever the filters; its title and hidden text say which ("Local: departing"), and a small legend beside the switches names the colours. A local flight has no switch of its own: Departure and Arrival list it as any other. Both are in the order the flight plans were filed, oldest first, as near as the feed tells: the feed has no filing time for a flight plan, so a prefile goes by when it was filed or last changed (`last_updated`) and a connected pilot by when it logged on (`logon_time`). Ties go by callsign, and plans without a time go last, by callsign. Each list has two switches, Departure (on until changed) and Arrival (off until changed): a flight plan is listed when it departs from or arrives at an airport shown on a side that is switched on, so one from an airport back to it is listed by either. With both off the list says so. The choice is kept in that browser for both lists, and the counts don't change with it. Each flight plan has a hide button (an eye) that takes it out of both lists in that browser, and a third switch, "Show hidden flight plans" with their number (off on each load, disabled while none is hidden), lists them again, dimmed, each with Unhide. A plan is hidden by its callsign, departure and arrival, so a new flight plan under the same callsign is listed; its mark is forgotten a day after the plan was last seen in the feed (to the hour), and at most 200 are kept. Hiding doesn't change the counts in the table either. Both come from the same read of the feed as the counts, and are unknown while it can't be read. They show public VATSIM data only: nothing about the pilot beyond the callsign. On an airport's IDS page the list sits in a box with a handle under it: dragging the handle, or the arrow keys, Home and End while it has focus, sets the box's height from about three rows up to the whole list, and a double click on it goes back to the default (the whole list). The box is never taller than its list, and keeps its height as plans come and go. The height is kept in that browser, apart for each controller signed in there. The overview's list has no handle: it is at most 24rem tall (or the height a controller gave it with the handle it had before, until "Reset to default"), and once the overview is arranged as panels (below) it is as tall as the Flight plans panel lets it be.

The Columns menu beside the IDS filters hides and shows any column of the table but the airport's. The choice is kept in that browser, apart for each controller signed in there (it isn't an account setting), and "Show all" clears it.

## IDS panel layout

From 1200 px wide, "Arrange" at the end of the IDS overview's title makes the overview's panels (the weather warnings, KDEN's corridors and gates, the airport table with its filters, the flight plans, the Charts and Weather lookups, and NTML) a grid of 24 columns: each panel moves and resizes by mouse, keyboard and touch (a panel widened into the ones beside it narrows them to their smallest widths before it pushes one below), can be pinned to the left, right, top or bottom edge of the page, and (all but the airport table) removed and brought back from the Layout menu, and the details of up to four airports of `ids.json` can be added as panels of their own. A layout saved before the weather warnings were a panel shows them at the top, the rest of the arrangement as it was under them. "Done" saves the arrangement and locks the page; "Reset to default" gives the page back as it is without one. Narrower than 1200 px, or with nothing saved, the overview is the page as before and its grid library is never loaded. The Layout menu also offers the facility's layouts, from `vzdv-site/src/endpoints/ids_layout_presets.json` (built into the binary), and up to 10 named layouts of the controller's own.

A controller's layout is kept in that browser and in their account, in the `ids_layout` table (`PUT` and `DELETE /ids/layout`), so it follows them to any device. `CREATE_TABLES` makes that table only in a new database: an existing one needs its `CREATE TABLE ids_layout` statement from `vzdv/src/sql.rs` run once by hand. The airport panels' details come with the overview's one poll (`/ids/data?airports=KASE,KEGE`), with no request and no database read of their own.

The grid library, [gridstack](https://gridstackjs.com/) 14.1.1 (MIT), is kept in `static/vendor/` with its licence and checksums (`static/vendor/README.md` says where it came from and how to check it), and is in the Docker image with the rest of `static/`.

## IDS vATIS updates

The IDS shows each airport's ATIS (its letter and text, and the flow its preset names) from the updates vATIS sends to `POST /ids/vatis/submit`. vATIS signs each update with a short-lived token, and `[ids] vatis_jwt` in the config file sets what the site does with it:

- `"enforce"`, the default, also when the key or the `[ids]` table is left out: an update without a valid token gets 401 and changes nothing, and that includes the update vATIS sends when an ATIS disconnects (no letter and no preset), which clears it. Updates with a valid token are accepted as in the other modes.
- `"log"`: the token is checked and a failed check is logged, but the update is accepted.
- `"off"`: the token isn't checked.

`"log"` and `"off"` accept updates from anyone who can reach the site, so use them only for local development, for example to send test updates without a token. Any other value is a config error, and the programs that read the file don't start.

In `"enforce"` and `"log"` the site fetches vATIS's public keys from `hub.vatis.app` at start-up and every 6 hours. While it has none, every update gets 401 in `"enforce"`; it tries again at most every 5 minutes. A token is still accepted up to 120 seconds before or after its validity times, for a controller's clock that is off.

## IDS weather warnings

The IDS overview lists the weather warnings in and near ZDV in its first panel, "Weather warnings": each one's kind and hazard, altitude band and end, whether it is only near ZDV, and, when a controller opens it, its text as issued. They are the ones in effect in the real world, and the page doesn't say so: one in effect there counts in the sim too. A warning a browser has not shown before is marked "new" for 10 minutes; that browser keeps, for each controller, when it first showed each warning (identifiers only). An airport's page doesn't show them.

`/ids/data`, the IDS overview's data, has a `weather_warnings` field: the SIGMETs, convective SIGMETs and center weather advisories (CWAs) of the [Aviation Weather Center](https://aviationweather.gov/data/api/) whose area lies inside ZDV, touches it, or comes within `[ids] weather_warnings_within_nm` nautical miles of it (in `vzdv.toml`; 20 when left out), at any altitude. The distance is the shortest great-circle distance between the warning's area and ZDV's boundary (the one in `vzdv-site/src/flights.rs`), 0 when they overlap; a warning counts at that many nautical miles or less (20.0 by default), and says whether it touches ZDV (`"zdv": "touches"`) or is only near it (`"near"`).

`vzdv-site` reads the AWC's `airsigmet?format=json` and `cwa?format=json` in the background, when it starts and every 5 minutes, with 10 seconds for each answer; a page request never reads them. The AWC allows at most 100 requests a minute and asks for a custom user agent and requests limited in scope and frequency (https://aviationweather.gov/data/api/); the site makes 2 requests every 5 minutes, none for a page request, and after a 429 or any other error it tries again only at the next 5-minute read. Each warning has its `kind` (`convective_sigmet`, `sigmet` or `cwa`), its `id` (a SIGMET's series, like `WHISKEY 22` or `3C`; a CWA's center and number, like `ZLC CWA 103`), its `hazard` (the AWC's code, like `TURB`), a CWA's `qualifier` and `center`, when it was `issued`, `starts` and `ends`, its altitude band in feet (`low_ft` and `high_ft`, either may be null; a value from 1 to 999 in the source is read as hundreds of feet), its `raw_text`, and the panel's words for it: `title` ("SIGMET · turbulence"; a hazard code without a word of its own is given as it is), `altitude`, `until`, and a `key` that names it. The page and `/ids/data` use the same words. They are listed convective SIGMETs first, then SIGMETs, then CWAs, and in each the newest issued first; one that has ended is left out, one yet to start is listed. An item of an answer that is damaged or of an unknown shape is left out, with a warning in the log; an AIRMET is left out quietly. When nothing is in effect the AWC answers 204, which is a good read with no warnings.

`state` is `ok` when both endpoints' last reads were good; `stale` when one couldn't be read (an error, no answer in 10 seconds, or an answer that isn't JSON: each failed read is a warning in the log), and the list keeps what its last good read had, for up to 30 minutes; and `unavailable`, with an empty list, when neither endpoint has a good read from the last 30 minutes, as before the first read. `read_at` is the time of the oldest good read the list is built from, and `message` the panel's line about the list: that there is nothing for ZDV (only when `ok`), when a stale list was read, or that the warnings are unavailable; null when an `ok` list has warnings. For tests and demos, `vzdv-site --weather-warnings-source <URL>` reads the two endpoints under another URL than `https://aviationweather.gov/api/data`.

## Deploying

Production is Docker Compose on one small server, driven from a developer's machine over SSH:

```sh
just deploy                 # build the images here, send them, start them
just rollback               # back to the images from before the last deploy
just compose logs -f site   # any docker compose command on the server: ps, restart bot, ...
```

`just deploy` builds three images from the `Dockerfile`: `vzdv` (the site, the bot and the tasks, with `static/` and the JSON data files), `vzdv-proxy` (Caddy with `docker/Caddyfile`) and `vzdv-backup`. It sends the ones that changed through SSH, checks the server's directories, and runs `compose.yaml` there. If a service doesn't stay up, it puts the previous images back and says so. Nothing is ever built on the server, and no registry is involved. While the site restarts, Caddy holds requests for up to 10 seconds, then shows the maintenance page (`static/index.html`).

You need Docker with the Compose and Buildx plugins here, Docker on the server, and an SSH host named `zdv-droplet-1` whose user may use Docker there (`VZDV_HOST=ssh://user@host` for another).

On the server, everything that isn't in an image is under `/home/zdv/vzdv`, owned by uid and gid 1000, which the containers run as (the proxy's `caddy/` by root):

| Path | What |
|---|---|
| `config/vzdv.toml` | the config file, with `file = "/data/vzdv_data.sqlite"` under `[database]`; `just compose restart` after a change |
| `config/rclone.conf` | the backup's bucket credentials, as the [rclone](https://rclone.org/b2/) remote `b2` |
| `data/` | the database |
| `assets/` | uploaded files |
| `logs/` | the log files the admin logs page shows |
| `backup/` | the last backup |
| `caddy/` | the TLS certificates |

### The database

The site, the bot, the tasks and the backup share one SQLite database in WAL mode. To keep that safe:

- Mount the directory `data/`, never the database file alone: its `-wal` and `-shm` files belong to it.
- Keep `data/` on the server's own disk, never on NFS, SMB or another network filesystem.
- To copy it, use SQLite's backup (`just compose exec backup backup once`), never `cp` while something runs.
- In code, open it with `vzdv::db::load_db`, and start a transaction with `vzdv::db::begin_write`.

The backup container uploads a copy every hour, after an integrity check, and is `unhealthy` in `just compose ps` when the last good one is over two hours old. To restore: `just compose stop`, put the copy in `data/` as `vzdv_data.sqlite` (without the old `-wal` and `-shm` files), and `just compose start`.

### Without Docker

The binaries don't need it: `just build-release`, and run each with the config file, `static/` and the JSON files in its working directory. You _will_ need some sort of reverse proxy that provides HTTPS, like [Caddy](https://caddyserver.com/), as handling TLS termination is not something that this app does or will handle. `VZDV_LOG_DIR` sets the directory of the log files (the working directory without it).

## License

Licensed under either of

- Apache License, Version 2.0, ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

Loading indicator from [SamHerbert/SVG-Loaders](https://github.com/SamHerbert/SVG-Loaders). Geo boundary data from [vatspy-data-project](https://github.com/vatsimnetwork/vatspy-data-project). Runway data from [OurAirports](https://ourairports.com/data/) (public domain). SIGMETs and CWAs from the [Aviation Weather Center](https://aviationweather.gov/data/api/). HTML table sorting JS from [kryogenix.org](https://www.kryogenix.org/code/browser/sorttable). IDS panel grid JS from [gridstack.js](https://gridstackjs.com/) (MIT, kept in `static/vendor/`). See 'Cargo.toml' files for a list of used Rust libraries.

## Contributing

This repo is happily FOSS, but any contributions will need to fall in line with my vision of how the site looks and works.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
