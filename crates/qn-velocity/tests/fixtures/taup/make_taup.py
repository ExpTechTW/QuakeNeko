"""TauP first arrivals for the global tables' parity test.

Writes ``taup_first_arrivals.csv`` (next to this script, or the path given
as the first argument): ObsPy TauP's first P (phase group ``ttp``) and S
(``tts``) for a surface receiver in IASP91 and AK135, at source depths 0,
10, 33, 80, 150, 300 and 600 km and distances 0.5-30 degrees every 0.25
degrees plus 32.5-95 degrees every 2.5 degrees.

Core phases (PKP, PKiKP, PKIKP, SKS, SKIKS: any name with K) are left out,
as in the tables (``crates/qn-velocity/examples/iasp91_table.rs``): the
first arrival is the earliest of p, P, Pn, Pdiff (s, S, Sn, Sdiff). Beyond
about 82 degrees SKS comes before S; S is still the one written.

Columns: model, depth_km, delta_deg, p_s, p_phase, s_s, s_phase (times to
1 ms). See README.md for the command.
"""

import csv
import os
import sys

import obspy
from obspy.taup import TauPyModel

DEPTHS_KM = [0.0, 10.0, 33.0, 80.0, 150.0, 300.0, 600.0]
DELTAS_DEG = [0.5 + 0.25 * i for i in range(119)] + [32.5 + 2.5 * i for i in range(26)]
MODELS = [("IASP91", "iasp91"), ("AK135", "ak135")]


def first(model, phases, depth, delta):
    """The earliest arrival of ``phases`` without core phases: (time, name)."""
    arrivals = model.get_travel_times(
        source_depth_in_km=depth,
        distance_in_degree=delta,
        phase_list=phases,
        receiver_depth_in_km=0.0,
    )
    best = None
    for a in arrivals:
        if "K" in a.name:
            continue
        if best is None or a.time < best.time:
            best = a
    if best is None:
        return ("", "")
    return ("%.3f" % best.time, best.name)


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else os.path.join(
        os.path.dirname(os.path.abspath(__file__)), "taup_first_arrivals.csv"
    )
    with open(out, "w", newline="") as f:
        f.write("# ObsPy %s TauP, written by make_taup.py\n" % obspy.__version__)
        w = csv.writer(f, lineterminator="\n")
        w.writerow(["model", "depth_km", "delta_deg", "p_s", "p_phase", "s_s", "s_phase"])
        for name, taup_name in MODELS:
            model = TauPyModel(model=taup_name)
            for depth in DEPTHS_KM:
                for delta in DELTAS_DEG:
                    p, p_name = first(model, ["ttp"], depth, delta)
                    s, s_name = first(model, ["tts"], depth, delta)
                    w.writerow([name, "%g" % depth, "%g" % delta, p, p_name, s, s_name])


if __name__ == "__main__":
    main()
