#!/usr/bin/env python3
"""Model-level fixtures: windows -> onnxruntime probabilities.

    python -I make_model_fixtures.py <fixtures dir>      (after make_station_fixtures.py)

Windows (3 x 3001, raw counts, ZNE):
  0  Gaussian noise x 1e4                        (numpy default_rng(0))
  1  noise x 100 + a P wavelet on Z at 1200 and a larger S on N/E at 1900
  2  all zeros (the graph's peak normalisation divides by 0 + 1e-10)
  3  ECB quiet time   } raw counts from station/ECB.i32 at the offsets recorded
  4  ECB around the P } in model/meta.json (not stored again)
  5  ECB around the S }
Only the synthetic windows are stored (model/windows.f32, (3, 3, 3001) f32 LE);
model/ort_out.f32 holds onnxruntime's (6, 3, 3001) output (P, S, N) for all six.
The script also prints max |ORT - torch|, torch being SeisBench's own
annotate_batch_pre + forward of PhaseNet.from_pretrained("ethz", version_str="2").
"""
import json
import os
import sys
import warnings

import numpy as np

warnings.filterwarnings("ignore")
import onnxruntime as ort  # noqa: E402
import torch  # noqa: E402
import seisbench.models as sbm  # noqa: E402

W = 3001


def ricker(n, f, fs, t0):
    t = np.arange(n) / fs - t0
    a = (np.pi * f * t) ** 2
    return (1 - 2 * a) * np.exp(-a)


def burst(n, f, fs, t0, tau):
    t = np.arange(n) / fs - t0
    return np.where(t >= 0, np.sin(2 * np.pi * f * t) * np.exp(-np.clip(t, 0, None) / tau), 0.0)


def main():
    out = sys.argv[1]
    onnx_path = os.path.abspath(os.path.join(os.path.dirname(__file__),
                                             "../../../../../assets/models/phasenet_ethz_100hz.onnx"))
    rng = np.random.default_rng(0)
    w0 = rng.normal(size=(3, W)) * 1e4
    w1 = rng.normal(size=(3, W)) * 100
    w1[0] += 2000 * burst(W, 6.0, 100.0, 12.0, 0.6)
    w1[1] += 5000 * burst(W, 3.0, 100.0, 19.0, 1.5)
    w1[2] += 4000 * burst(W, 3.0, 100.0, 19.05, 1.5)
    w2 = np.zeros((3, W))
    synth = np.stack([w0, w1, w2]).astype(np.float32)

    meta_ecb = json.load(open(os.path.join(out, "station", "ECB.json")))
    n = meta_ecb["n"]
    ecb = np.fromfile(os.path.join(out, "station", "ECB.i32"), dtype="<i4").reshape(3, n)
    picks = meta_ecb["settings"]["hp0"]["picks"]
    tp = min(p["peak_time"] for p in picks if p["phase"] == "P" and p["peak_value"] > 0.5)
    ts = min(p["peak_time"] for p in picks if p["phase"] == "S")
    ip = int(round((tp - meta_ecb["start"]) * 100))
    is_ = int(round((ts - meta_ecb["start"]) * 100))
    offs = [0, ip - 1200, is_ - 2200]
    real = np.stack([ecb[:, o:o + W] for o in offs]).astype(np.float32)
    X = np.concatenate([synth, real])

    sess = ort.InferenceSession(onnx_path, providers=["CPUExecutionProvider"])
    got = sess.run(None, {"wf100": X})[0].astype(np.float32)
    net = sbm.PhaseNet.from_pretrained("ethz", version_str="2").eval()
    with torch.inference_mode():
        ref = net(net.annotate_batch_pre(torch.from_numpy(X), {})).numpy()
    d = float(np.abs(ref - got).max())
    print(f"max|ORT - torch| = {d:.2e}; peak P per window {got[:, 0].max(axis=1).round(3)}, "
          f"peak S {got[:, 1].max(axis=1).round(3)}")

    os.makedirs(os.path.join(out, "model"), exist_ok=True)
    synth.astype("<f4").tofile(os.path.join(out, "model", "windows.f32"))
    got.astype("<f4").tofile(os.path.join(out, "model", "ort_out.f32"))
    meta = {
        "samples": W, "channels": 3, "k": int(len(X)),
        "synthetic": {"file": "windows.f32", "count": 3,
                      "names": ["noise x1e4 (default_rng(0))", "noise x100 + P burst Z@1200 + S burst N/E@1900",
                                "zeros"]},
        "real": {"station": "ECB.i32", "offsets": offs, "names": ["quiet", "around P", "around S"]},
        "ort_out": "ort_out.f32", "onnxruntime": ort.__version__, "max_abs_ort_vs_torch": d,
    }
    with open(os.path.join(out, "model", "meta.json"), "w") as f:
        json.dump(meta, f, indent=1)


if __name__ == "__main__":
    main()
