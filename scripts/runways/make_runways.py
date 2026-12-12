#!/usr/bin/env python3
"""Make runways.json: the runways of every airport in the vZDV config.

Reads OurAirports' airports.csv and runways.csv (public domain,
https://ourairports.com/data/) and the `[airports] all` list of a vZDV config
file, and writes one JSON file with, for each config airport, the OurAirports
airport it matched and that airport's runways. Config airports without any
runway row are listed in `missing`.

A config code (the FAA identifier without the K, like "DEN" or "00C") matches
an OurAirports airport by its `local_code`, its `ident` (the code, or "K" and
the code) or its `gps_code` (the same two). When several airports match, US
airports come first, then an exact `local_code` match, then airports that
aren't closed; a tie after that is reported and goes to the lowest ident.

Each runway end gets a true heading, taken from the first of:
  1. the file's true heading for that end ("file");
  2. the other end's true heading from the file, plus 180 ("file");
  3. the great-circle initial bearing from this end's threshold to the other
     end's ("thresholds");
  4. the runway designator: its number times 10, any suffix letter (L, R, C,
     W, G) dropped, or a compass letter like "N" or "E" ("runway-number").
     This one is magnetic, and is deliberately not converted to true.
A file heading more than 30 degrees from what its end's designator implies is
a data error in OurAirports (a runway 35 at 304, say), not magnetic variation:
it is ignored in steps 1 and 2, and listed in the summary.

A runway's `kind` is "water" if its surface starts with "WAT" or an end's ident
is a number followed by "W" (like "18W"), "helipad" if an end's ident is "H"
optionally followed by digits (like "H1"), and "land" otherwise. Closed,
water and helipad runways are kept, flagged.

The output only depends on the inputs: keys and lists are sorted, numbers have
fixed rounding, and the file records each CSV's sha256 instead of a timestamp.

Usage, from the repository root:
    python3 scripts/runways/make_runways.py \\
        --airports-csv airports.csv --runways-csv runways.csv \\
        [--config vzdv.example.toml] [--out runways.json]

Needs Python 3.11 or newer (for tomllib); standard library only.
"""

import argparse
import csv
import hashlib
import json
import math
import re
import sys
from collections import defaultdict

if sys.version_info < (3, 11):
    sys.exit("make_runways.py needs Python 3.11 or newer, for tomllib")

import tomllib  # noqa: E402

SOURCE_URL = "https://ourairports.com/data/"
SOURCE_LICENSE = "Public Domain"

# Compass-letter runway designators, as used at some small fields.
COMPASS_LETTERS = {
    "N": 360,
    "NE": 45,
    "E": 90,
    "SE": 135,
    "S": 180,
    "SW": 225,
    "W": 270,
    "NW": 315,
}

# A file heading further than this from its designator's heading is a data
# error. Magnetic variation in and around ZDV is under 12 degrees, and a
# runway number is rounded to the nearest 10.
MAX_FILE_HEADING_ERROR = 30


def sha256_of(path):
    digest = hashlib.sha256()
    with open(path, "rb") as file:
        for chunk in iter(lambda: file.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def read_csv(path):
    with open(path, newline="", encoding="utf-8") as file:
        return list(csv.DictReader(file))


def config_codes(path):
    """The `code` of every entry in the config's `[airports] all`."""
    with open(path, "rb") as file:
        config = tomllib.load(file)
    return [airport["code"] for airport in config["airports"]["all"]]


def number(text):
    """A finite float from a CSV cell, or None."""
    try:
        value = float(text)
    except ValueError:
        return None
    return value if math.isfinite(value) else None


def whole_number(text):
    value = number(text)
    return None if value is None else int(round(value))


def normalize_heading(degrees):
    """A heading in (0, 360], rounded to one decimal: north is 360, not 0."""
    rounded = round(float(degrees) % 360, 1)
    return 360.0 if rounded in (0.0, 360.0) else rounded


def angle_between(a, b):
    difference = abs(a - b) % 360
    return min(difference, 360 - difference)


def initial_bearing(lat1, lon1, lat2, lon2):
    """Great-circle initial bearing in degrees true from point 1 to point 2."""
    phi1, phi2 = math.radians(lat1), math.radians(lat2)
    delta = math.radians(lon2 - lon1)
    y = math.sin(delta) * math.cos(phi2)
    x = math.cos(phi1) * math.sin(phi2) - math.sin(phi1) * math.cos(phi2) * math.cos(delta)
    return math.degrees(math.atan2(y, x))


def designator_heading(ident):
    """The magnetic heading a runway designator implies, or None."""
    ident = ident.strip().upper()
    match = re.fullmatch(r"(\d{1,2})[A-Z]*", ident)
    if match:
        value = int(match.group(1))
        return value * 10 if 1 <= value <= 36 else None
    return COMPASS_LETTERS.get(ident)


def file_heading(row, side):
    """(the file's true heading for an end or None, the value ignored or None)."""
    value = number(row[f"{side}_heading_degT"])
    implied = designator_heading(row[f"{side}_ident"])
    if value is not None and implied is not None:
        if angle_between(value, implied) > MAX_FILE_HEADING_ERROR:
            return None, value
    return value, None


def end_heading(row, side, other):
    """(heading_true, heading_source) of one end of a runway row."""
    own, _ = file_heading(row, side)
    if own is not None:
        return normalize_heading(own), "file"
    opposite, _ = file_heading(row, other)
    if opposite is not None:
        return normalize_heading(opposite + 180), "file"
    coords = [
        number(row[f"{end}_{axis}_deg"])
        for end in (side, other)
        for axis in ("latitude", "longitude")
    ]
    if None not in coords and coords[:2] != coords[2:]:
        return normalize_heading(initial_bearing(*coords)), "thresholds"
    heading = designator_heading(row[f"{side}_ident"])
    if heading is not None:
        return normalize_heading(heading), "runway-number"
    return None, None


def runway_kind(surface, idents):
    if surface.upper().startswith("WAT") or any(
        re.fullmatch(r"\d{1,2}W", ident.upper()) for ident in idents
    ):
        return "water"
    if any(re.fullmatch(r"H\d*", ident.upper()) for ident in idents):
        return "helipad"
    return "land"


def runway_record(row):
    """(the runway's JSON object, [(end ident, ignored file heading)])."""
    ends, ignored = [], []
    for side, other in (("le", "he"), ("he", "le")):
        ident = row[f"{side}_ident"].strip()
        if not ident:
            continue
        heading, source = end_heading(row, side, other)
        ends.append({"heading_source": source, "heading_true": heading, "ident": ident})
        _, bad = file_heading(row, side)
        if bad is not None:
            ignored.append((ident, bad))
    surface = row["surface"].strip()
    record = {
        "closed": row["closed"].strip() == "1",
        "ends": ends,
        "kind": runway_kind(surface, [end["ident"] for end in ends]),
        "length_ft": whole_number(row["length_ft"]),
        "surface": surface,
        "width_ft": whole_number(row["width_ft"]),
    }
    return record, ignored


def runway_sort_key(runway):
    return (
        "/".join(end["ident"] for end in runway["ends"]),
        json.dumps(runway, sort_keys=True),
    )


def index_airports(rows):
    index = defaultdict(list)
    for row in rows:
        for field in ("local_code", "ident", "gps_code"):
            value = row[field].strip()
            if value:
                index[(field, value)].append(row)
    return index


def match_airport(code, index):
    """(airport row or None, ranked candidates, tied) for one config code.

    Each candidate is (row, the fields it matched on).
    """
    candidates = {}
    for field, value in (
        ("local_code", code),
        ("ident", code),
        ("ident", "K" + code),
        ("gps_code", code),
        ("gps_code", "K" + code),
    ):
        for row in index.get((field, value), ()):
            candidates.setdefault(row["ident"], (row, set()))[1].add(field)

    def rank(candidate):
        row, fields = candidate
        return (
            row["iso_country"] != "US",
            "local_code" not in fields,
            row["type"] == "closed",
        )

    ranked = sorted(candidates.values(), key=lambda c: (rank(c), c[0]["ident"]))
    if not ranked:
        return None, [], False
    tied = len(ranked) > 1 and rank(ranked[0]) == rank(ranked[1])
    return ranked[0][0], ranked, tied


def build(airports_csv, runways_csv, config_path):
    """(the JSON document, the summary's lines)."""
    codes = config_codes(config_path)
    index = index_airports(read_csv(airports_csv))
    runways_by_airport = defaultdict(list)
    for row in read_csv(runways_csv):
        runways_by_airport[row["airport_ident"].strip()].append(row)

    airports, missing, unmatched, several, ignored = {}, [], [], [], []
    for code in sorted(set(codes)):
        row, ranked, tied = match_airport(code, index)
        if row is None:
            unmatched.append(code)
        if len(ranked) > 1:
            several.append((code, ranked, tied))
        rows = runways_by_airport.get(row["ident"], []) if row else []
        if not rows:
            missing.append(code)
            continue
        runways = []
        for runway_row in rows:
            record, bad = runway_record(runway_row)
            runways.append(record)
            ignored.extend(f"{code} {ident} {value:g}" for ident, value in bad)
        runways.sort(key=runway_sort_key)
        airports[code] = {"ident": row["ident"], "runways": runways}

    document = {
        "airports": airports,
        "missing": missing,
        "source": {
            "airports_csv_sha256": sha256_of(airports_csv),
            "license": SOURCE_LICENSE,
            "runways_csv_sha256": sha256_of(runways_csv),
            "url": SOURCE_URL,
        },
    }
    lines = summary(codes, airports, missing, unmatched, several, sorted(ignored))
    return document, lines


def summary(codes, airports, missing, unmatched, several, ignored):
    lines = [f"Config airports: {len(codes)} ({len(set(codes))} distinct codes)"]
    lines.append(f"With runway rows: {len(airports)}")

    all_file, by_source, unusable = [], defaultdict(list), []
    for code, airport in airports.items():
        usable = [
            end
            for runway in airport["runways"]
            if runway["kind"] == "land" and not runway["closed"]
            for end in runway["ends"]
        ]
        if not usable:
            unusable.append(code)
        elif all(end["heading_source"] == "file" for end in usable):
            all_file.append(code)
        for runway in airport["runways"]:
            for end in runway["ends"]:
                by_source[end["heading_source"]].append(code)

    def listed(label, codes):
        unique = sorted(set(codes))
        count = f"{len(codes)} ends at {len(unique)} airports" if codes != unique else len(codes)
        lines.append(f"{label}: {count}")
        if unique:
            lines.append("    " + " ".join(unique))

    lines.append(f"  every usable end's heading from the file's true heading: {len(all_file)}")
    listed("  headings from the thresholds", by_source["thresholds"])
    listed("  headings from the runway number", by_source["runway-number"])
    listed("  ends with no heading", by_source[None])
    listed("  only closed, helipad or water runways", unusable)
    listed("No runway row (missing)", missing)
    listed("  of which no OurAirports airport matched", unmatched)
    lines.append(
        f"File headings ignored, more than {MAX_FILE_HEADING_ERROR} degrees"
        f" from their runway number: {len(ignored)}"
    )
    lines.extend(f"    {item}" for item in ignored)
    lines.append(f"Codes matching several airports: {len(several)}")
    for code, ranked, tied in several:
        (chosen, fields), *others = ranked
        note = " (tie: lowest ident taken)" if tied else ""
        also = ", ".join(f"{row['ident']} ({row['iso_country']})" for row, _ in others)
        lines.append(
            f"    {code} -> {chosen['ident']} ({chosen['iso_country']},"
            f" by {'/'.join(sorted(fields))}){note}; also {also}"
        )
    return lines


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--airports-csv", required=True, help="OurAirports airports.csv")
    parser.add_argument("--runways-csv", required=True, help="OurAirports runways.csv")
    parser.add_argument(
        "--config", default="vzdv.example.toml", help="vZDV config with [airports] all"
    )
    parser.add_argument("--out", default="runways.json", help="file to write")
    args = parser.parse_args()

    document, lines = build(args.airports_csv, args.runways_csv, args.config)
    with open(args.out, "w", encoding="utf-8", newline="\n") as file:
        json.dump(document, file, indent=2, sort_keys=True, ensure_ascii=False)
        file.write("\n")
    print("\n".join(lines))
    print(f"Wrote {args.out}")


if __name__ == "__main__":
    main()
