#!/usr/bin/env python3
"""Rebuild assets/map/basemap.bin (`EQBM` v2) with global + East Asia coastlines.

Preserves the existing high-resolution Taiwan township/county layers and reverse-
geocoding metadata byte-for-byte, and replaces the narrow East Asia `land` layer
with Natural Earth 50m global land plus Natural Earth 10m minor islands in East
Asia (so Japan, Hachijojima, Izu/Ogasawara, Ryukyu, and worldwide earthquakes
all render with crisp offline coastlines in `qn-report`).
"""

from __future__ import annotations

import json
import math
import pathlib
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parents[2]
BASEMAP_PATH = ROOT / "assets" / "map" / "basemap.bin"

NE_50M_LAND_URL = "https://raw.githubusercontent.com/nvkelso/natural-earth-vector/master/geojson/ne_50m_land.geojson"
NE_10M_ISLANDS_URL = "https://raw.githubusercontent.com/nvkelso/natural-earth-vector/master/geojson/ne_10m_minor_islands.geojson"

WORLD = 1_048_576.0
# Taiwan + Penghu + Kinmen + Matsu + Green/Orchid islands are already drawn at
# z8 resolution by `counties` + `towns`; skip coarse NE polygons strictly inside
# this box to avoid double coastlines around Taiwan.
TW_LON_MIN, TW_LON_MAX = 118.0, 122.35
TW_LAT_MIN, TW_LAT_MAX = 21.7, 26.45

# Include 10m minor islands across East Asia / Western Pacific (Ryukyu, Izu,
# Hachijojima, Ogasawara, Japan, Korea, N. Philippines).
EA_LON_MIN, EA_LON_MAX = 115.0, 150.0
EA_LAT_MIN, EA_LAT_MAX = 18.0, 47.0


def fetch_json(url: str) -> dict:
    req = urllib.request.Request(url, headers={"User-Agent": "QuakeNeko-basemap-builder/1.0"})
    with urllib.request.urlopen(req, timeout=30) as resp:
        return json.loads(resp.read())


def ll_to_world(lon: float, lat: float) -> tuple[int, int]:
    x = int(round((lon + 180.0) / 360.0 * WORLD))
    x = max(0, min(int(WORLD), x))
    lat_c = max(-85.0, min(85.0, lat))
    s = math.sin(math.radians(lat_c))
    y = int(round((0.5 - math.log((1.0 + s) / (1.0 - s)) / (4.0 * math.pi)) * WORLD))
    y = max(0, min(int(WORLD), y))
    return x, y


def zigzag(v: int) -> int:
    return (v << 1) if v >= 0 else ((-v) << 1) - 1


def write_varint(v: int, out: bytearray) -> None:
    while v >= 0x80:
        out.append((v & 0x7F) | 0x80)
        v >>= 7
    out.append(v)


def extract_taiwan_tail(raw: bytes) -> bytes:
    """Return the exact `towns + counties + town_names` tail of an EQBM v2 file."""
    if raw[:4] != b"EQBM" or raw[4] != 2:
        raise ValueError("Existing basemap.bin is not EQBM v2")
    pos = 5

    def read_varint() -> int:
        nonlocal pos
        out = 0
        shift = 0
        while True:
            b = raw[pos]
            pos += 1
            out |= (b & 0x7F) << shift
            if not (b & 0x80):
                return out
            shift += 7

    # Skip layer 0 (`land`)
    n_rings = read_varint()
    for _ in range(n_rings):
        n_pts = read_varint()
        for _ in range(n_pts * 2):
            read_varint()
    return raw[pos:]


def ring_bbox_ll(coords: list[list[float]]) -> tuple[float, float, float, float]:
    lons = [p[0] for p in coords]
    lats = [p[1] for p in coords]
    return min(lons), max(lons), min(lats), max(lats)


def inside_taiwan(coords: list[list[float]]) -> bool:
    lo_lon, hi_lon, lo_lat, hi_lat = ring_bbox_ll(coords)
    return (
        lo_lon >= TW_LON_MIN
        and hi_lon <= TW_LON_MAX
        and lo_lat >= TW_LAT_MIN
        and hi_lat <= TW_LAT_MAX
    )


def in_east_asia(coords: list[list[float]]) -> bool:
    lo_lon, hi_lon, lo_lat, hi_lat = ring_bbox_ll(coords)
    return (
        hi_lon >= EA_LON_MIN
        and lo_lon <= EA_LON_MAX
        and hi_lat >= EA_LAT_MIN
        and lo_lat <= EA_LAT_MAX
    )


def encode_ring_pts(coords: list[list[float]]) -> list[tuple[int, int]] | None:
    # GeoJSON rings repeat the closing vertex; EQBM stores open rings.
    raw_pts = coords[:-1] if len(coords) > 1 and coords[0] == coords[-1] else coords
    dedup: list[tuple[int, int]] = []
    for lon, lat in raw_pts:
        pt = ll_to_world(lon, lat)
        if not dedup or dedup[-1] != pt:
            dedup.append(pt)
    if len(dedup) > 1 and dedup[0] == dedup[-1]:
        dedup.pop()
    if len(dedup) < 3:
        return None
    # Guard against any antimeridian wrap artifacts.
    for a, b in zip(dedup, dedup[1:] + dedup[:1]):
        if abs(a[0] - b[0]) > WORLD * 0.45:
            return None
    return dedup


def collect_rings(gj: dict, *, only_east_asia: bool = False) -> list[list[tuple[int, int]]]:
    rings: list[list[tuple[int, int]]] = []
    for feat in gj.get("features", []):
        geom = feat.get("geometry") or {}
        gtype = geom.get("type")
        polys = (
            [geom["coordinates"]]
            if gtype == "Polygon"
            else geom["coordinates"]
            if gtype == "MultiPolygon"
            else []
        )
        for poly in polys:
            if not poly:
                continue
            outer = poly[0]
            if inside_taiwan(outer):
                continue
            if only_east_asia and not in_east_asia(outer):
                continue
            for ring in poly:
                pts = encode_ring_pts(ring)
                if pts is not None:
                    rings.append(pts)
    return rings


def main() -> None:
    tail = extract_taiwan_tail(BASEMAP_PATH.read_bytes())

    print("Downloading Natural Earth 50m global land...")
    ne50 = fetch_json(NE_50M_LAND_URL)
    rings = collect_rings(ne50, only_east_asia=False)
    print(f"  50m global rings: {len(rings)}")

    print("Downloading Natural Earth 10m minor islands (East Asia)...")
    ne10 = fetch_json(NE_10M_ISLANDS_URL)
    ea_rings = collect_rings(ne10, only_east_asia=True)
    print(f"  10m East Asia minor islands: {len(ea_rings)}")
    rings.extend(ea_rings)

    out = bytearray(b"EQBM\x02")
    write_varint(len(rings), out)
    for r in rings:
        write_varint(len(r), out)
        px = py = 0
        for x, y in r:
            write_varint(zigzag(x - px), out)
            write_varint(zigzag(y - py), out)
            px, py = x, y
    out.extend(tail)

    BASEMAP_PATH.write_bytes(bytes(out))
    print(
        f"Wrote {BASEMAP_PATH} ({len(out):,} bytes = {len(out) / 1024:.1f} KiB, "
        f"{len(rings)} land rings, {sum(len(r) for r in rings):,} vertices)"
    )


if __name__ == "__main__":
    main()
