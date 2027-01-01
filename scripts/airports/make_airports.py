#!/usr/bin/env python3
"""Make airports.json: where airports are, and what the altitude check needs of ZDV's.

Reads OurAirports' airports.csv (public domain, https://ourairports.com/data/), NOAA's
World Magnetic Model WMM2025 (public domain, the zip with the coefficients,
https://www.ncei.noaa.gov/products/world-magnetic-model) and runways.json, whose
airports are the config's. `vzdv/src/routes/altitude.rs` reads the output to tell a
flight's direction.

  - `airports`: latitude and longitude of every airport in the world with an ICAO code,
    of those in the United States that the FAA gives a code of K and three letters, and
    of the config's, by the code as the IDS writes it (`KDEN`, `1V6`). Closed airports
    and heliports are only there if they are the config's.
  - `zdv`: for each airport of the config, its elevation and the magnetic variation
    there, both of which a flight's own end needs: degrees, east positive, at sea level
    in the middle of 2027, which is the middle of the model's five years. It changes by
    about a tenth of a degree a year here.

It stops, and writes nothing, when an airport of the config has no position or elevation,
or when the model as computed here differs from the test values in NOAA's zip.

The output only depends on the inputs: keys are sorted, coordinates have three decimals
(about 110 m), and the file records the inputs' sha256 instead of a timestamp.

Usage, from the repository root:
    python3 scripts/airports/make_airports.py --airports-csv airports.csv \\
        --wmm-zip WMM2025COF.zip [--runways runways.json] [--out airports.json]

Needs Python 3.10 or newer; standard library only.
"""

import argparse
import csv
import hashlib
import json
import math
import re
import sys
import zipfile

AIRPORTS_URL = "https://ourairports.com/data/"
AIRPORTS_LICENSE = "Public Domain"
MODEL_NAME = "World Magnetic Model WMM2025"
MODEL_URL = "https://www.ncei.noaa.gov/products/world-magnetic-model"
COEFFICIENTS = "WMM2025COF/WMM2025.COF"
TEST_VALUES = "WMM2025COF/WMM2025_TestValues.txt"

YEAR = 2027.5
# of the test values' two decimals
MAX_ERROR_DEG = 0.0051

DEGREE = 12
# in km: WGS 84's semi-axes, and the model's reference radius
EQUATOR, POLE = 6378.137, 6356.7523142
RADIUS = 6371.2

FOUR_LETTERS = re.compile("[A-Z]{4}")


def sha256_of(path):
    with open(path, "rb") as file:
        return hashlib.sha256(file.read()).hexdigest()


class Model:
    """The magnetic field's main part: equations 9 to 19 of the WMM's technical report."""

    def __init__(self, text):
        first, *lines = text.splitlines()
        self.epoch = float(first.split()[0])
        self.terms = {}
        for line in lines:
            values = line.split()
            if len(values) == 6:
                self.terms[int(values[0]), int(values[1])] = [float(value) for value in values[2:]]
        if len(self.terms) != DEGREE * (DEGREE + 3) / 2:
            sys.exit(f"nothing written: {len(self.terms)} terms in {COEFFICIENTS}")

    def variation(self, latitude, longitude, year, height_km=0.0):
        """The angle from true to magnetic north in degrees, east positive."""
        phi, longitude = math.radians(latitude), math.radians(longitude)
        # from geodetic to geocentric
        squared = 1 - (POLE / EQUATOR) ** 2
        curve = EQUATOR / math.sqrt(1 - squared * math.sin(phi) ** 2)
        across = (curve + height_km) * math.cos(phi)
        up = (curve * (1 - squared) + height_km) * math.sin(phi)
        distance = math.hypot(across, up)
        geocentric = math.asin(up / distance)
        sine, cosine = math.sin(geocentric), math.cos(geocentric)

        p = legendre(sine, cosine)
        north = east = down = 0.0
        for (n, m), (g, h, g_change, h_change) in self.terms.items():
            g += (year - self.epoch) * g_change
            h += (year - self.epoch) * h_change
            wave = g * math.cos(m * longitude) + h * math.sin(m * longitude)
            turned = g * math.sin(m * longitude) - h * math.cos(m * longitude)
            scale = (RADIUS / distance) ** (n + 2)
            slope = (n + 1) * sine / cosine * p[n, m]
            slope -= math.sqrt((n + 1) ** 2 - m**2) / cosine * p[n + 1, m]
            north -= scale * wave * slope
            east += scale * m * turned * p[n, m] / cosine
            down -= scale * (n + 1) * wave * p[n, m]
        # back to geodetic
        turn = geocentric - phi
        north = north * math.cos(turn) - down * math.sin(turn)
        return math.degrees(math.atan2(east, north))

    def check(self, text):
        """Stop unless every one of NOAA's test values comes out."""
        rows = [line.split() for line in text.splitlines() if line.strip() and line[0] != "#"]
        for row in rows:
            year, height, latitude, longitude, expected = map(float, row[:5])
            found = self.variation(latitude, longitude, year, height)
            if abs((found - expected + 180) % 360 - 180) > MAX_ERROR_DEG:
                sys.exit(f"nothing written: {found:.3f} at {row[:4]}, NOAA has {expected}")
        return len(rows)


def legendre(sine, cosine):
    """The Schmidt semi-normalized associated Legendre functions up to DEGREE + 1."""
    p = {(0, 0): 1.0}
    for n in range(1, DEGREE + 2):
        for m in range(n + 1):
            if n == m:
                p[n, m] = cosine * p[n - 1, m - 1] * (math.sqrt(1 - 1 / (2 * n)) if n > 1 else 1)
            else:
                before = math.sqrt((n - 1) ** 2 - m**2) * p[n - 2, m] if n - 2 >= m else 0.0
                p[n, m] = ((2 * n - 1) * sine * p[n - 1, m] - before) / math.sqrt(n**2 - m**2)
    return p


def ids_ident(code):
    """The code as the IDS writes it, like `ids_ident` in vzdv/src/ids.rs."""
    return "K" + code if re.fullmatch("[A-Za-z]{3}", code) else code


def position(row):
    return [round(float(row["latitude_deg"]), 3), round(float(row["longitude_deg"]), 3)]


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--airports-csv", required=True, help="OurAirports airports.csv")
    parser.add_argument("--wmm-zip", required=True, help="NOAA's WMM2025COF.zip")
    parser.add_argument("--runways", default="runways.json", help="file with the config's airports")
    parser.add_argument("--out", default="airports.json", help="file to write")
    args = parser.parse_args()

    with zipfile.ZipFile(args.wmm_zip) as archive:
        model = Model(archive.read(COEFFICIENTS).decode())
        tested = model.check(archive.read(TEST_VALUES).decode())
    with open(args.airports_csv, newline="", encoding="utf-8") as file:
        rows = list(csv.DictReader(file))
    by_ident = {row["ident"]: row for row in rows}

    airports = {}
    for row in rows:
        if row["type"] in ("closed", "heliport"):
            continue
        codes = [row["icao_code"]]
        if row["iso_country"] == "US" and row["gps_code"] == "K" + row["local_code"]:
            codes.append(row["gps_code"])
        airports.update({code: position(row) for code in codes if FOUR_LETTERS.fullmatch(code)})

    with open(args.runways, encoding="utf-8") as file:
        config = json.load(file)
    zdv, faults = {}, list(config["missing"])
    for code, airport in config["airports"].items():
        row = by_ident.get(airport["ident"])
        if not row or not row["elevation_ft"]:
            faults.append(code)
            continue
        airports[ids_ident(code)] = position(row)
        variation = model.variation(float(row["latitude_deg"]), float(row["longitude_deg"]), YEAR)
        zdv[ids_ident(code)] = {
            "elevation_ft": int(row["elevation_ft"]),
            "variation_deg": round(variation, 1),
        }
    if faults:
        sys.exit(f"nothing written: no position or elevation of {', '.join(sorted(faults))}")

    source = {
        "airports_csv_sha256": sha256_of(args.airports_csv),
        "airports_license": AIRPORTS_LICENSE,
        "airports_url": AIRPORTS_URL,
        "variation_name": MODEL_NAME,
        "variation_url": MODEL_URL,
        "variation_year": YEAR,
        "variation_zip_sha256": sha256_of(args.wmm_zip),
    }
    text = document(source, airports, zdv)
    with open(args.out, "w", encoding="utf-8", newline="\n") as file:
        file.write(text)
    variations = [airport["variation_deg"] for airport in zdv.values()]
    print(f"{MODEL_NAME}: all {tested} test values come out")
    print(f"Airports: {len(airports)}, of them the config's: {len(zdv)}")
    print(f"Variation at those: {min(variations)} to {max(variations)} degrees east")
    print(f"Wrote {args.out}, {len(text.encode())} bytes")


def document(source, airports, zdv):
    """The file's text: one airport to a line."""
    parts = []
    for name, part in {"airports": airports, "source": source, "zdv": zdv}.items():
        lines = [
            f"    {json.dumps(key)}: {json.dumps(part[key], sort_keys=True)}" for key in sorted(part)
        ]
        parts.append(f'  "{name}": {{\n' + ",\n".join(lines) + "\n  }")
    return "{\n" + ",\n".join(parts) + "\n}\n"


if __name__ == "__main__":
    main()
