#!/usr/bin/env python3
"""Builds `data/tsunami/slab2.bin.gz` from the grids of Slab2 (Hayes et al., 2018).

Usage:
    python3 -I tool/data/tsunami/slab.py FOLDER

FOLDER holds the files `*_slab2_{dep,dip,str}_*.grd` of all slabs, as in
`strec/data/slabs` of https://github.com/usgs/strec. Needs numpy and netCDF4. What the
file holds is in `data/tsunami/README.md`; the reader is `crates/qn-tsunami/src/slab.rs`.
"""

from __future__ import annotations

import argparse
import gzip
import pathlib
import struct

import netCDF4
import numpy as np

ROOT = pathlib.Path(__file__).resolve().parents[3]
OUT = ROOT / "data" / "tsunami" / "slab2.bin.gz"

NODES_PER_DEGREE = 10
# Steps for one degree or kilometre: depth, strike, dip.
DEPTH_STEPS, STRIKE_STEPS, DIP_STEPS = 10, 1, 5


def read(path: pathlib.Path):
    with netCDF4.Dataset(path) as grid:
        x, y = np.asarray(grid["x"][:]), np.asarray(grid["y"][:])
        z = np.ma.filled(grid["z"][:], np.nan)
    every = round((1 / NODES_PER_DEGREE) / (x[1] - x[0]))
    west, south = x[0] * NODES_PER_DEGREE, y[0] * NODES_PER_DEGREE
    if abs(west - round(west)) > 1e-6 or abs(south - round(south)) > 1e-6:
        raise SystemExit(f"{path}: does not start at a node")
    return round(west), round(south), z[::every, ::every]


def plane(values, valid) -> bytes:
    """Differences from node to node, folded to be positive, low bytes then high bytes."""
    difference = np.diff(values[valid], prepend=0)
    folded = np.where(difference >= 0, 2 * difference, -2 * difference - 1).astype("<u2")
    return (folded & 255).astype(np.uint8).tobytes() + (folded >> 8).astype(np.uint8).tobytes()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("folder", type=pathlib.Path)
    folder = parser.parse_args().folder
    files = sorted(folder.glob("*_slab2_dep_*.grd"))
    if len(files) != 27:
        raise SystemExit(f"{folder}: {len(files)} slabs instead of 27")
    raw = b"QNSL" + struct.pack("<HHHHHH", 1, NODES_PER_DEGREE, DEPTH_STEPS, STRIKE_STEPS, DIP_STEPS, len(files))
    nodes = 0
    for file in files:
        west, south, z = read(file)
        strike, dip = (read(file.with_name(file.name.replace("_dep_", k)))[2] for k in ("_str_", "_dip_"))
        valid = np.isfinite(z) & np.isfinite(strike) & np.isfinite(dip)
        ny, nx = z.shape
        raw += file.name[:3].encode() + b"\0" + struct.pack("<iiHH", west, south, nx, ny)
        raw += np.packbits(valid).tobytes()
        for values, steps in ((np.maximum(-z, 0), DEPTH_STEPS), (strike, STRIKE_STEPS), (dip, DIP_STEPS)):
            level = np.rint(np.where(valid, values, 0) * steps).astype(np.int32)
            raw += plane(level, valid)
        nodes += int(valid.sum())
    OUT.write_bytes(gzip.compress(raw, 9, mtime=0))
    print(f"{OUT.name}: {OUT.stat().st_size / 1e3:.0f} kB, {len(files)} slabs, {nodes} nodes")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
