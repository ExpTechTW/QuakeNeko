#!/usr/bin/env python3
"""Builds the depth packs `data/tsunami/gebco-2026-*.bin` from the GEBCO grid.

Usage:
    python3 -I tool/data/tsunami/depth.py GEBCO_2026.nc [--check POINTS.tsv]

The input is the 15 arc-second NetCDF file of https://www.gebco.net (7 GB). Needs
numpy, scipy and netCDF4. What the files hold is in `data/tsunami/README.md`; the
reader is `crates/qn-tsunami/src/pack.rs`.
"""

from __future__ import annotations

import argparse
import pathlib
import struct
import zlib

import netCDF4
import numpy as np
from scipy import ndimage

ROOT = pathlib.Path(__file__).resolve().parents[3]
OUT = ROOT / "data" / "tsunami"

# Cells per degree of the source.
FINE = 240

# name, cells per degree, cells on a side of a tile, west, east, south, north
PACKS = [
    ("gebco-2026-4min.bin", 15, 450, -180, 180, -90, 90),
    ("gebco-2026-1min-west-pacific.bin", 60, 600, 90, 180, -20, 60),
]

# A depth or height d is stored as round(asinh(d / SCALE) / STEP): steps of
# STEP * SCALE near 0, of STEP * d far from it.
SEA_STEP, SEA_SCALE = 0.01, 10.0
LAND_STEP, LAND_SCALE = 0.05, 10.0
LAND_TOP = 100.0

# Limits of the local roughness that part the residuals into streams.
CONTEXTS = [1, 2, 3, 4, 6, 8, 11, 14, 18, 24, 32, 48, 80]


def average(elevation, west: int, east: int, south: int, north: int, per_degree: int):
    """Share of sea, mean depth of the sea and mean height of the land of every cell."""
    k = FINE // per_degree
    i0, i1 = (west + 180) * FINE, (east + 180) * FINE
    nx, ny = (east - west) * per_degree, (north - south) * per_degree
    share = np.zeros((ny, nx), np.float32)
    sea = np.zeros((ny, nx), np.float32)
    land = np.zeros((ny, nx), np.float32)
    rows = 480 // k
    for r in range(0, ny, rows):
        n = min(rows, ny - r)
        j = (south + 90) * FINE + r * k
        z = elevation[j : j + n * k, i0:i1].astype(np.float32).reshape(n, k, nx, k)
        wet = z < 0
        count = wet.sum((1, 3))
        depth = -np.where(wet, z, 0).sum((1, 3))
        height = np.where(wet, 0, z).sum((1, 3))
        share[r : r + n] = count / (k * k)
        sea[r : r + n] = depth / np.maximum(count, 1)
        land[r : r + n] = height / np.maximum(k * k - count, 1)
    return share, sea, land


def open_straits(is_sea, share, elevation, west: int, south: int, per_degree: int) -> int:
    """Makes a cell with 3/8 to 1/2 of sea a cell of sea when the water in it joins
    two pieces of sea that do not touch around it. Changes `is_sea`."""
    k = FINE // per_degree
    ny, nx = is_sea.shape
    ring = [(0, 1), (1, 1), (1, 0), (1, -1), (0, -1), (-1, -1), (-1, 0), (-1, 1)]
    opened = []
    for j, i in np.argwhere((share >= 3 / 8) & ~is_sea):
        if not (0 < j < ny - 1 and 0 < i < nx - 1):
            continue
        around = [bool(is_sea[j + dj, i + di]) for dj, di in ring]
        if all(around):
            continue
        # Pieces of the ring that are sea and touch the cell with a side.
        start = around.index(False)
        pieces, piece = [], []
        for n in range(1, 9):
            at = (start + n) % 8
            if around[at]:
                piece.append(at)
            else:
                if any(p % 2 == 0 for p in piece):
                    pieces.append(piece)
                piece = []
        if len(pieces) < 2:
            continue
        j0 = (south + 90) * FINE + (j - 1) * k
        i0 = (west + 180) * FINE + (i - 1) * k
        water = elevation[j0 : j0 + 3 * k, i0 : i0 + 3 * k] < 0
        label, _ = ndimage.label(water)
        inside = set(np.unique(label[k : 2 * k, k : 2 * k])) - {0}
        reached = []
        for piece in pieces:
            found = set()
            for p in piece:
                dj, di = ring[p]
                found |= set(
                    np.unique(label[(1 + dj) * k : (2 + dj) * k, (1 + di) * k : (2 + di) * k])
                )
            reached.append(found & inside)
        if any(a & b for n, a in enumerate(reached) for b in reached[n + 1 :]):
            opened.append((j, i))
    for j, i in opened:
        is_sea[j, i] = True
    return len(opened)


def quantise(is_sea, sea, land):
    depth = np.maximum(np.rint(np.arcsinh(sea / SEA_SCALE) / SEA_STEP), 1)
    height = np.rint(np.arcsinh(np.minimum(land, LAND_TOP) / LAND_SCALE) / LAND_STEP)
    return np.where(is_sea, depth, -height).astype(np.int32)


def restore(level):
    return np.where(
        level > 0,
        np.sinh(level * SEA_STEP) * SEA_SCALE,
        np.sinh(level * LAND_STEP) * LAND_SCALE,
    )


def encode(level) -> bytes:
    """One tile: residuals of the median edge predictor, one stream for each class of
    roughness, then the residuals that do not fit into a byte."""
    west, south, corner = (np.zeros_like(level) for _ in range(3))
    west[:, 1:] = level[:, :-1]
    south[1:] = level[:-1]
    corner[1:, 1:] = level[:-1, :-1]
    # The first row is predicted from the west alone, the first column from the south.
    south[0] = corner[0] = west[0]
    west[1:, 0] = corner[1:, 0] = south[1:, 0]
    high, low = np.maximum(west, south), np.minimum(west, south)
    guess = np.where(corner >= high, low, np.where(corner <= low, high, west + south - corner))
    residual = level - guess
    folded = np.where(residual >= 0, 2 * residual, -2 * residual - 1)
    rough = np.digitize(np.abs(west - corner) + np.abs(south - corner), CONTEXTS)
    small = np.minimum(folded, 255).astype(np.uint8)
    streams = [small[rough == c].tobytes() for c in range(len(CONTEXTS) + 1)]
    escapes = residual[folded >= 255].astype("<i2").tobytes()
    raw = b"".join(struct.pack("<I", len(s)) for s in streams) + b"".join(streams) + escapes
    z = zlib.compressobj(9, zlib.DEFLATED, 15, 9, zlib.Z_FILTERED)
    return z.compress(raw) + z.flush()


def write(path, level, per_degree: int, tile: int, west: int, south: int) -> int:
    rows, cols = level.shape[0] // tile, level.shape[1] // tile
    tiles = [
        encode(level[r * tile : (r + 1) * tile, c * tile : (c + 1) * tile])
        for r in range(rows)
        for c in range(cols)
    ]
    head = b"QNDP" + struct.pack(
        "<HHHHH4f",
        1,
        per_degree,
        tile,
        cols,
        rows,
        SEA_STEP,
        SEA_SCALE,
        LAND_STEP,
        LAND_SCALE,
    )
    head += struct.pack("<ii", (west + 180) * per_degree, (south + 90) * per_degree)
    head += b"".join(struct.pack("<I", len(t)) for t in tiles)
    path.write_bytes(head + b"".join(tiles))
    return len(head) + sum(map(len, tiles))


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("grid", type=pathlib.Path)
    parser.add_argument("--check", type=pathlib.Path, help="also write cells for the test of the reader")
    args = parser.parse_args()
    elevation = netCDF4.Dataset(args.grid)["elevation"]
    elevation.set_auto_maskandscale(False)
    if elevation.shape != (180 * FINE, 360 * FINE):
        raise SystemExit(f"{args.grid}: not the global 15 arc-second grid")
    OUT.mkdir(parents=True, exist_ok=True)
    random = np.random.default_rng(2026)
    points = []
    for name, per_degree, tile, west, east, south, north in PACKS:
        share, sea, land = average(elevation, west, east, south, north, per_degree)
        is_sea = share >= 0.5
        opened = open_straits(is_sea, share, elevation, west, south, per_degree)
        level = quantise(is_sea, sea, land)
        size = write(OUT / name, level, per_degree, tile, west, south)
        back = restore(level)
        deep = is_sea & (sea >= 10)
        speed = np.sqrt(back[deep] / sea[deep]) - 1
        flat = is_sea & (sea < 10)
        print(
            f"{name}: {size / 1e6:.2f} MB, {level.shape[1]}x{level.shape[0]} cells, "
            f"{is_sea.mean():.1%} sea, {opened} cells opened\n"
            f"  long-wave speed, 10 m and deeper: error at most {np.abs(speed).max():.3%}, "
            f"rms {np.sqrt((speed**2).mean()):.3%}\n"
            f"  depth below 10 m: error at most {np.abs(back - sea)[flat].max():.3f} m"
        )
        rows = random.integers(0, level.shape[0], 400)
        cols = random.integers(0, level.shape[1], 400)
        for j, i in zip(rows, cols):
            depth = sea[j, i] if is_sea[j, i] else -min(land[j, i], LAND_TOP)
            points.append(f"{per_degree}\t{(west + 180) * per_degree + i}\t{(south + 90) * per_degree + j}\t{depth:.2f}")
    if args.check:
        args.check.write_text("# cells per degree, column from 180 W, row from 90 S, mean depth in GEBCO (m)\n" + "\n".join(points) + "\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
