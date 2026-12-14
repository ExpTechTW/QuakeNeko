#!/usr/bin/env python3
"""Builds `data/stations-global.tsv.gz` from global FDSN station services.

Includes both currently active and historically retired stations so QuakeNeko
can resolve coordinates and search worldwide stations offline after a one-time
download from GitHub. Other configured FDSN sources always take priority over
this baseline catalog at runtime.

Usage:
    python3 tool/data/build_station_catalog.py
"""

from __future__ import annotations

import gzip
import pathlib
import sys
import urllib.request

SOURCES = [
    ("EarthScope", "https://service.earthscope.org/fdsnws/station/1/query?level=station&format=text"),
    ("GEOFON", "https://geofon.gfz.de/fdsnws/station/1/query?level=station&format=text"),
]

ROOT = pathlib.Path(__file__).resolve().parents[2]
OUT = ROOT / "data" / "stations-global.tsv.gz"


def fetch_text(name: str, url: str) -> str:
    req = urllib.request.Request(
        url,
        headers={
            "Accept-Encoding": "gzip",
            "User-Agent": "QuakeNeko-StationCatalogBuilder/1",
        },
    )
    with urllib.request.urlopen(req, timeout=60) as resp:
        raw = resp.read()
        if resp.headers.get("Content-Encoding") == "gzip":
            raw = gzip.decompress(raw)
        print(f"fetched {name}: {len(raw) / 1024:.0f} KB", file=sys.stderr)
        return raw.decode("utf-8", errors="replace")


def parse_year(ts: str) -> str:
    s = ts.strip()
    if len(s) >= 4 and s[:4].isdigit():
        return s[:4]
    return ""


def main() -> int:
    # Keyed by (net, sta) -> (rank_tuple, lat, lon, elev, name, active, end_year)
    # Prefer active (empty end_time) over retired, then newer end_time, then newer start_time.
    merged: dict[tuple[str, str], tuple[tuple[int, str, str], float, float, float, str, int, str]] = {}

    for source_name, url in SOURCES:
        text = fetch_text(source_name, url)
        for line in text.splitlines():
            if not line or line.startswith("#"):
                continue
            parts = line.split("|")
            if len(parts) < 6:
                continue
            net = parts[0].strip()
            sta = parts[1].strip()
            if not net or not sta:
                continue
            # Skip synthetic demo network `SY`.
            if net == "SY":
                continue
            try:
                lat = float(parts[2].strip())
                lon = float(parts[3].strip())
                elev = float(parts[4].strip()) if parts[4].strip() else 0.0
            except ValueError:
                continue
            if not (-90.0 <= lat <= 90.0 and -180.0 <= lon <= 180.0):
                continue
            name = " ".join(parts[5].replace("\t", " ").split())
            start = parts[6].strip() if len(parts) > 6 else ""
            end = parts[7].strip() if len(parts) > 7 else ""
            active = 1 if (not end or end.startswith("2599") or end.startswith("2999")) else 0
            end_year = "" if active else parse_year(end)
            rank = (active, "9999" if active else end, start)
            key = (net, sta)
            prev = merged.get(key)
            if prev is None or rank > prev[0] or (rank == prev[0] and not prev[4] and name):
                merged[key] = (rank, lat, lon, elev, name, active, end_year)

    OUT.parent.mkdir(parents=True, exist_ok=True)
    rows = []
    rows.append("#net\tsta\tlat\tlon\telev\tname\tactive\tend\n")
    active_count = 0
    for (net, sta) in sorted(merged.keys()):
        _, lat, lon, elev, name, active, end_year = merged[(net, sta)]
        if active:
            active_count += 1
        elev_str = f"{elev:.1f}".rstrip("0").rstrip(".")
        rows.append(f"{net}\t{sta}\t{lat:.4f}\t{lon:.4f}\t{elev_str}\t{name}\t{active}\t{end_year}\n")

    payload = "".join(rows).encode("utf-8")
    with gzip.GzipFile(OUT, mode="wb", compresslevel=9, mtime=0) as gz:
        gz.write(payload)

    gz_size = OUT.stat().st_size
    print(
        f"wrote {OUT}: {len(merged):,} unique stations ({active_count:,} active, {len(merged) - active_count:,} retired), "
        f"raw={len(payload) / 1024:.0f} KB, gz={gz_size / 1024:.0f} KB"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
