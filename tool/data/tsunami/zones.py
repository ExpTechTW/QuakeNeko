#!/usr/bin/env python3
"""Builds `data/tsunami/zones.tsv.gz`: the coasts that the warning centres of Japan and
Taiwan name in their tsunami warnings.

Usage:
    python3 -I tool/data/tsunami/zones.py ZONES.shp

ZONES.shp is the shape file of the tsunami forecast areas of the Japan Meteorological
Agency. The coasts of Taiwan come from `assets/map/basemap.bin`. Needs numpy and pyshp.
What the file holds is in `data/tsunami/README.md`; the reader is
`crates/qn-tsunami/src/coast.rs`.
"""

from __future__ import annotations

import argparse
import collections
import gzip
import math
import pathlib

import numpy as np
import shapefile

ROOT = pathlib.Path(__file__).resolve().parents[3]
BASEMAP = ROOT / "assets" / "map" / "basemap.bin"
OUT = ROOT / "data" / "tsunami" / "zones.tsv.gz"

# Coordinates are whole thousandths of a degree.
UNITS = 1000
# How far a line may be from the original, degrees.
TOLERANCE = 0.004
# Rings smaller than this, such as rocks and breakwaters, are left out, degrees.
SMALLEST = 0.01

# Number of the area at JMA and the English name. The translations are ours.
JMA = {
    "100": "Pacific coast of Hokkaido, east",
    "101": "Pacific coast of Hokkaido, centre",
    "102": "Pacific coast of Hokkaido, west",
    "110": "Sea of Japan coast of Hokkaido, north",
    "111": "Sea of Japan coast of Hokkaido, south",
    "120": "Okhotsk Sea coast",
    "200": "Sea of Japan coast of Aomori",
    "201": "Pacific coast of Aomori",
    "202": "Mutsu Bay",
    "210": "Iwate",
    "220": "Miyagi",
    "230": "Akita",
    "240": "Yamagata",
    "250": "Fukushima",
    "300": "Ibaraki",
    "310": "Kujukuri and Sotobo, Chiba",
    "311": "Uchibo, Chiba",
    "312": "Inner Tokyo Bay",
    "320": "Izu Islands",
    "321": "Ogasawara Islands",
    "330": "Sagami Bay and Miura Peninsula",
    "340": "Joetsu, Chuetsu and Kaetsu, Niigata",
    "341": "Sado",
    "350": "Toyama",
    "360": "Noto, Ishikawa",
    "361": "Kaga, Ishikawa",
    "370": "Fukui",
    "380": "Shizuoka",
    "390": "Open coast of Aichi",
    "391": "Ise Bay and Mikawa Bay",
    "400": "Southern Mie",
    "500": "Kyoto",
    "510": "Osaka",
    "520": "Northern Hyogo",
    "521": "Seto Inland Sea coast of Hyogo",
    "522": "Southern Awaji Island",
    "530": "Wakayama",
    "540": "Tottori",
    "550": "Izumo and Iwami, Shimane",
    "551": "Oki",
    "560": "Okayama",
    "570": "Hiroshima",
    "580": "Tokushima",
    "590": "Kagawa",
    "600": "Uwa Sea coast of Ehime",
    "601": "Seto Inland Sea coast of Ehime",
    "610": "Kochi",
    "700": "Sea of Japan coast of Yamaguchi",
    "701": "Seto Inland Sea coast of Yamaguchi",
    "710": "Seto Inland Sea coast of Fukuoka",
    "711": "Sea of Japan coast of Fukuoka",
    "712": "Ariake Sea and Yatsushiro Sea",
    "720": "Northern Saga",
    "730": "Western Nagasaki",
    "731": "Iki and Tsushima",
    "740": "Amakusa-nada coast of Kumamoto",
    "750": "Seto Inland Sea coast of Oita",
    "751": "Bungo Channel coast of Oita",
    "760": "Miyazaki",
    "770": "Eastern Kagoshima",
    "771": "Tanegashima and Yakushima",
    "772": "Amami Islands and Tokara Islands",
    "773": "Western Kagoshima",
    "800": "Okinawa Island",
    "801": "Daito Islands",
    "802": "Miyako and Yaeyama",
}

# The six areas of the Central Weather Administration, by the county or township that
# a name begins with; the first match counts.
CWA = [
    ("east", "東部沿海地區", "Eastern coast", ["宜蘭縣南澳鄉", "花蓮縣", "臺東縣長濱鄉"]),
    ("northeast", "東北沿海地區", "Northeastern coast", ["宜蘭縣"]),
    ("north", "北部沿海地區", "Northern coast", ["新北市", "基隆市"]),
    ("southeast", "東南沿海地區", "Southeastern coast", ["臺東縣", "屏東縣牡丹鄉", "屏東縣滿州鄉"]),
    ("southwest", "西南沿海地區", "Southwestern coast", ["臺南市", "高雄市", "屏東縣"]),
    (
        "strait",
        "海峽沿海地區",
        "Strait coast",
        ["桃園市", "新竹縣", "新竹市", "苗栗縣", "臺中市", "彰化縣", "雲林縣", "嘉義縣", "澎湖縣", "金門縣", "連江縣"],
    ),
]
# Taiwan, Penghu, Kinmen and Matsu: west, east, south, north.
TAIWAN = (118.0, 122.6, 21.7, 26.6)

# Size of the world and of a tile in the units of the base map.
WORLD = 1_048_576
TILE = 4096


def join(lines: list[np.ndarray]) -> list[np.ndarray]:
    """Joins lines that share an end which no third line has."""
    ends = collections.defaultdict(list)
    for n, line in enumerate(lines):
        ends[tuple(line[0])].append(n)
        ends[tuple(line[-1])].append(n)
    used = [False] * len(lines)

    def follow(n: int, end: tuple[int, int]) -> list[np.ndarray]:
        found = []
        while True:
            at = ends[end]
            other = [m for m in at if m != n]
            if len(at) != 2 or not other or used[other[0]]:
                return found
            n = other[0]
            used[n] = True
            line = lines[n] if tuple(lines[n][0]) == end else lines[n][::-1]
            found.append(line[1:])
            end = tuple(line[-1])

    out = []
    for n, line in enumerate(lines):
        if used[n]:
            continue
        used[n] = True
        after = follow(n, tuple(line[-1]))
        before = follow(n, tuple(line[0]))
        out.append(np.concatenate([p[::-1] for p in reversed(before)] + [line] + after))
    return out


def simplify(line: np.ndarray, tolerance: float) -> np.ndarray:
    """Douglas and Peucker. A closed line is cut at the point farthest from its start."""
    keep = np.zeros(len(line), bool)
    keep[[0, -1]] = True
    todo = [(0, len(line) - 1)]
    while todo:
        a, b = todo.pop()
        if b - a < 2:
            continue
        p, q = line[a].astype(float), line[b].astype(float)
        d = line[a + 1 : b] - p
        along = q - p
        length = math.hypot(*along)
        if length > 0:
            t = np.clip(d @ along / length**2, 0, 1)
            d = d - t[:, None] * along
        distance = np.hypot(d[:, 0], d[:, 1])
        far = int(distance.argmax())
        if distance[far] > tolerance:
            k = a + 1 + far
            keep[k] = True
            todo += [(a, k), (k, b)]
    return line[keep]


def tidy(lines: list[np.ndarray]) -> list[np.ndarray]:
    """Lines in degrees as few and short lines of whole units."""
    whole = []
    for line in lines:
        fine = np.rint(line * UNITS * 10).astype(np.int64)
        fine = fine[np.concatenate(([True], (np.diff(fine, axis=0) != 0).any(1)))]
        if len(fine) > 1:
            whole.append(fine)
    out = []
    for line in join(whole):
        size = np.ptp(line, axis=0).max() / (UNITS * 10)
        if size < SMALLEST and (line[0] == line[-1]).all():
            continue
        line = np.rint(simplify(line, TOLERANCE * UNITS * 10) / 10).astype(np.int64)
        line = line[np.concatenate(([True], (np.diff(line, axis=0) != 0).any(1)))]
        if len(line) > 1:
            out.append(line)
    return out


def jma(path: pathlib.Path):
    with shapefile.Reader(str(path), encoding="utf-8") as reader:
        for item in reader.iterShapeRecords():
            code = item.record["code"]
            if code == "0":  # coast that belongs to no area
                continue
            points = np.array(item.shape.points)
            parts = list(item.shape.parts) + [len(points)]
            lines = [points[a:b] for a, b in zip(parts, parts[1:])]
            yield f"jma-{code}", "JP", item.record["name"], JMA[code], tidy(lines)


def townships():
    """The rings of every township in the base map, in units of its projection."""
    raw = BASEMAP.read_bytes()
    if raw[:5] != b"EQBM\x02":
        raise SystemExit(f"{BASEMAP}: not an EQBM v2 file")
    at = 5

    def number() -> int:
        nonlocal at
        value = shift = 0
        while True:
            byte = raw[at]
            at += 1
            value |= (byte & 127) << shift
            if byte < 128:
                return value
            shift += 7

    def text() -> str:
        nonlocal at
        size = number()
        at += size
        return raw[at - size : at].decode()

    def layer():
        rings = []
        for _ in range(number()):
            steps = np.array([number() for _ in range(2 * number())], np.int64).reshape(-1, 2)
            rings.append(np.cumsum((steps >> 1) ^ -(steps & 1), axis=0))
        return rings

    layer()  # land
    rings = layer()
    layer()  # counties
    names = [(text(), text())[1] for _ in range(number())]
    towns = collections.defaultdict(list)
    for n in range(number()):
        towns[names[number()]].append(rings[n])
    return towns


def inside(points: np.ndarray, rings: list[np.ndarray]) -> np.ndarray:
    """Whether each point lies in the area of `rings` (even-odd rule)."""
    odd = np.zeros(len(points), bool)
    for ring in rings:
        a, b = ring, np.roll(ring, -1, axis=0)
        low, high = ring.min(0), ring.max(0)
        near = np.flatnonzero(((points >= low) & (points <= high)).all(1))
        x, y = points[near, 0][:, None], points[near, 1][:, None]
        with np.errstate(divide="ignore", invalid="ignore"):
            cross = a[:, 0] + (y - a[:, 1]) * (b[:, 0] - a[:, 0]) / (b[:, 1] - a[:, 1])
        hit = ((a[:, 1] > y) != (b[:, 1] > y)) & (x < cross)
        odd[near] ^= hit.sum(1) % 2 == 1
    return odd


def cwa():
    towns = townships()
    # A side of a township is coast when the ground 5 units (about 170 m) beyond it
    # belongs to no township. Sides on the edge of a map tile only close the ring.
    sides = []
    for name, rings in towns.items():
        for ring in rings:
            following = np.roll(ring, -1, axis=0)
            sides += [
                (name, a, b)
                for a, b in zip(ring, following)
                if (a != b).any() and not ((a == b) & (a % TILE == 0)).any()
            ]
    a = np.array([s[1] for s in sides], float)
    b = np.array([s[2] for s in sides], float)
    along = (b - a) / np.hypot(*(b - a).T)[:, None]
    across = np.stack([-along[:, 1], along[:, 0]], 1) * 5
    middle = (a + b) / 2
    left, right = np.zeros(len(sides), bool), np.zeros(len(sides), bool)
    for rings in towns.values():
        left |= inside(middle + across, rings)
        right |= inside(middle - across, rings)
    coast = collections.defaultdict(list)
    for (name, p, q), land in zip(sides, left & right):
        if land:
            continue
        zone = next((z[0] for z in CWA if name.startswith(tuple(z[3]))), None)
        if zone:
            line = np.array([p, q], float)
            lon = line[:, 0] / WORLD * 360 - 180
            lat = np.degrees(np.arctan(np.sinh(math.pi * (1 - 2 * line[:, 1] / WORLD))))
            west, east, south, north = TAIWAN
            if west < lon[0] < east and south < lat[0] < north:
                coast[zone].append(np.stack([lon, lat], 1))
    for key, name, english, _ in CWA:
        yield f"cwa-{key}", "TW", name, english, tidy(coast[key])


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("shape", type=pathlib.Path)
    shape = parser.parse_args().shape
    rows = ["# id\tcountry\tname\tname_en\tlines: lon lat in 0.001 degrees, then the steps from point to point"]
    zones = sorted(jma(shape), key=lambda z: z[0]) + list(cwa())
    if len(zones) != len(JMA) + len(CWA):
        raise SystemExit(f"{shape}: {len(zones) - len(CWA)} areas instead of {len(JMA)}")
    points = 0
    for key, country, name, english, lines in zones:
        if not lines:
            raise SystemExit(f"{key} has no coast")
        points += sum(map(len, lines))
        steps = (np.diff(line, axis=0, prepend=np.zeros((1, 2), np.int64)).ravel() for line in lines)
        rows.append("\t".join([key, country, name, english, ";".join(" ".join(map(str, s)) for s in steps)]))
        print(f"{key:14} {name} {english}: {len(lines)} lines, {sum(map(len, lines))} points")
    OUT.write_bytes(gzip.compress(("\n".join(rows) + "\n").encode(), 9, mtime=0))
    print(f"{OUT.name}: {OUT.stat().st_size / 1e3:.0f} kB, {len(zones)} areas, {points} points")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
