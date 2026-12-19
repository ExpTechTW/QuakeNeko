"""Sample JMA's official station-height travel-time tables for
tests/jma_parity.rs: writes jma_elevation.csv next to this script.

usage: python -I make_jma_elevation.py <directory with the JMA zips>

The zips are read as data (zipfile), never extracted or executed:
tjma2001h.zip (JMA2001A, heights +0.0 to +3.9 km and -0.1 to -4.0 km) and
tjma2020a/b/c.zip (JMA2020A/B/C, sea-floor depths 0 to -8 km).
"""

import os
import sys
import zipfile

# (model, zip, member, station height m)
TABLES = [
    ("JMA2001A", "tjma2001h.zip", "tjma2001h/tjma2001h.+00500", 500),
    ("JMA2001A", "tjma2001h.zip", "tjma2001h/tjma2001h.+01000", 1000),
    ("JMA2001A", "tjma2001h.zip", "tjma2001h/tjma2001h.+02000", 2000),
    ("JMA2001A", "tjma2001h.zip", "tjma2001h/tjma2001h.-00500", -500),
] + [
    (f"JMA2020{m.upper()}", f"tjma2020{m}.zip", f"tjma2020{m}/tjma2020{m}.-0{h}000", -h * 1000)
    for m in "abc"
    for h in (1, 3, 6)
]
DEPTHS = [0, 4, 10, 20, 40, 60, 100, 150, 200, 300, 400, 600]
DISTANCES = [0, 6, 10, 20, 30, 50, 75, 100, 150, 200, 300, 400, 500, 700, 1000, 1500, 2000]


def rows(text):
    """{(depth, distance): (p, s)} of one JMA table (`P tp S ts depth dist`)."""
    out = {}
    for line in text.splitlines():
        f = line.split()
        if not f:
            continue
        assert len(f) == 6 and f[0] == "P" and f[2] == "S", line
        out[(float(f[4]), float(f[5]))] = (f[1], f[3])
    return out


def main():
    src = sys.argv[1]
    here = os.path.dirname(os.path.abspath(__file__))
    lines = ["model,elevation_m,depth_km,distance_km,p_s,s_s"]
    for model, zp, member, height in TABLES:
        with zipfile.ZipFile(os.path.join(src, zp)) as z:
            table = rows(z.read(member).decode("ascii"))
        for d in DEPTHS:
            for x in DISTANCES:
                p, s = table[(float(d), float(x))]
                lines.append(f"{model},{height},{d},{x},{p},{s}")
    with open(os.path.join(here, "jma_elevation.csv"), "w", newline="\n") as f:
        f.write("\n".join(lines) + "\n")
    print(len(lines) - 1, "rows")


main()
