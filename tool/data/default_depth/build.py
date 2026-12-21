#!/usr/bin/env python3
"""Builds `assets/depth/default_depth_0p5.csv.gz`, the default-depth grid.

The grid gives, for each 0.5 deg x 0.5 deg cell, the median depth of past
earthquakes there: the depth a locator holds an event at when its stations
cannot resolve the depth, in place of the conventional 33 km. The method is
the International Seismological Centre's (Bondar & Storchak 2011, GJI 186,
1220-1244, doi:10.1111/j.1365-246X.2011.05107.x): "the median of all depths
in the cell, provided there were at least five events in the cell and the
75-25 % quartile range was less than 100 km".

The events come from the USGS ANSS Comprehensive Catalog (ComCat, public
domain) through the USGS FDSN event service: earthquakes of magnitude 4.0 and
above, 1973-01-01 to 2026-01-01, worldwide, fetched one year at a time (a
year with more events than the service returns per query is fetched one month
at a time, a month one day at a time). Requests are sequential, with a pause
between them, and 429/5xx answers are retried with backoff. Every chunk is
cached as raw CSV under `--cache`, with a manifest; a rerun with a complete
cache does not touch the network and writes the same file, byte for byte.

Standard library only. Usage (from the repository root):

    python3 -I tool/data/default_depth/build.py --cache DIR

`--offline` fails instead of downloading when a chunk is missing from the
cache. See `assets/depth/README.md` for the filter rules and the output.
"""

from __future__ import annotations

import argparse
import csv
import datetime as dt
import gzip
import io
import json
import math
import os
import pathlib
import statistics
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parents[3]
DEFAULT_OUT = ROOT / "assets" / "depth" / "default_depth_0p5.csv.gz"

SERVICE = "https://earthquake.usgs.gov/fdsnws/event/1/"
USER_AGENT = "default-depth-grid-builder/1.0 (python urllib)"
# The service refuses a query matching more than 20000 events; split below
# this, so the count changing between the count and the query is harmless.
SPLIT_ABOVE = 18000
PAUSE_S = 1.0
RETRIES = 5
TIMEOUT_S = 180

START = dt.datetime(1973, 1, 1)
END = dt.datetime(2026, 1, 1)
MIN_MAGNITUDE = 4.0
EVENT_TYPE = "earthquake"

# Depths catalogues assign when they cannot resolve one (fixed or default):
# dropped within FIXED_TOL km.
FIXED_DEPTHS_KM = (0.0, 5.0, 10.0, 33.0, 35.0)
FIXED_TOL_KM = 0.05
# ComCat's CSV has no fixed-depth flag (the depth type is only in QuakeML and
# the GeoJSON detail). Two signs of a held depth it does carry: a depthError
# of exactly 0, and, among events without a depthError (mostly NEIC PDE
# solutions before 2015), depths at these round values, whose counts stand
# 2-50 times above the depths 1-2 km either side (geophysicist-assigned
# depths: 30 km 4613 events against about 280; 600 km 1412 against about 10).
ROUND_DEPTHS_KM = (15.0, 20.0, 25.0, 30.0) + tuple(50.0 * k for k in range(1, 16))
MAX_DEPTH_KM = 750.0

CELL_DEG = 0.5
N_LAT = int(round(180 / CELL_DEG))
N_LON = int(round(360 / CELL_DEG))
MIN_EVENTS = 5
MAX_IQR_KM = 100.0
SIZE_BUDGET = 1_000_000

COLUMNS = ("lat_center", "lon_center", "depth_km", "n", "iqr_km")
NEEDED = ("id", "time", "latitude", "longitude", "depth", "depthError", "mag", "type")


def log(msg: str) -> None:
    print(msg, file=sys.stderr, flush=True)


def iso(t: dt.datetime) -> str:
    return t.strftime("%Y-%m-%dT%H:%M:%S")


def base_params() -> dict[str, str]:
    return {
        "eventtype": EVENT_TYPE,
        "minmagnitude": f"{MIN_MAGNITUDE:.1f}",
    }


class Fetcher:
    """Sequential, polite HTTP GETs against the USGS event service only."""

    def __init__(self, offline: bool) -> None:
        self.offline = offline
        self.last = 0.0

    def get(self, method: str, params: dict[str, str]) -> bytes:
        if self.offline:
            raise SystemExit(f"--offline: {method} {params} is not cached")
        url = SERVICE + method + "?" + urllib.parse.urlencode(params)
        for attempt in range(RETRIES + 1):
            wait = PAUSE_S - (time.monotonic() - self.last)
            if wait > 0:
                time.sleep(wait)
            req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
            try:
                with urllib.request.urlopen(req, timeout=TIMEOUT_S) as resp:
                    body = resp.read()
                self.last = time.monotonic()
                return body
            except urllib.error.HTTPError as e:
                self.last = time.monotonic()
                if e.code == 204:  # no events
                    return b""
                if e.code not in (429, 500, 502, 503, 504) or attempt == RETRIES:
                    detail = e.read()[:300].decode("utf-8", "replace")
                    raise SystemExit(f"{url}: HTTP {e.code}: {detail}") from e
                retry_after = e.headers.get("Retry-After", "")
                backoff = float(retry_after) if retry_after.isdigit() else 5.0 * 2**attempt
                log(f"  HTTP {e.code}, retrying in {backoff:.0f} s")
                time.sleep(backoff)
            except (urllib.error.URLError, TimeoutError, ConnectionError) as e:
                self.last = time.monotonic()
                if attempt == RETRIES:
                    raise SystemExit(f"{url}: {e}") from e
                backoff = 5.0 * 2**attempt
                log(f"  {e}, retrying in {backoff:.0f} s")
                time.sleep(backoff)
        raise AssertionError("unreachable")

    def count(self, t0: dt.datetime, t1: dt.datetime) -> int:
        params = base_params() | {"format": "geojson", "starttime": iso(t0), "endtime": iso(t1)}
        body = json.loads(self.get("count", params))
        return int(body["count"])

    def query_csv(self, t0: dt.datetime, t1: dt.datetime) -> bytes:
        params = base_params() | {
            "format": "csv",
            "starttime": iso(t0),
            "endtime": iso(t1),
            "orderby": "time-asc",
        }
        return self.get("query", params)


def sub_ranges(t0: dt.datetime, t1: dt.datetime) -> list[tuple[dt.datetime, dt.datetime]]:
    """A year as its months, a month as its days, a day as its hours."""
    if (t1 - t0).days > 31:
        months = []
        t = t0
        while t < t1:
            n = dt.datetime(t.year + (t.month == 12), t.month % 12 + 1, 1)
            months.append((t, min(n, t1)))
            t = n
        return months
    step = dt.timedelta(days=1) if (t1 - t0) > dt.timedelta(days=1) else dt.timedelta(hours=1)
    out = []
    t = t0
    while t < t1:
        out.append((t, min(t + step, t1)))
        t += step
    return out


def fetch_leaves(
    fetcher: Fetcher, cache: pathlib.Path, t0: dt.datetime, t1: dt.datetime
) -> list[dict[str, object]]:
    """Downloads [t0, t1) into one or more cached CSV chunks."""
    n = fetcher.count(t0, t1)
    if n > SPLIT_ABOVE:
        log(f"  {iso(t0)} .. {iso(t1)}: {n} events, splitting")
        leaves: list[dict[str, object]] = []
        for a, b in sub_ranges(t0, t1):
            leaves += fetch_leaves(fetcher, cache, a, b)
        return leaves
    name = f"comcat_{t0:%Y%m%dT%H}_{t1:%Y%m%dT%H}.csv"
    body = fetcher.query_csv(t0, t1)
    tmp = cache / (name + ".part")
    tmp.write_bytes(body)
    os.replace(tmp, cache / name)
    rows = max(body.count(b"\n") - 1, 0)
    log(f"  {iso(t0)} .. {iso(t1)}: {rows} rows (count said {n})")
    return [
        {
            "start": iso(t0),
            "end": iso(t1),
            "file": name,
            "rows": rows,
            "fetched": dt.datetime.now(dt.timezone.utc).date().isoformat(),
        }
    ]


def download(cache: pathlib.Path, offline: bool) -> list[dict[str, object]]:
    """Every chunk 1973-2025, from the cache when it has them."""
    cache.mkdir(parents=True, exist_ok=True)
    manifest_path = cache / "manifest.json"
    manifest: dict[str, list[dict[str, object]]] = {}
    if manifest_path.is_file():
        manifest = json.loads(manifest_path.read_text())
    fetcher = Fetcher(offline)
    leaves: list[dict[str, object]] = []
    for year in range(START.year, END.year):
        key = str(year)
        cached = manifest.get(key)
        if cached and all((cache / str(leaf["file"])).is_file() for leaf in cached):
            leaves += cached
            continue
        log(f"{year}: downloading")
        got = fetch_leaves(fetcher, cache, dt.datetime(year, 1, 1), dt.datetime(year + 1, 1, 1))
        manifest[key] = got
        tmp = manifest_path.with_suffix(".part")
        tmp.write_text(json.dumps(manifest, indent=1, sort_keys=True))
        os.replace(tmp, manifest_path)
        leaves += got
    return leaves


def near(depth: float, values: tuple[float, ...]) -> bool:
    return any(abs(depth - f) <= FIXED_TOL_KM for f in values)


def parse_float(s: str | None) -> float | None:
    if s is None or s.strip() == "":
        return None
    try:
        v = float(s)
    except ValueError:
        return None
    return v if math.isfinite(v) else None


def read_events(cache: pathlib.Path, leaves: list[dict[str, object]]):
    """(lat, lon, depth) of the events kept, and the counts of the rules."""
    seen: set[str] = set()
    stats = {
        "rows": 0,
        "duplicate": 0,
        "not_earthquake_or_below_m4": 0,
        "no_coordinates_or_depth": 0,
        "fixed_depth_value": 0,
        "depth_error_zero": 0,
        "round_depth_without_depth_error": 0,
        "deeper_than_750km": 0,
        "no_depth_error_kept": 0,
        "used": 0,
    }
    events: list[tuple[float, float, float]] = []
    header: list[str] | None = None
    for leaf in leaves:
        text = (cache / str(leaf["file"])).read_text(encoding="utf-8", errors="replace")
        if not text.strip():
            continue
        reader = csv.DictReader(io.StringIO(text))
        if header is None:
            header = list(reader.fieldnames or [])
            missing = [c for c in NEEDED if c not in header]
            if missing:
                raise SystemExit(f"{leaf['file']}: the CSV lacks the columns {missing}")
        elif list(reader.fieldnames or []) != header:
            raise SystemExit(f"{leaf['file']}: columns differ from the first chunk's")
        for row in reader:
            stats["rows"] += 1
            eid = row["id"]
            if eid in seen:
                stats["duplicate"] += 1
                continue
            seen.add(eid)
            mag = parse_float(row["mag"])
            if row["type"] != EVENT_TYPE or mag is None or mag < MIN_MAGNITUDE:
                stats["not_earthquake_or_below_m4"] += 1
                continue
            lat, lon, depth = (parse_float(row[c]) for c in ("latitude", "longitude", "depth"))
            if lat is None or lon is None or depth is None or abs(lat) > 90 or abs(lon) > 180:
                stats["no_coordinates_or_depth"] += 1
                continue
            if near(depth, FIXED_DEPTHS_KM):
                stats["fixed_depth_value"] += 1
                continue
            depth_error = parse_float(row["depthError"])
            if depth_error is not None and depth_error == 0.0:
                stats["depth_error_zero"] += 1
                continue
            if depth_error is None and near(depth, ROUND_DEPTHS_KM):
                stats["round_depth_without_depth_error"] += 1
                continue
            if depth > MAX_DEPTH_KM:
                stats["deeper_than_750km"] += 1
                continue
            if depth_error is None:
                stats["no_depth_error_kept"] += 1
            stats["used"] += 1
            events.append((lat, lon, depth))
    return events, stats, header or []


def cell_of(lat: float, lon: float) -> tuple[int, int]:
    i = min(max(math.floor((lat + 90.0) / CELL_DEG), 0), N_LAT - 1)
    j = math.floor((lon + 180.0) / CELL_DEG) % N_LON
    return i, j


def grid(events: list[tuple[float, float, float]]):
    cells: dict[tuple[int, int], list[float]] = {}
    for lat, lon, depth in events:
        cells.setdefault(cell_of(lat, lon), []).append(depth)
    kept = []
    rejected = {"fewer_than_min_events": 0, "iqr_too_wide": 0}
    for (i, j), depths in sorted(cells.items()):
        if len(depths) < MIN_EVENTS:
            rejected["fewer_than_min_events"] += 1
            continue
        q1, _, q3 = statistics.quantiles(depths, n=4, method="inclusive")
        iqr = q3 - q1
        if iqr >= MAX_IQR_KM:
            rejected["iqr_too_wide"] += 1
            continue
        lat_c = -90.0 + CELL_DEG * (i + 0.5)
        lon_c = -180.0 + CELL_DEG * (j + 0.5)
        kept.append((lat_c, lon_c, statistics.median(depths), len(depths), iqr))
    return kept, len(cells), rejected


def render(kept, stats, leaves, header) -> bytes:
    retrieved = max((str(leaf["fetched"]) for leaf in leaves), default="unknown")
    fixed = ", ".join(f"{f:g}" for f in FIXED_DEPTHS_KM)
    round_ = ", ".join(f"{f:g}" for f in ROUND_DEPTHS_KM[:5]) + f", ..., {ROUND_DEPTHS_KM[-1]:g}"
    lines = [
        "# Default-depth grid, 0.5 deg x 0.5 deg: median depth of past earthquakes per cell",
        "# method: International Seismological Centre default depth grid; Bondar, I. and"
        " Storchak, D. (2011), Improved location procedures at the International Seismological"
        " Centre, Geophys. J. Int. 186, 1220-1244, doi:10.1111/j.1365-246X.2011.05107.x",
        "# source: USGS ANSS Comprehensive Catalog (ComCat), " + SERVICE + "query",
        f"# query: format=csv eventtype={EVENT_TYPE} minmagnitude={MIN_MAGNITUDE:.1f}"
        f" starttime={iso(START)} endtime={iso(END)} orderby=time-asc, worldwide,"
        " fetched in yearly (monthly, daily) time chunks, duplicates by id dropped",
        f"# retrieved: {retrieved}",
        f"# filter: drop depth within {FIXED_TOL_KM:g} km of {fixed} km (fixed or default"
        f" depths); the CSV has no fixed-depth flag, so drop depthError == 0 (held depth)"
        f" and, when depthError is missing, depth within {FIXED_TOL_KM:g} km of"
        f" {round_} km (geophysicist-assigned depths); drop depth > {MAX_DEPTH_KM:g} km",
        f"# events: {stats['rows']} rows, {stats['rows'] - stats['duplicate']} unique,"
        f" {stats['used']} used",
        f"# cell (i, j): lat [-90 + {CELL_DEG:g} i, -90 + {CELL_DEG:g} (i + 1)),"
        f" lon [-180 + {CELL_DEG:g} j, -180 + {CELL_DEG:g} (j + 1)); kept when"
        f" n >= {MIN_EVENTS} and iqr_km < {MAX_IQR_KM:g}",
        "# depth_km: median depth of the cell's events, km below sea level;"
        " iqr_km: Q75 - Q25 (linear interpolation between order statistics); n: events",
        f"# cells: {len(kept)}",
        "# licence: USGS ComCat, public domain (U.S. Government work)",
        "# built by: python3 -I tool/data/default_depth/build.py",
        ",".join(COLUMNS),
    ]
    for lat_c, lon_c, depth, n, iqr in kept:
        lines.append(f"{lat_c:.2f},{lon_c:.2f},{depth:.1f},{n},{iqr:.1f}")
    return ("\n".join(lines) + "\n").encode("ascii")


def gzip_deterministic(data: bytes) -> bytes:
    buf = io.BytesIO()
    with gzip.GzipFile(filename="", mode="wb", fileobj=buf, compresslevel=9, mtime=0) as gz:
        gz.write(data)
    return buf.getvalue()


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--cache", required=True, type=pathlib.Path, help="raw CSV chunk cache")
    ap.add_argument("--out", type=pathlib.Path, default=DEFAULT_OUT)
    ap.add_argument("--offline", action="store_true", help="never download")
    args = ap.parse_args()

    leaves = download(args.cache, args.offline)
    events, stats, header = read_events(args.cache, leaves)
    kept, occupied, rejected = grid(events)
    data = gzip_deterministic(render(kept, stats, leaves, header))
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_bytes(data)

    log(f"chunks: {len(leaves)}; columns: {','.join(header)}")
    for k, v in stats.items():
        log(f"  {k}: {v}")
    log(f"cells: {occupied} occupied, {len(kept)} kept; rejected {rejected}")
    log(f"{args.out}: {len(data)} bytes")
    if len(data) > SIZE_BUDGET:
        log(f"warning: larger than {SIZE_BUDGET} bytes")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
