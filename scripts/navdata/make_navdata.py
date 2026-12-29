#!/usr/bin/env python3
"""Make the site's navigation data from one 28-day cycle of the FAA's NASR subscription.

Writes three files, all from one cycle:
  - `navdata.json`: where fixes, navaids and airports are, and the points of
    airways, SIDs and STARs, in and around ZDV (`vzdv/src/routes/navdata.rs`);
  - `static/artcc_outlines.geojson`: the outlines of the five neighbouring centers;
  - `procedures.json`: the current SIDs and STARs, for the routes the site suggests
    (`procedures.py`).

It downloads the cycle's CSV archives (FIX, NAV, AWY, DP, STAR, ARB) from the FAA and
airports.csv from OurAirports into `scripts/navdata/downloads/<cycle>/`, which git
ignores, and keeps what is there already.

What navdata.json has. "The area" is the box around the sectors of
static/zdv.geojson, plus MARGIN_NM on each side.
  - `fixes`: the published fixes in the area (reporting points, waypoints, and
    points of the navigation reference system), by name: latitude, longitude.
  - `navaids`: the VORs, TACANs, DMEs and NDBs in the area that aren't shut down.
    Two can have one name, so each name has a list: latitude, longitude, type.
  - `other_points`: the other points that an airway or a procedure below passes,
    by name, each name with a list: the points of a procedure outside the area,
    those a rules file names there, and points the FAA publishes for another use
    (computer navigation fixes, military points).
  - `airports`: the airports of runways.json (they are the config's), those in the
    area with an ICAO code, and wherever they are, those a rule names as an arrival.
    By FAA code (DEN), else by ICAO code (MMML).
  - `airways`: the points of each airway in the area, in order. An airway that
    leaves the area and comes back, or has a gap, is several lists.
  - `departures` and `arrivals`: the SIDs and STARs that serve a config airport or
    that a rules file names, wherever they are, by name without the revision:
    `revision`, `airports` (those of the config), `bodies` (each different list of
    points, in the order they are flown) and `transitions` (by the fix a SID's
    ends or a STAR's starts at). A SID's body or a STAR's transition comes first.

It stops, and writes nothing, when an archive is of another cycle or lacks a file or
a column, when an airway or a procedure passes a point that isn't in the FAA's data,
when a rule names an arrival that isn't among the airports,
when `procedures.py` stops, or when navdata.json isn't under MAX_BYTES.

The output only depends on the input: keys are sorted, coordinates have four decimals
(about 11 m), and the files record the archives' sha256 instead of a timestamp.

Usage, from the repository root:
    python3 scripts/navdata/make_navdata.py [--cycle 2026-12-24]

Without `--cycle` it takes the cycle in force today. Read the summary it prints and
the diff, run `cargo t`, and commit the three files, not the downloads. Needs Python
3.10 or newer; standard library only.
"""

import argparse
import csv
import datetime
import json
import math
import pathlib
import re
import shutil
import sys
import urllib.request
import zipfile
from collections import defaultdict

import procedures
from procedures import DAYS, rows, sha256_of

ROOT = pathlib.Path(__file__).resolve().parents[2]
DOWNLOADS = pathlib.Path(__file__).resolve().parent / "downloads"

ARCHIVE_URL = "https://nfdc.faa.gov/webContent/28DaySub/extra/{day:02}_{month}_{year}_{group}_CSV.zip"
GROUPS = ["FIX", "NAV", "AWY", "DP", "STAR", "ARB"]
AIRPORTS_URL = "https://davidmegginson.github.io/ourairports-data/airports.csv"
SOURCE_NAME = "FAA NASR 28-day subscription"
A_CYCLE = datetime.date(2026, 12, 24)
MONTHS = "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec".split()

MARGIN_NM = 200
MAX_BYTES = 600_000
NEIGHBOURS = ["ZAB", "ZKC", "ZLA", "ZLC", "ZMP"]

# FIX_USE_CODE: waypoint, reporting point, navigation reference system
FIX_USES = {"WP", "RP", "NRS"}
NAVAID_TYPES = {"VOR", "VORTAC", "VOR/DME", "TACAN", "DME", "NDB", "NDB/DME"}


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--cycle", type=datetime.date.fromisoformat, help="the cycle's first day")
    first = parser.parse_args().cycle
    if first is None:
        today = datetime.datetime.now(datetime.timezone.utc).date()
        first = A_CYCLE + (today - A_CYCLE) // datetime.timedelta(days=DAYS) * datetime.timedelta(days=DAYS)
    if (first - A_CYCLE).days % DAYS:
        sys.exit(f"no cycle starts on {first}")

    archives, airports_csv = download(first)
    cycle = {"from": first.isoformat(), "to": (first + datetime.timedelta(days=DAYS - 1)).isoformat()}
    sums = {group: sha256_of(archives[group]) for group in GROUPS}
    nasr = Nasr(archives, first)
    named = procedures.document(archives["DP"], archives["STAR"], ROOT / "ids_routes", set(runways()))
    navdata = {
        "source": {
            "name": SOURCE_NAME,
            "url": procedures.SOURCE_URL,
            "archives_sha256": sums,
            "airports_url": AIRPORTS_URL,
            "airports_csv_sha256": sha256_of(airports_csv),
        },
        "cycle": cycle,
        **nasr.navdata(
            airports_csv, procedures.named_by_rules(ROOT / "ids_routes"), *places_of_rules(ROOT / "ids_routes")
        ),
    }
    outlines = {
        "type": "FeatureCollection",
        "source": {"name": SOURCE_NAME, "url": procedures.SOURCE_URL, "archives_sha256": sums},
        "cycle": cycle,
        "features": nasr.outlines(),
    }
    text = show_navdata(navdata)
    if len(text.encode()) >= MAX_BYTES:
        sys.exit(f"nothing written: navdata.json would have {len(text.encode())} bytes")
    write("navdata.json", text)
    write("static/artcc_outlines.geojson", show_lines(outlines, "features"))
    write("procedures.json", procedures.show(named) + "\n")
    print(f"{SOURCE_NAME}, {cycle['from']} to {cycle['to']}")
    sections = ["fixes", "navaids", "other_points", "airports", "airways", "departures", "arrivals"]
    print(", ".join(f"{len(navdata[section])} {section}" for section in sections))
    print(f"Named by the rules and not in the FAA's data: {', '.join(sorted(procedures.NOT_THERE))}")


def download(first):
    """The paths of the cycle's archives, by group, and of airports.csv."""
    directory = DOWNLOADS / first.isoformat()
    directory.mkdir(parents=True, exist_ok=True)

    def get(url):
        path = directory / url.rsplit("/", 1)[1]
        if not path.exists():
            print(f"Downloading {url}")
            part = path.with_name(path.name + ".part")
            request = urllib.request.Request(url, headers={"User-Agent": "make_navdata.py"})
            with urllib.request.urlopen(request, timeout=60) as answer, open(part, "wb") as file:
                shutil.copyfileobj(answer, file)
            if path.suffix == ".zip" and not zipfile.is_zipfile(part):
                sys.exit(f"no zip archive at {url}")
            part.rename(path)
        return path

    day = {"day": first.day, "month": MONTHS[first.month - 1], "year": first.year}
    archives = {group: get(ARCHIVE_URL.format(group=group, **day)) for group in GROUPS}
    return archives, get(AIRPORTS_URL)


def position(row):
    return [round(float(row["LAT_DECIMAL"]), 4), round(float(row["LONG_DECIMAL"]), 4)]


class Area:
    """The box around ZDV's sectors, with the margin."""

    def __init__(self):
        sectors = json.loads((ROOT / "static/zdv.geojson").read_text(encoding="utf-8"))
        rings = [ring for sector in sectors["features"] for ring in sector["geometry"]["coordinates"]]
        lons, lats = zip(*(point[:2] for ring in rings for point in ring))
        south, north, west, east = min(lats), max(lats), min(lons), max(lons)
        lat = MARGIN_NM / 60
        lon = lat / math.cos(math.radians((south + north) / 2))
        self.box = [round(side, 3) for side in (south - lat, north + lat, west - lon, east + lon)]

    def has(self, place):
        south, north, west, east = self.box
        return south <= place[0] <= north and west <= place[1] <= east


class Nasr:
    """The rows of the cycle's archives."""

    def __init__(self, archives, first):
        self.archives, self.date = archives, first.strftime("%Y/%m/%d")
        self.area = Area()
        where = ["LAT_DECIMAL", "LONG_DECIMAL"]
        # a fix's name is only unique in its ICAO region
        self.fixes = {
            (row["FIX_ID"], row["ICAO_REGION_CODE"]): (position(row), row["FIX_USE_CODE"].strip())
            for row in self.rows("FIX", "FIX_BASE", ["FIX_ID", "ICAO_REGION_CODE", "FIX_USE_CODE", *where])
        }
        self.navaids = defaultdict(list)
        for row in self.rows("NAV", "NAV_BASE", ["NAV_ID", "NAV_TYPE", "NAV_STATUS", "CITY", *where]):
            if row["NAV_TYPE"] in NAVAID_TYPES and row["NAV_STATUS"] != "SHUTDOWN":
                self.navaids[row["NAV_ID"]].append((position(row), row["NAV_TYPE"], row["CITY"]))

    def rows(self, group, name, columns):
        found = rows(self.archives[group], f"{name}.csv", ["EFF_DATE", *columns])
        dates = {row["EFF_DATE"] for row in found}
        if dates != {self.date}:
            sys.exit(f"{name} is not of the cycle {self.date}: {', '.join(sorted(dates))}")
        return found

    def place(self, name, region, kind, city=None):
        """Where a point of an airway or a procedure is."""
        if kind.strip() not in NAVAID_TYPES:
            found = [self.fixes[key][0] for key in [(name, region)] if key in self.fixes]
        else:
            found = [
                place
                for place, own_kind, own_city in self.navaids[name]
                if own_kind == kind and city in (None, own_city)
            ]
        if len(found) != 1:
            sys.exit(f"nothing written: {len(found)} places for the {kind.strip()} {name} {region} {city or ''}")
        return found[0]

    def navdata(self, airports_csv, named, points, arrivals_named):
        places = {}  # of every point an airway or a procedure below passes, or a rule names
        airways = self.airways(places)
        airports = self.airports(airports_csv, arrivals_named)
        config = set(runways())
        departures = self.charted("DP", "DP_COMPUTER_CODE", 0, config, named, places)
        arrivals = self.charted("STAR", "STAR_COMPUTER_CODE", -1, config, named, places)

        for (name, _), (place, use) in self.fixes.items():
            if name in points and use in FIX_USES:
                places.setdefault(name, []).append(place)
        for name in points & self.navaids.keys():
            places.setdefault(name, []).extend(place for place, _, _ in self.navaids[name])

        fixes, others = {}, defaultdict(list)
        for (name, _), (place, use) in sorted(self.fixes.items()):
            if use in FIX_USES and self.area.has(place):
                if name in fixes:
                    others[name].append(place)
                else:
                    fixes[name] = place
        navaids = defaultdict(list)
        for name, found in self.navaids.items():
            for place, kind, _ in found:
                if self.area.has(place):
                    navaids[name].append([*place, kind])
        for name, found in places.items():
            for place in found:
                known = [fixes.get(name), *(navaid[:2] for navaid in navaids.get(name, [])), *others.get(name, [])]
                if place not in known:
                    others[name].append(place)
        return {
            "area": {"box": self.area.box, "margin_nm": MARGIN_NM},
            "fixes": fixes,
            "navaids": {name: sorted(found) for name, found in navaids.items()},
            "other_points": {name: sorted(found) for name, found in others.items()},
            "airports": airports,
            "airways": airways,
            "departures": departures,
            "arrivals": arrivals,
        }

    def airways(self, places):
        columns = [
            "AWY_LOCATION", "AWY_ID", "POINT_SEQ", "FROM_POINT", "FROM_PT_TYPE", "NAV_CITY",
            "ICAO_REGION_CODE", "AWY_SEG_GAP_FLAG",
        ]
        points = defaultdict(dict)
        for row in self.rows("AWY", "AWY_SEG_ALT", columns):
            # not those of Alaska and Hawaii, which have their own J1 and V1
            if row["AWY_LOCATION"] == "C":
                points[row["AWY_ID"]][int(row["POINT_SEQ"])] = row
        airways = {}
        for name, by_order in points.items():
            parts = [[]]
            for _, row in sorted(by_order.items()):
                # a border crossing has neither a type nor a place in the data
                place = row["FROM_PT_TYPE"].strip() and self.place(
                    row["FROM_POINT"], row["ICAO_REGION_CODE"], row["FROM_PT_TYPE"], row["NAV_CITY"] or None
                )
                if place and self.area.has(place):
                    parts[-1].append(row["FROM_POINT"])
                    places.setdefault(row["FROM_POINT"], []).append(place)
                else:
                    parts.append([])
                if row["AWY_SEG_GAP_FLAG"] == "Y":
                    parts.append([])
            # a point on its own is no way
            if any(len(part) > 1 for part in parts):
                airways[name] = [part for part in parts if part]
        return airways

    def charted(self, group, code_column, side, config, named, places):
        """The SIDs (side 0 of `BAYLR6.BAYLR`) or STARs (side -1 of `GGAPP.CHOWW4`)."""
        base = self.rows(group, f"{group}_BASE", ["AMENDMENT_NO", code_column, "SERVED_ARPT"])
        columns = [code_column, *procedures.ROUTE_COLUMNS, "ICAO_REGION_CODE", "POINT_TYPE"]
        route_rows = self.rows(group, f"{group}_RTE", columns)
        parts = procedures.routes(route_rows, code_column)
        found, codes = {}, set()
        for row in procedures.without_namesakes(base, code_column, side, config):
            code = row[code_column].split(".")[side]
            airports = sorted(config.intersection(row["SERVED_ARPT"].split()))
            # one without a code can't be filed
            if not re.fullmatch("[A-Z]+[0-9]", code) or not (airports or code[:-1] in named):
                continue
            if code[:-1] in found:
                sys.exit(f"nothing written: two procedures {code[:-1]} in {group}")
            bodies, transitions = [], {}
            for (portion, _, _, transition), points in sorted(parts.get(row[code_column], {}).items()):
                if portion == "TRANSITION":
                    # the other side of BAYLR6.TEHRU, GGAPP.CHOWW4
                    transitions[transition.split(".")[-1 - side]] = points
                elif points not in bodies:
                    bodies.append(points)
            found[code[:-1]] = {
                "revision": procedures.revision(row, code[:-1], code),
                "airports": airports,
                "bodies": bodies,
                "transitions": transitions,
            }
            codes.add(row[code_column])
        for row in route_rows:
            if row[code_column] in codes:
                place = self.place(row["POINT"], row["ICAO_REGION_CODE"], row["POINT_TYPE"])
                places.setdefault(row["POINT"], []).append(place)
        return found

    def airports(self, airports_csv, named):
        with open(airports_csv, newline="", encoding="utf-8") as file:
            known = {row["ident"]: row for row in csv.DictReader(file)}
        found = {}
        for row in known.values():
            # some towered airports have no ICAO code there
            code = row["icao_code"] or (row["ident"] if row["ident"] in named else "")
            place = [round(float(row[f"{axis}_deg"]), 4) for axis in ("latitude", "longitude")]
            if code and row["type"] != "closed" and (self.area.has(place) or code in named):
                found[code[1:] if code[0] == "K" else code] = place
                named = named - {code}
        for code, ident in runways().items():
            if ident not in known:
                sys.exit(f"nothing written: no airport {ident} in {airports_csv}")
            found[code] = [round(float(known[ident][f"{axis}_deg"]), 4) for axis in ("latitude", "longitude")]
        missing = sorted(code for code in named if code.removeprefix("K") not in found)
        if missing:
            sys.exit(f"nothing written: a rule names {', '.join(missing)}, not in {airports_csv}")
        return found

    def outlines(self):
        """The neighbours' outlines for the high sectors, as GeoJSON."""
        columns = ["LOCATION_ID", "ALTITUDE", "TYPE", "POINT_SEQ", "LAT_DECIMAL", "LONG_DECIMAL"]
        points = defaultdict(dict)
        for row in self.rows("ARB", "ARB_SEG", columns):
            if row["ALTITUDE"] == "HIGH" and row["TYPE"] == "ARTCC":
                points[row["LOCATION_ID"]][int(row["POINT_SEQ"])] = position(row)[::-1]
        features = []
        for center in NEIGHBOURS:
            ring = [point for _, point in sorted(points[center].items())]
            if len(ring) < 3:
                sys.exit(f"nothing written: no outline of {center}")
            if ring[0] != ring[-1]:
                ring.append(ring[0])
            # counterclockwise, as GeoJSON asks of an outer ring
            if sum((b[0] - a[0]) * (b[1] + a[1]) for a, b in zip(ring, ring[1:])) > 0:
                ring.reverse()
            geometry = {"type": "Polygon", "coordinates": [ring]}
            features.append({"type": "Feature", "properties": {"id": center}, "geometry": geometry})
        return features


def places_of_rules(directory):
    """The names in the routes of the rules files, airways and procedures among them,
    and the airports their rules name as an arrival."""
    points, airports = set(), set()
    for path in sorted(directory.glob("*.json")):
        for rule in json.loads(path.read_text(encoding="utf-8"))["rules"]:
            route = rule.get("requires", {}).get("route", {})
            lists = [*route.get("one_of", []), *rule.get("fallback", []), rule.get("suggest", [])]
            # a reference, an object, has names of ids.json or of `procedures`
            points.update(name for names in lists if isinstance(names, list) for name in names)
            arrivals = rule["applies"].get("arrival", [])
            airports.update(code for code in arrivals if isinstance(code, str))
    return points, airports


def runways():
    """The config's airports: {code: OurAirports ident}."""
    data = json.loads((ROOT / "runways.json").read_text(encoding="utf-8"))
    return {code: airport["ident"] for code, airport in data["airports"].items()}


def compact(value):
    return json.dumps(value, sort_keys=True, ensure_ascii=False, separators=(",", ":"))


def show_navdata(document):
    """The sections in the order of the docstring, one entry on a line."""
    parts = []
    for key, value in document.items():
        if key in ("source", "cycle", "area"):
            parts.append(f'"{key}":{compact(value)}')
        else:
            entries = ",\n".join(f"{compact(name)}:{compact(value[name])}" for name in sorted(value))
            parts.append(f'"{key}":{{\n{entries}\n}}')
    return "{\n" + ",\n".join(parts) + "\n}\n"


def show_lines(document, lists):
    """One line for each key, and for each entry of the key `lists`."""
    parts = []
    for key, value in document.items():
        text = "[\n" + ",\n".join(map(compact, value)) + "\n]" if key == lists else compact(value)
        parts.append(f'"{key}":{text}')
    return "{\n" + ",\n".join(parts) + "\n}\n"


def write(name, text):
    (ROOT / name).write_text(text, encoding="utf-8", newline="\n")
    print(f"Wrote {name}, {len(text.encode())} bytes")


if __name__ == "__main__":
    main()
