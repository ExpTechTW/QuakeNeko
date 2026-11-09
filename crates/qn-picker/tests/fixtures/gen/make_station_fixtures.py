#!/usr/bin/env python3
"""Pipeline-level PhaseNet fixtures: real 3-C records + SeisBench reference curves/picks.

    export SEISBENCH_CACHE_ROOT=<cache>
    zstd -dc ../gdms-eq/20260928_18_surface.mseed.zst  > $S/surface.mseed
    zstd -dc ../gdms-eq/20260928_18_borehole.mseed.zst > $S/borehole.mseed
    python -I make_station_fixtures.py $S/surface.mseed $S/borehole.mseed <fixtures dir>

For each station the raw counts are written as (3, N) int32 LE, rows Z, N, E, and
the reference curves are produced exactly as gdms-eq's picker.Prepare + SeisBench:

  1. counts -> float64, remove mean + least-squares line (gdms-eq dsp.Detrend
     == scipy.signal.detrend(type="linear"));
  2. hp1 only: causal 4-pole Butterworth high-pass at 1 Hz started in steady
     state (gdms-eq dsp.SosFilt(ButterHighpass(4, 1, 100), x, true) ==
     scipy sosfilt with zi = sosfilt_zi(sos) * x[0]);
  3. float32 -> SeisBench PhaseNet.from_pretrained("ethz", version_str="2")
     .annotate() with its defaults (overlap 1500, blinding 250, stacking avg)
     and .classify(P_threshold=0.3, S_threshold=0.3).

The P and S annotation traces are mapped onto the input grid (length N, NaN
where SeisBench gives nothing) and written as float32 LE.  As a self-check the
script re-implements gdms-eq's window stitching with onnxruntime on the ONNX
export and prints max |ORT stitching - SeisBench|.
"""
import json
import os
import sys
import warnings

import numpy as np
import scipy.signal as ss

warnings.filterwarnings("ignore")

from obspy import UTCDateTime, read  # noqa: E402
import seisbench  # noqa: E402
import seisbench.models as sbm  # noqa: E402
import onnxruntime as ort  # noqa: E402

STATIONS = [
    # file key, net, sta, loc, band, start, n samples, settings
    ("surface", "TW", "ECB", "10", "HL", "2026-09-28T18:19:00", 24000, ("hp0", "hp1")),
    ("borehole", "TW", "EAH", "00", "HH", "2026-09-28T18:20:00", 15000, ("hp1",)),
]
COMP = {"Z": 0, "N": 1, "1": 1, "E": 2, "2": 2}
RATE = 100.0
W, OVERLAP, BLIND = 3001, 1500, 250


def detrend(x):
    return ss.detrend(np.asarray(x, dtype=np.float64), type="linear")


def highpass_steady(x, fc=1.0, fs=RATE):
    sos = ss.butter(4, fc, "highpass", fs=fs, output="sos")
    y, _ = ss.sosfilt(sos, x, zi=ss.sosfilt_zi(sos) * x[0])
    return y


def window_starts(n, w=W, overlap=OVERLAP):
    if n < w:
        return []
    s = list(range(0, n - w + 1, w - overlap))
    if s[-1] + w < n:
        s.append(n - w)
    return s


def stitch_ort(sess, x):
    """gdms-eq picker.curves with onnxruntime: avg stacking, blinding, NaN where uncovered."""
    n = x.shape[1]
    starts = window_starts(n)
    sp, sss, cnt = np.zeros(n), np.zeros(n), np.zeros(n)
    batch = np.stack([x[:, s:s + W] for s in starts]).astype(np.float32)
    out = sess.run(None, {sess.get_inputs()[0].name: batch})[0]
    for k, s in enumerate(starts):
        sp[s + BLIND:s + W - BLIND] += out[k, 0, BLIND:W - BLIND]
        sss[s + BLIND:s + W - BLIND] += out[k, 1, BLIND:W - BLIND]
        cnt[s + BLIND:s + W - BLIND] += 1
    with np.errstate(invalid="ignore"):
        return sp / np.where(cnt > 0, cnt, np.nan), sss / np.where(cnt > 0, cnt, np.nan)


def main():
    surface, borehole, outdir = sys.argv[1:4]
    onnx_path = os.path.join(os.path.dirname(__file__), "../../../../../assets/models/phasenet_ethz_100hz.onnx")
    files = {"surface": surface, "borehole": borehole}
    model = sbm.PhaseNet.from_pretrained("ethz", version_str="2").eval()
    sess = ort.InferenceSession(os.path.abspath(onnx_path), providers=["CPUExecutionProvider"])
    os.makedirs(os.path.join(outdir, "station"), exist_ok=True)
    for key, net, sta, loc, band, start, n, settings in STATIONS:
        t0 = UTCDateTime(start)
        t1 = t0 + (n - 1) / RATE
        st = read(files[key], starttime=t0 - 5, endtime=t1 + 5).select(
            network=net, station=sta, location=loc, channel=band + "?")
        st.merge()
        st.trim(t0, t1)
        assert len(st) == 3, st
        raw = np.zeros((3, n), dtype=np.int32)
        chans = [None] * 3
        for tr in st:
            assert abs(tr.stats.starttime - t0) < 1e-6, (tr.id, tr.stats.starttime)
            assert tr.stats.sampling_rate == RATE and tr.stats.npts == n, tr
            assert not np.ma.is_masked(tr.data), f"{tr.id} has gaps"
            c = COMP[tr.stats.channel[-1]]
            raw[c] = tr.data
            chans[c] = tr.stats.channel
        assert np.abs(raw).max() < 2 ** 24
        raw.astype("<i4").tofile(os.path.join(outdir, "station", f"{sta}.i32"))
        meta = {"net": net, "sta": sta, "loc": loc, "cha": chans, "start": float(t0.timestamp),
                "rate": RATE, "n": n, "settings": {}}
        for setting in settings:
            x = np.stack([detrend(raw[c]) for c in range(3)])
            if setting == "hp1":
                x = np.stack([highpass_steady(x[c]) for c in range(3)])
            x32 = x.astype(np.float32)
            from obspy import Stream, Trace
            stream = Stream([Trace(x32[c].copy(), header=dict(
                network=net, station=sta, location=loc, channel=band + "ZNE"[c],
                sampling_rate=RATE, starttime=t0)) for c in range(3)])
            ann = model.annotate(stream)
            curves = {}
            for ph in "PS":
                tr = ann.select(channel=f"*_{ph}")[0]
                off = (tr.stats.starttime - t0) * RATE
                assert abs(off - round(off)) < 1e-6
                off = int(round(off))
                full = np.full(n, np.nan, dtype=np.float32)
                full[off:off + tr.stats.npts] = tr.data
                full.astype("<f4").tofile(os.path.join(outdir, "station", f"{sta}_{setting}_{ph.lower()}.f32"))
                curves[ph] = full
            gp, gs = stitch_ort(sess, x32)
            dp = np.nanmax(np.abs(gp - curves["P"]))
            ds = np.nanmax(np.abs(gs - curves["S"]))
            same_nan = bool(np.array_equal(np.isnan(gp), np.isnan(curves["P"])))
            out = model.classify(stream, P_threshold=0.3, S_threshold=0.3)
            picks = [{"phase": p.phase, "peak_time": float(p.peak_time.timestamp),
                      "peak_value": float(p.peak_value), "start_time": float(p.start_time.timestamp),
                      "end_time": float(p.end_time.timestamp)} for p in out.picks]
            meta["settings"][setting] = {
                "high_pass_hz": 1.0 if setting == "hp1" else 0.0,
                "curves": {"p": f"{sta}_{setting}_p.f32", "s": f"{sta}_{setting}_s.f32"},
                "picks": picks,
                "selfcheck_ort_stitch_vs_seisbench": {"p": float(dp), "s": float(ds), "nan_pattern_equal": same_nan},
            }
            print(f"{sta} {setting}: ORT stitching vs SeisBench P {dp:.2e} S {ds:.2e} nan-equal {same_nan}; "
                  f"maxP {np.nanmax(curves['P']):.3f} maxS {np.nanmax(curves['S']):.3f}")
            for p in picks:
                print(f"   {p['phase']} {UTCDateTime(p['peak_time'])} {p['peak_value']:.3f}")
        meta["provenance"] = (f"gdms-eq archive 20260928_18_{key}.mseed.zst; seisbench {seisbench.__version__}, "
                              f"PhaseNet ethz v2; onnxruntime {ort.__version__}")
        with open(os.path.join(outdir, "station", f"{sta}.json"), "w") as f:
            json.dump(meta, f, indent=1)


if __name__ == "__main__":
    main()
