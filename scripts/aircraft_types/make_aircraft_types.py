#!/usr/bin/env python3
"""Make aircraft_types.json: the engine class of each ICAO aircraft type.

Reads the FAA's Aircraft Characteristics Database
(https://www.faa.gov/airports/engineering/aircraft_char_database), one `.xlsx`
file, and writes one JSON file with, for each type designator, "jet",
"turboprop" or "piston". The route rules use it (`vzdv/src/routes/`).

An `.xlsx` is a zip of XML files. The script reads the sheet `ACD_Data` and
finds its columns by their headings: `ICAO_Code` and `Physical_Class_Engine`.
It stops, and writes nothing, when
  - the sheet, a column or a cell it needs is missing;
  - an engine class is none of the three words (but see LEFT_OUT);
  - one designator has two classes.

LEFT_OUT names the types whose class is none of the three on purpose. They are
not in the output, so the site says of such a type that it isn't in the list,
and judges nothing by its engine.

The output only depends on the input: keys are sorted, and the file records the
input's sha256 and the month in its title instead of a timestamp.

Usage, from the repository root:
    python3 scripts/aircraft_types/make_aircraft_types.py \\
        --xlsx acd.xlsx [--out aircraft_types.json]

Needs Python 3.10 or newer; standard library only.
"""

import argparse
import hashlib
import json
import posixpath
import re
import sys
import xml.etree.ElementTree as ElementTree
import zipfile
from collections import Counter

SOURCE_NAME = "FAA Aircraft Characteristics Database"
SOURCE_URL = "https://www.faa.gov/airports/engineering/aircraft_char_database"

SHEET = "ACD_Data"
CODE_COLUMN = "ICAO_Code"
ENGINE_COLUMN = "Physical_Class_Engine"

ENGINES = {"Jet": "jet", "Turboprop": "turboprop", "Piston": "piston"}

# Types left out, with the class the FAA gives them.
LEFT_OUT = {
    "V22": "Turboshaft",  # the Osprey, a tiltrotor
}

MAIN = "{http://schemas.openxmlformats.org/spreadsheetml/2006/main}"
RELATION_ID = "{http://schemas.openxmlformats.org/officeDocument/2006/relationships}id"
RELATIONSHIP = "{http://schemas.openxmlformats.org/package/2006/relationships}Relationship"
TITLE = "{http://purl.org/dc/elements/1.1/}title"


def sha256_of(path):
    with open(path, "rb") as file:
        return hashlib.sha256(file.read()).hexdigest()


def text_of(element):
    """The text of a shared or inline string, which may come in several runs."""
    return "".join(run.text or "" for run in element.iter(MAIN + "t"))


def read_sheet(book, name):
    """The sheet's rows, each as {column letters: text}."""

    def tree(path):
        return ElementTree.fromstring(book.read(path))

    sheets = {
        sheet.get("name"): sheet.get(RELATION_ID)
        for sheet in tree("xl/workbook.xml").iter(MAIN + "sheet")
    }
    if name not in sheets:
        sys.exit(f"no sheet {name}; there are: {', '.join(sheets)}")
    targets = {
        relation.get("Id"): relation.get("Target")
        for relation in tree("xl/_rels/workbook.xml.rels").iter(RELATIONSHIP)
    }
    strings = [text_of(item) for item in tree("xl/sharedStrings.xml").iter(MAIN + "si")]
    rows = []
    for row in tree(posixpath.join("xl", targets[sheets[name]])).iter(MAIN + "row"):
        cells = {}
        for cell in row.iter(MAIN + "c"):
            value = cell.find(MAIN + "v")
            if cell.get("t") == "s":
                text = strings[int(value.text)]
            elif cell.get("t") == "inlineStr":
                text = text_of(cell)
            else:
                text = "" if value is None else value.text or ""
            cells[re.match("[A-Z]+", cell.get("r")).group()] = text.strip()
        rows.append(cells)
    return rows


def month_of(book):
    """The month and year in the file's title, like "October 2024"."""
    title = ElementTree.fromstring(book.read("docProps/core.xml")).findtext(TITLE) or ""
    match = re.search(r"\b[A-Z][a-z]+ \d{4}\b", title)
    if not match:
        sys.exit(f'no month and year in the file\'s title: "{title}"')
    return match.group()


def engine_classes(rows):
    """{type designator: engine class}, checked."""
    headings = {heading: column for column, heading in rows[0].items()} if rows else {}
    for heading in (CODE_COLUMN, ENGINE_COLUMN):
        if heading not in headings:
            sys.exit(f"no column {heading} in {SHEET}")
    types, faults = {}, []
    for number, row in enumerate(rows[1:], start=2):
        code = row.get(headings[CODE_COLUMN], "")
        word = row.get(headings[ENGINE_COLUMN], "")
        if not re.fullmatch("[A-Z0-9]{2,4}", code):
            faults.append(f'row {number}: "{code}" is no type designator')
        elif code in LEFT_OUT and LEFT_OUT[code] == word:
            continue
        elif word not in ENGINES:
            faults.append(f'row {number}: {code} has the engine class "{word}"')
        elif types.setdefault(code, ENGINES[word]) != ENGINES[word]:
            faults.append(f"row {number}: {code} is {types[code]} and {ENGINES[word]}")
    if faults:
        sys.exit("nothing written:\n" + "\n".join(faults))
    return types


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--xlsx", required=True, help="the FAA's file")
    parser.add_argument("--out", default="aircraft_types.json", help="file to write")
    args = parser.parse_args()

    with zipfile.ZipFile(args.xlsx) as book:
        types = engine_classes(read_sheet(book, SHEET))
        date = month_of(book)
    document = {
        "source": {
            "date": date,
            "name": SOURCE_NAME,
            "sha256": sha256_of(args.xlsx),
            "url": SOURCE_URL,
        },
        "types": types,
    }
    with open(args.out, "w", encoding="utf-8", newline="\n") as file:
        json.dump(document, file, indent=2, sort_keys=True, ensure_ascii=False)
        file.write("\n")
    counts = Counter(types.values())
    print(f"{SOURCE_NAME}, {date}")
    print(f"Types: {len(types)}: " + ", ".join(f"{counts[e]} {e}" for e in ENGINES.values()))
    print(f"Left out: {', '.join(f'{code} ({word})' for code, word in LEFT_OUT.items())}")
    print(f"Wrote {args.out}")


if __name__ == "__main__":
    main()
