"""TauP depth phases for the depth-phase table's parity test.

Writes ``taup_depth_phases.csv`` (next to this script, or the path given as
the first argument): ObsPy TauP's travel times in AK135 of P (the first
arrival of the phase "P"), pP and sP for a receiver at the surface, at
source depths 10, 33, 80, 150, 300 and 600 km and distances 25-95 degrees
every 2.5 degrees.

Where TauP lists several arrivals of a phase (the upper mantle's
triplications, or two equal ones at a branch's end), the earliest is
written, as the table holds; a phase TauP does not list is left empty.

Columns: depth_km, delta_deg, p_s, pp_s, sp_s (times to 1 ms). See
README.md for the command.
"""

import csv
import os
import sys

import obspy
from obspy.taup import TauPyModel

DEPTHS_KM = [10.0, 33.0, 80.0, 150.0, 300.0, 600.0]
DELTAS_DEG = [25.0 + 2.5 * i for i in range(29)]
PHASES = ["P", "pP", "sP"]


def earliest(arrivals, name):
    """The earliest arrival called ``name``, to 1 ms, or "" for none."""
    times = [a.time for a in arrivals if a.name == name]
    return "%.3f" % min(times) if times else ""


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else os.path.join(
        os.path.dirname(os.path.abspath(__file__)), "taup_depth_phases.csv"
    )
    model = TauPyModel(model="ak135")
    with open(out, "w", newline="") as f:
        f.write(
            "# ObsPy %s TauP ak135, written by make_depth_phases.py\n" % obspy.__version__
        )
        w = csv.writer(f, lineterminator="\n")
        w.writerow(["depth_km", "delta_deg", "p_s", "pp_s", "sp_s"])
        for depth in DEPTHS_KM:
            for delta in DELTAS_DEG:
                arrivals = model.get_travel_times(
                    source_depth_in_km=depth,
                    distance_in_degree=delta,
                    phase_list=PHASES,
                    receiver_depth_in_km=0.0,
                )
                w.writerow(
                    ["%g" % depth, "%g" % delta]
                    + [earliest(arrivals, name) for name in PHASES]
                )


if __name__ == "__main__":
    main()
