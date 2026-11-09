#!/usr/bin/env python3
"""ObsPy reference outputs for qn-picker's classic picker building blocks.

    python -I make_obspy_fixtures.py <fixtures dir>     (after make_station_fixtures.py)

obspy.signal.trigger.classic_sta_lta / recursive_sta_lta (the C versions),
trigger_onset and aic_simple, on
  * obspy/stalta_in.f64: 6000 samples at 100 Hz of numpy default_rng(1) noise
    with a Ricker at 20 s and a larger damped 4 Hz wavelet at 35 s, and
  * the first 6000 samples of station/EAH.i32 row Z (counts as float64; the P
    of the M5.0 is at ~56.5 s) - not stored again.
All arrays float64 LE; parameters in obspy/meta.json.
"""
import json
import os
import sys

import numpy as np
import obspy
from obspy.signal.trigger import aic_simple, classic_sta_lta, recursive_sta_lta, trigger_onset


def main():
    out = sys.argv[1]
    d = os.path.join(out, "obspy")
    os.makedirs(d, exist_ok=True)
    fs, n = 100.0, 6000
    rng = np.random.default_rng(1)
    t = np.arange(n) / fs
    x = rng.normal(size=n) * 10.0
    a = (np.pi * 5.0 * (t - 20.0)) ** 2
    x += 150.0 * (1 - 2 * a) * np.exp(-a)
    tt = t - 35.0
    x += np.where(tt >= 0, 400.0 * np.sin(2 * np.pi * 4.0 * tt) * np.exp(-np.clip(tt, 0, None) / 1.0), 0.0)
    x.astype("<f8").tofile(os.path.join(d, "stalta_in.f64"))
    meta = {"rate": fs, "n": n, "obspy": obspy.__version__, "files": {}}
    for nsta, nlta in [(50, 500)]:
        c = classic_sta_lta(x, nsta, nlta)
        r = recursive_sta_lta(x, nsta, nlta)
        c.astype("<f8").tofile(os.path.join(d, f"classic_{nsta}_{nlta}.f64"))
        r.astype("<f8").tofile(os.path.join(d, f"recursive_{nsta}_{nlta}.f64"))
        meta["files"][f"classic_{nsta}_{nlta}.f64"] = f"classic_sta_lta(stalta_in, {nsta}, {nlta})"
        meta["files"][f"recursive_{nsta}_{nlta}.f64"] = f"recursive_sta_lta(stalta_in, {nsta}, {nlta})"
    trig = {
        "classic_50_500": trigger_onset(classic_sta_lta(x, 50, 500), 3.0, 1.5).tolist(),
        "recursive_50_500": trigger_onset(recursive_sta_lta(x, 50, 500), 3.0, 1.5).tolist(),
        "classic_100_1000": trigger_onset(classic_sta_lta(x, 100, 1000), 2.5, 1.0).tolist(),
    }
    c100 = classic_sta_lta(x, 100, 1000)
    c100.astype("<f8").tofile(os.path.join(d, "classic_100_1000.f64"))
    meta["files"]["classic_100_1000.f64"] = "classic_sta_lta(stalta_in, 100, 1000)"
    meta["trigger"] = {"classic_50_500": [3.0, 1.5], "recursive_50_500": [3.0, 1.5], "classic_100_1000": [2.5, 1.0]}
    with open(os.path.join(d, "trigger.json"), "w") as f:
        json.dump(trig, f, indent=1)
    lo = 1500
    seg = x[lo:lo + 1000]
    seg.astype("<f8").tofile(os.path.join(d, "aic_in.f64"))
    aic_simple(seg).astype("<f8").tofile(os.path.join(d, "aic_out.f64"))
    meta["files"]["aic_in.f64"] = f"stalta_in[{lo}:{lo + 1000}] (Ricker onset near index 500)"
    meta["files"]["aic_out.f64"] = "aic_simple(aic_in); ends: k=1 drops the left term, k=n-1 the right; aic[-1]=aic[-2]"
    small = np.array([1.0, 2.0, 3.0])
    meta["aic_small"] = {"in": small.tolist(), "out": aic_simple(small).tolist()}

    sm = json.load(open(os.path.join(out, "station", "EAH.json")))
    z = np.fromfile(os.path.join(out, "station", "EAH.i32"), dtype="<i4").reshape(3, sm["n"])[0, :6000]
    z = z.astype(np.float64)
    classic_sta_lta(z, 50, 500).astype("<f8").tofile(os.path.join(d, "real_classic_50_500.f64"))
    recursive_sta_lta(z, 50, 500).astype("<f8").tofile(os.path.join(d, "real_recursive_50_500.f64"))
    meta["files"]["real_classic_50_500.f64"] = "classic_sta_lta(EAH.i32 row Z [:6000] as f64, 50, 500)"
    meta["files"]["real_recursive_50_500.f64"] = "recursive_sta_lta(EAH.i32 row Z [:6000] as f64, 50, 500)"
    with open(os.path.join(d, "meta.json"), "w") as f:
        json.dump(meta, f, indent=1)
    print(trig)


if __name__ == "__main__":
    main()
