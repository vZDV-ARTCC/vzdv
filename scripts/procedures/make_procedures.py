#!/usr/bin/env python3
"""Make procedures.json: the current revision of the SIDs and STARs the route rules name.

Reads two archives of the FAA's 28-day NASR subscription
(https://www.faa.gov/air_traffic/flight_info/aeronav/aero_data/NASR_Subscription/,
"DP" and "STAR", as CSV) and the rules files, and writes one JSON file with
  - `cycle`: the first and the last day the data is in force;
  - `departures`: every SID that serves Denver, by the name a flight plan files
    (PLAIN for the PLAINS departure). `revision` is its number. `path` is the
    points all of its runways' routes end with, in order; it is empty for a SID
    that starts at DEN. `transitions` has each transition by its name, the fix it
    ends at, with its points in order;
  - `arrivals`: each STAR a rules file names: `revision`, and `transitions`, the
    fixes its transitions start at.
The site suggests routes with it (`vzdv/src/routes/`).

It stops, and writes nothing, when
  - a file or a column it needs is missing, or the two archives are of two cycles;
  - a revision is no number from ONE to NINE, or isn't the one in the code;
  - a procedure a rules file names is in neither archive (but see NOT_THERE).

The output only depends on the input: keys are sorted, and the file records the
archives' sha256 instead of a timestamp.

Usage, from the repository root:
    python3 scripts/procedures/make_procedures.py \\
        --dp 24_Dec_2026_DP_CSV.zip --star 24_Dec_2026_STAR_CSV.zip \\
        [--rules ids_routes] [--out procedures.json]

Needs Python 3.10 or newer; standard library only.
"""

import argparse
import csv
import datetime
import hashlib
import io
import json
import pathlib
import re
import sys
import zipfile

SOURCE_NAME = "FAA NASR 28-day subscription, DP and STAR"
SOURCE_URL = "https://www.faa.gov/air_traffic/flight_info/aeronav/aero_data/NASR_Subscription/"

AIRPORT = "DEN"
DAYS = 28
NUMBERS = ["ONE", "TWO", "THREE", "FOUR", "FIVE", "SIX", "SEVEN", "EIGHT", "NINE"]

# Procedures the rules name that the FAA's data does not have.
NOT_THERE = {
    "DEN",  # the DENVER departure, radar vectors only
}


def sha256_of(path):
    return hashlib.sha256(pathlib.Path(path).read_bytes()).hexdigest()


def rows(archive, name, columns):
    """The rows of one CSV file of an archive, checked for the columns."""
    with zipfile.ZipFile(archive) as book:
        if name not in book.namelist():
            sys.exit(f"no {name} in {archive}")
        text = book.read(name).decode("latin-1")
    reader = csv.DictReader(io.StringIO(text))
    missing = [column for column in columns if column not in (reader.fieldnames or [])]
    if missing:
        sys.exit(f"no column {', '.join(missing)} in {name}")
    return list(reader)


def revision(base, name, code):
    """The procedure's number, said by a word and by the last character of its code."""
    word = base["AMENDMENT_NO"]
    if word not in NUMBERS or code != f"{name}{NUMBERS.index(word) + 1}":
        sys.exit(f"{code}: the revision {word} is no number, or not the code's")
    return NUMBERS.index(word) + 1


def routes(rows_of_file, column):
    """{code: {(portion, route, body, transition's code): [points in order]}}"""
    found = {}
    for row in rows_of_file:
        key = (row["ROUTE_PORTION_TYPE"], row["ROUTE_NAME"], row["BODY_SEQ"], row["TRANSITION_COMPUTER_CODE"])
        found.setdefault(row[column], {}).setdefault(key, []).append((int(row["POINT_SEQ"]), row["POINT"]))
    return {
        code: {key: [point for _, point in sorted(points)] for key, points in parts.items()}
        for code, parts in found.items()
    }


def common_end(paths):
    """The points all paths end with."""
    end = []
    for points in zip(*(reversed(path) for path in paths)):
        if len(set(points)) != 1:
            break
        end.insert(0, points[0])
    return end


ROUTE_COLUMNS = [
    "ROUTE_PORTION_TYPE", "ROUTE_NAME", "BODY_SEQ", "TRANSITION_COMPUTER_CODE", "POINT_SEQ", "POINT",
]


def departures(archive):
    base = rows(archive, "DP_BASE.csv", ["EFF_DATE", "AMENDMENT_NO", "DP_COMPUTER_CODE", "SERVED_ARPT"])
    parts = routes(rows(archive, "DP_RTE.csv", ["DP_COMPUTER_CODE", *ROUTE_COLUMNS]), "DP_COMPUTER_CODE")
    found = {}
    for row in base:
        code = row["DP_COMPUTER_CODE"].split(".")[0]
        if AIRPORT not in row["SERVED_ARPT"].split() or not re.fullmatch("[A-Z]+[0-9]", code):
            continue
        name = code[:-1]
        bodies, transitions = [], {}
        for (portion, _, _, transition), points in parts.get(row["DP_COMPUTER_CODE"], {}).items():
            if portion == "BODY":
                bodies.append(points)
            else:
                transitions[transition.split(".")[1]] = points
        found[name] = {
            "path": common_end(bodies),
            "revision": revision(row, name, code),
            "transitions": transitions,
        }
    return found, {row["EFF_DATE"] for row in base}


def arrivals(archive, names):
    base = rows(archive, "STAR_BASE.csv", ["EFF_DATE", "AMENDMENT_NO", "STAR_COMPUTER_CODE"])
    parts = routes(rows(archive, "STAR_RTE.csv", ["STAR_COMPUTER_CODE", *ROUTE_COLUMNS]), "STAR_COMPUTER_CODE")
    found = {}
    for row in base:
        code = row["STAR_COMPUTER_CODE"].split(".")[-1]
        if code[:-1] not in names:
            continue
        found[code[:-1]] = {
            "revision": revision(row, code[:-1], code),
            "transitions": sorted(
                transition.split(".")[0]
                for portion, _, _, transition in parts.get(row["STAR_COMPUTER_CODE"], {})
                if portion == "TRANSITION"
            ),
        }
    return found, {row["EFF_DATE"] for row in base}


def named_by_rules(directory):
    """The procedures the rules files list, without `#`."""
    names = set()
    for path in sorted(pathlib.Path(directory).glob("*.json")):
        names.update(json.loads(path.read_text(encoding="utf-8")).get("procedures", []))
    if not names:
        sys.exit(f"no rules file in {directory} names a procedure")
    return names


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--dp", required=True, help="the FAA's archive of departures")
    parser.add_argument("--star", required=True, help="the FAA's archive of arrivals")
    parser.add_argument("--rules", default="ids_routes", help="the directory of the rules files")
    parser.add_argument("--out", default="procedures.json", help="file to write")
    args = parser.parse_args()

    names = named_by_rules(args.rules)
    sids, sid_dates = departures(args.dp)
    stars, star_dates = arrivals(args.star, names)
    if len(sid_dates | star_dates) != 1:
        sys.exit(f"more than one cycle: {', '.join(sorted(sid_dates | star_dates))}")
    missing = names - sids.keys() - stars.keys() - NOT_THERE
    if missing:
        sys.exit(f"nothing written: not in the FAA's data: {', '.join(sorted(missing))}")
    first = datetime.datetime.strptime(sid_dates.pop(), "%Y/%m/%d").date()
    document = {
        "arrivals": stars,
        "cycle": {
            "from": first.isoformat(),
            "to": (first + datetime.timedelta(days=DAYS - 1)).isoformat(),
        },
        "departures": sids,
        "source": {
            "dp_sha256": sha256_of(args.dp),
            "name": SOURCE_NAME,
            "star_sha256": sha256_of(args.star),
            "url": SOURCE_URL,
        },
    }
    with open(args.out, "w", encoding="utf-8", newline="\n") as file:
        file.write(show(document) + "\n")
    print(f"{SOURCE_NAME}, {document['cycle']['from']} to {document['cycle']['to']}")
    print(f"{len(sids)} departures, {len(stars)} arrivals; not there: {', '.join(sorted(names & NOT_THERE))}")
    print(f"Wrote {args.out}")


def show(value, indent=0):
    """JSON with sorted keys, a list or an object on one line when it is short."""
    line = json.dumps(value, sort_keys=True, ensure_ascii=False)
    if not isinstance(value, dict) or len(line) + indent <= 100:
        return line
    pad = " " * (indent + 2)
    entries = (f"{pad}{json.dumps(key)}: {show(value[key], indent + 2)}" for key in sorted(value))
    return "{\n" + ",\n".join(entries) + "\n" + " " * indent + "}"


if __name__ == "__main__":
    main()
