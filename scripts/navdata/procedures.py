"""procedures.json: the current revision of the SIDs and STARs the route rules name.

`make_navdata.py` writes it with the navigation data, from the same cycle. It reads
the archives of departures ("DP") and arrivals ("STAR") of the FAA's NASR
subscription and the rules files. The file has
  - `cycle`: the first and the last day the data is in force;
  - `departures`: every SID that serves Denver, and each one a rules file names, by
    the name a flight plan files (PLAIN for the PLAINS departure). `airports` is every
    airport it serves, by its FAA code. `revision` is its number. `path` is the
    points all of its runways' routes end with, in order; it is empty for a SID
    that starts at DEN, and for one of radar vectors only, which has no
    transitions either. `transitions` has each transition by its name, the fix it
    ends at, with its points in order;
  - `arrivals`: each STAR a rules file names: `revision`, and `transitions`, the
    fixes its transitions start at.
The site suggests routes with it (`vzdv/src/routes/`).

Two airports can have a procedure of the same name: GRAND is Grand Junction's and
Grand Canyon's. The one that serves an airport of the site (`runways.json`) is meant.

It stops when
  - a file or a column it needs is missing, or the two archives are of two cycles;
  - two procedures of one name are left;
  - a revision is no number from ONE to NINE, or isn't the one in the code;
  - a procedure a rules file names is in neither archive (but see NOT_THERE).
"""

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
    "BKF",  # Buckley's own departure, which Satellite-D01 names
    "APRES",  # Eagle's unpublished departure for some airlines, which EGE FCT names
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


def without_namesakes(base, column, side, airports):
    """The rows of DP_BASE.csv (side 0 of `BAYLR6.BAYLR`) or STAR_BASE.csv (side -1 of
    `GGAPP.CHOWW4`), but for a procedure that serves none of the airports and has the
    name of one that does."""
    def is_ours(row):
        return bool(airports.intersection(row["SERVED_ARPT"].split()))

    def name(row):
        return row[column].split(".")[side][:-1]

    ours = {name(row) for row in base if is_ours(row)}
    return [row for row in base if is_ours(row) or name(row) not in ours]


def departures(archive, names, airports):
    base = rows(archive, "DP_BASE.csv", ["EFF_DATE", "AMENDMENT_NO", "DP_COMPUTER_CODE", "SERVED_ARPT"])
    parts = routes(rows(archive, "DP_RTE.csv", ["DP_COMPUTER_CODE", *ROUTE_COLUMNS]), "DP_COMPUTER_CODE")
    found = {}
    for row in without_namesakes(base, "DP_COMPUTER_CODE", 0, airports):
        code = row["DP_COMPUTER_CODE"].split(".")[0]
        served = row["SERVED_ARPT"].split()
        name = code[:-1]
        is_wanted = AIRPORT in served or name in names
        if not is_wanted or not re.fullmatch("[A-Z]+[0-9]", code):
            continue
        if name in found:
            sys.exit(f"nothing written: two SIDs {name}")
        bodies, transitions = [], {}
        for (portion, _, _, transition), points in parts.get(row["DP_COMPUTER_CODE"], {}).items():
            if portion == "BODY":
                bodies.append(points)
            else:
                transitions[transition.split(".")[1]] = points
        found[name] = {
            "airports": sorted(served),
            "path": common_end(bodies),
            "revision": revision(row, name, code),
            "transitions": transitions,
        }
    return found, {row["EFF_DATE"] for row in base}


def arrivals(archive, names, airports):
    columns = ["EFF_DATE", "AMENDMENT_NO", "STAR_COMPUTER_CODE", "SERVED_ARPT"]
    base = rows(archive, "STAR_BASE.csv", columns)
    parts = routes(rows(archive, "STAR_RTE.csv", ["STAR_COMPUTER_CODE", *ROUTE_COLUMNS]), "STAR_COMPUTER_CODE")
    found = {}
    for row in without_namesakes(base, "STAR_COMPUTER_CODE", -1, airports):
        code = row["STAR_COMPUTER_CODE"].split(".")[-1]
        if code[:-1] not in names:
            continue
        if code[:-1] in found:
            sys.exit(f"nothing written: two STARs {code[:-1]}")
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


def document(dp, star, rules, airports):
    """The contents of procedures.json. `airports`: the site's, as a set of FAA codes."""
    names = named_by_rules(rules)
    sids, sid_dates = departures(dp, names, airports)
    stars, star_dates = arrivals(star, names, airports)
    if len(sid_dates | star_dates) != 1:
        sys.exit(f"more than one cycle: {', '.join(sorted(sid_dates | star_dates))}")
    missing = names - sids.keys() - stars.keys() - NOT_THERE
    if missing:
        sys.exit(f"nothing written: not in the FAA's data: {', '.join(sorted(missing))}")
    first = datetime.datetime.strptime(sid_dates.pop(), "%Y/%m/%d").date()
    return {
        "arrivals": stars,
        "cycle": {
            "from": first.isoformat(),
            "to": (first + datetime.timedelta(days=DAYS - 1)).isoformat(),
        },
        "departures": sids,
        "source": {
            "dp_sha256": sha256_of(dp),
            "name": SOURCE_NAME,
            "star_sha256": sha256_of(star),
            "url": SOURCE_URL,
        },
    }


def show(value, indent=0):
    """JSON with sorted keys, a list or an object on one line when it is short."""
    line = json.dumps(value, sort_keys=True, ensure_ascii=False)
    if not isinstance(value, dict) or len(line) + indent <= 100:
        return line
    pad = " " * (indent + 2)
    entries = (f"{pad}{json.dumps(key)}: {show(value[key], indent + 2)}" for key in sorted(value))
    return "{\n" + ",\n".join(entries) + "\n" + " " * indent + "}"

