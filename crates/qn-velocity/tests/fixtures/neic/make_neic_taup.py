"""TauP first arrivals through the NEIC regional models, for
tests/neic_parity.rs.

Writes ``neic_taup_first_arrivals.csv`` (next to this script, or the path
given as the first argument). Run from the repository root: each model's
velocity profile, ``assets/traveltime/regional/<region>/<model>.mod.gz``
(NEIC's ``.mod`` format: index, radius km, density, vpv, vph, vsv, vsh,
eta, Q), is read as data, turned into a TauP ``.nd`` file (depth =
6371 km - radius, vpv, vsv, density; linear between rows, discontinuities
as repeated depths) in a temporary directory and built with
``obspy.taup.taup_create.build_taup_model``.

The first P is the earliest of p, P, Pg, Pn, Pdiff and the first S of s, S,
Sg, Sn, Sdiff (no core phases), for a receiver at the surface, at source
depths and distances that are nodes of the regional tables, so the test
reads the tables without interpolating.

Columns: model, depth_km, distance_km, p_s, p_phase, s_s, s_phase (times to
1 ms). See README.md for the command.
"""

import csv
import gzip
import math
import os
import sys
import tempfile

import obspy
from obspy.taup import TauPyModel
from obspy.taup.taup_create import build_taup_model

MODELS = [
    ("NEIC WUS", "assets/traveltime/regional/usa/wus.mod.gz"),
    ("NEIC CUS", "assets/traveltime/regional/usa/cus.mod.gz"),
    ("NEIC OGS", "assets/traveltime/regional/usa/ogs.mod.gz"),
    ("NEIC CIA", "assets/traveltime/regional/italy/cia.mod.gz"),
]
DEPTHS_KM = [0, 6, 10, 20, 30, 50, 100, 200, 400, 600]
DISTANCES_KM = [10, 20, 30, 50, 70, 100, 150, 200, 300, 400, 500, 700, 1000, 1300, 1600, 2000]
RADIUS_KM = 6371.0
KM_PER_DEG = RADIUS_KM * math.pi / 180.0
P_PHASES = ["p", "P", "Pg", "Pn", "Pdiff"]
S_PHASES = ["s", "S", "Sg", "Sn", "Sdiff"]


def nd_text(path):
    """The ``.nd`` text of a NEIC ``.mod.gz`` file."""
    with gzip.open(path, "rt", encoding="ascii") as f:
        lines = [l.split() for l in f if l.strip()]
    n = int(lines[0][1])
    rows = lines[1 : 1 + n]
    assert all(len(r) == 10 for r in rows), path
    assert float(rows[-1][1]) == RADIUS_KM, path
    out = []
    for r in reversed(rows):
        depth = round(RADIUS_KM - float(r[1]), 6)
        rho, vpv, vsv = float(r[2]), float(r[3]), float(r[5])
        out.append("%.6f %.4f %.4f %.4f" % (depth, vpv, vsv, rho))
    return "\n".join(out) + "\n"


def first(model, phases, depth, distance_km):
    """The earliest arrival of ``phases``: (time, name)."""
    arrivals = model.get_travel_times(
        source_depth_in_km=depth,
        distance_in_degree=distance_km / KM_PER_DEG,
        phase_list=phases,
        receiver_depth_in_km=0.0,
    )
    best = min(arrivals, key=lambda a: a.time, default=None)
    if best is None:
        return ("", "")
    return ("%.3f" % best.time, best.name)


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else os.path.join(
        os.path.dirname(os.path.abspath(__file__)), "neic_taup_first_arrivals.csv"
    )
    with tempfile.TemporaryDirectory() as tmp, open(out, "w", newline="") as f:
        f.write("# ObsPy %s TauP, written by make_neic_taup.py\n" % obspy.__version__)
        w = csv.writer(f, lineterminator="\n")
        w.writerow(["model", "depth_km", "distance_km", "p_s", "p_phase", "s_s", "s_phase"])
        for name, path in MODELS:
            stem = os.path.basename(path).split(".")[0]
            nd = os.path.join(tmp, stem + ".nd")
            with open(nd, "w") as g:
                g.write(nd_text(path))
            build_taup_model(nd, output_folder=tmp, verbose=False)
            model = TauPyModel(model=os.path.join(tmp, stem + ".npz"))
            for depth in DEPTHS_KM:
                for x in DISTANCES_KM:
                    p, p_name = first(model, P_PHASES, depth, x)
                    s, s_name = first(model, S_PHASES, depth, x)
                    w.writerow([name, depth, x, p, p_name, s, s_name])


if __name__ == "__main__":
    main()
