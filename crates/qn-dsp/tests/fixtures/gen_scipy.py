"""Generates scipy_obspy.json: reference outputs of scipy / numpy / ObsPy for
qn-dsp's parity tests. Run from a scratch directory outside the repo:

    python -I gen_scipy.py <out.json>

Inputs are built from `sig(n)` below, which the Rust tests reproduce
(tests/common/mod.rs), so only outputs are stored.
"""
import json
import math
import sys

import numpy as np
import obspy
import scipy
import scipy.integrate
import scipy.signal as ss
from obspy import Trace
from obspy.core.inventory.response import Response
from obspy.signal.invsim import cosine_taper
from obspy.signal.util import _npts2nfft


def sig(n):
    """Sinusoids, a step at n//3, integer pseudo-noise and an offset."""
    return np.array([
        math.sin(0.05 * i) + 0.3 * math.cos(0.31 * i + 0.2)
        + (0.5 if i >= n // 3 else 0.0)
        + 0.1 * (((i * 7919) % 101) / 50.0 - 1.0) + 2.0
        for i in range(n)
    ])


def rows(a):
    return [[float(v) for v in r] for r in np.atleast_2d(a)]


def rows15(a):
    return [[r15(v) for v in r] for r in np.atleast_2d(a)]


def r15(v):
    """Rounded to 15 significant digits (keeps the fixture small)."""
    return float("%.15g" % v)


def flt(a):
    return [r15(v) for v in np.asarray(a).ravel()]


out = {"versions": {"scipy": scipy.__version__, "numpy": np.__version__, "obspy": obspy.__version__}}

# Butterworth designs.
cases = []
for fs in (20.0, 100.0):
    bands = [("lowpass", [0.1]), ("lowpass", [0.45 * fs]), ("highpass", [0.05]), ("highpass", [5.0]),
             ("bandpass", [0.5, 8.0]), ("bandpass", [1.0, 0.4 * fs]), ("bandstop", [1.0, 5.0])]
    for order in (1, 2, 3, 4, 5, 8):
        for btype, f in bands:
            wn = f[0] if len(f) == 1 else f
            sos = ss.butter(order, wn, btype=btype, output="sos", fs=fs)
            cases.append({"order": order, "btype": btype, "f": f, "fs": fs, "sos": rows15(sos)})
# A band symmetric about fs/4 makes the poles mirror images, so zpk2sos's
# pairing ties and its choice depends on last-bit rounding: only the overall
# response is comparable there ("tie": true).
for order in (2, 4, 8):
    sos = ss.butter(order, [1.0, 9.0], btype="bandpass", output="sos", fs=20.0)
    cases.append({"order": order, "btype": "bandpass", "f": [1.0, 9.0], "fs": 20.0, "sos": rows15(sos), "tie": True})
out["butter"] = cases

# Filtering.
x = sig(200)
filters = []
for order, btype, f, fs in [(4, "bandpass", [1.0, 10.0], 100.0), (2, "highpass", [0.5], 50.0),
                            (5, "lowpass", [2.0], 20.0), (3, "bandstop", [2.0, 6.0], 50.0)]:
    wn = f[0] if len(f) == 1 else f
    sos = ss.butter(order, wn, btype=btype, output="sos", fs=fs)
    zi = ss.sosfilt_zi(sos)
    y_zi, _ = ss.sosfilt(sos, x, zi=zi * x[0])
    c = {"order": order, "btype": btype, "f": f, "fs": fs, "sos": rows(sos), "zi": rows(zi),
         "sosfilt": flt(ss.sosfilt(sos, x)), "sosfiltfilt": flt(ss.sosfiltfilt(sos, x))}
    if not filters:
        c["sosfilt_zi_x0"] = flt(y_zi)
        c["sosfiltfilt_pad10"] = flt(ss.sosfiltfilt(sos, x, padlen=10))
    filters.append(c)
out["filters"] = {"n": 200, "cases": filters}

# Windows.
wins = []
for name, spec in [("rectangular", "boxcar"), ("hann", "hann"), ("hamming", "hamming"),
                   ("blackman", "blackman"), ("tukey0.25", ("tukey", 0.25)), ("tukey0.5", ("tukey", 0.5))]:
    wins.append({"name": name, "periodic16": flt(ss.get_window(spec, 16, fftbins=True)),
                 "symmetric15": flt(ss.get_window(spec, 15, fftbins=False))})
out["windows"] = wins

# ObsPy Trace.taper and cosine_taper.
tapers = []
for n in (40, 41, 7):
    for p in (0.05, 0.1, 0.3, 0.5):
        for kind in ("hann", "cosine"):
            tr = Trace(data=np.ones(n))
            tr.taper(max_percentage=p, type=kind)
            tapers.append({"n": n, "p": p, "kind": kind, "w": flt(tr.data)})
out["taper"] = tapers
ct = []
for n in (40, 41, 10, 2):
    for p in (0.05, 0.1, 0.5, 1.0):
        for half in (True, False):
            for sac in (True, False):
                try:
                    w = cosine_taper(n, p, halfcosine=half, sactaper=sac)
                except Exception:
                    continue
                ct.append({"n": n, "p": p, "halfcosine": half, "sactaper": sac, "w": flt(w)})
out["cosine_taper"] = ct

# Calculus.
x50 = sig(50)
out["calculus"] = {"n": 50, "dt": 0.1,
                   "cumulative_trapezoid": flt(scipy.integrate.cumulative_trapezoid(x50, dx=0.1, initial=0)),
                   "gradient": flt(np.gradient(x50, 0.1))}

# Welch and spectrogram.
x3k = sig(3000)
welch = []
for cfg in [dict(nperseg=256, noverlap=None, nfft=None, window="hann", detrend="constant", scaling="density", average="mean"),
            dict(nperseg=200, noverlap=50, nfft=256, window="hamming", detrend="linear", scaling="spectrum", average="median"),
            dict(nperseg=128, noverlap=100, nfft=None, window=("tukey", 0.25), detrend=False, scaling="density", average="mean")]:
    f, p = ss.welch(x3k, fs=50.0, **cfg)
    c = dict(cfg)
    c["window"] = "tukey0.25" if isinstance(cfg["window"], tuple) else cfg["window"]
    welch.append({"cfg": c, "df": float(f[1] - f[0]), "psd": flt(p)})
out["welch"] = {"n": 3000, "fs": 50.0, "cases": welch}
x800 = sig(800)
f, t, sxx = ss.spectrogram(x800, fs=100.0, window="hann", nperseg=64, noverlap=32, detrend="constant",
                           scaling="density", mode="psd")
out["spectrogram"] = {"n": 800, "fs": 100.0, "nperseg": 64, "noverlap": 32, "t": flt(t), "f": flt(f),
                      "db_time_freq": rows15(10 * np.log10(sxx.T))}

# Response removal (one PAZ stage, overall gain = stage gain).
out["npts2nfft"] = [[n, _npts2nfft(n)] for n in (1, 2, 99, 100, 2503, 2509, 2600, 3001, 4999, 7919, 10007)]


def paz_case(name, zeros, poles, a0, gain, units, hertz=False):
    return {"name": name, "zeros": [[z.real, z.imag] for z in zeros], "poles": [[p.real, p.imag] for p in poles],
            "a0": a0, "gain": gain, "units": units, "hertz": hertz}


def norm_a0(zeros, poles, f, hertz=False):
    s = 1j * f if hertz else 2j * math.pi * f
    h = np.prod([s - z for z in zeros]) / np.prod([s - p for p in poles])
    return float(1 / abs(h))


synthetic_z = [0j, 0j]
synthetic_p = [-0.444 + 0.444j, -0.444 - 0.444j, -40.0 + 0j]
sts2_z = [0j, 0j]
sts2_p = [-0.037004 + 0.037016j, -0.037004 - 0.037016j, -251.33 + 0j, -131.04 - 467.29j, -131.04 + 467.29j]
tc_z = [0j, 0j, -392 + 0j, -1960 + 0j, -1490 + 1740j, -1490 - 1740j]
tc_p = [-0.03691 + 0.03702j, -0.03691 - 0.03702j, -343 + 0j, -370 + 467j, -370 - 467j, -836 + 1522j,
        -836 - 1522j, -4900 + 4700j, -4900 - 4700j, -6900 + 0j, -15000 + 0j]
acc_p = [-444.29 + 444.29j, -444.29 - 444.29j]
hz_z = [z / (2 * math.pi) for z in synthetic_z]
hz_p = [p / (2 * math.pi) for p in synthetic_p]
pazs = [
    paz_case("synthetic", synthetic_z, synthetic_p, norm_a0(synthetic_z, synthetic_p, 1.0), 1.0e9, "M/S"),
    paz_case("sts2", sts2_z, sts2_p, 60077000.0, 2.5e9, "M/S"),
    paz_case("trillium_compact", tc_z, tc_p, 4.34493e17, 1.2e9, "M/S"),
    paz_case("accelerometer", [], acc_p, norm_a0([], acc_p, 1.0), 4.0e5, "M/S**2"),
    paz_case("synthetic_hertz", hz_z, hz_p, norm_a0(hz_z, hz_p, 1.0, True), 1.0e9, "M/S", True),
]
n_resp, fs_resp = 200, 50.0
counts = 1.0e4 * (sig(n_resp) - 2.0)
resp_cases = []
for pc in pazs:
    zeros = [complex(*z) for z in pc["zeros"]]
    poles = [complex(*p) for p in pc["poles"]]
    tf = "LAPLACE (HERTZ)" if pc["hertz"] else "LAPLACE (RADIANS/SECOND)"
    resp = Response.from_paz(zeros, poles, stage_gain=pc["gain"], stage_gain_frequency=1.0,
                             input_units=pc["units"], output_units="COUNTS", normalization_frequency=1.0,
                             pz_transfer_function_type=tf, normalization_factor=pc["a0"])
    outs = {"synthetic": ("DISP", "VEL", "ACC"), "sts2": ("DISP", "VEL", "ACC"),
            "accelerometer": ("DISP", "VEL", "ACC")}.get(pc["name"], ("VEL",))
    runs = [dict(output=o, water_level=60, pre_filt=None) for o in outs]
    if pc["name"] in ("synthetic", "trillium_compact"):
        runs.append(dict(output="VEL", water_level=None, pre_filt=(0.05, 0.1, 10.0, 20.0)))
    if pc["name"] == "synthetic":
        runs.append(dict(output="DISP", water_level=30, pre_filt=(0.2, 0.5, 15.0, 24.0)))
    for r in runs:
        tr = Trace(data=counts.copy())
        tr.stats.sampling_rate = fs_resp
        tr.stats.response = resp
        tr.remove_response(output=r["output"], water_level=r["water_level"], pre_filt=r["pre_filt"])
        resp_cases.append({"paz": pc["name"], "output": r["output"], "water_level": r["water_level"],
                           "pre_filt": list(r["pre_filt"]) if r["pre_filt"] else None, "y": flt(tr.data)})
out["remove_response"] = {"n": n_resp, "fs": fs_resp, "counts_scale": 1.0e4, "counts_offset": -2.0,
                          "paz": pazs, "cases": resp_cases}

with open(sys.argv[1], "w") as fh:
    json.dump(out, fh, separators=(",", ":"))
