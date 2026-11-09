# qn-picker test fixtures

Golden data that pin `qn-picker` against its references: the Go service
`gdms-eq` (whose picker this crate ports), SeisBench / onnxruntime (the model)
and ObsPy (STA/LTA, trigger, AIC). Everything is little-endian raw binary
(`.f32`, `.f64`, `.i32`) plus small JSON. Total ≈ 1.9 MB.

All files were produced on 2026-11-07 by the scripts in `gen/`, run from a
scratch directory outside the repo with
`../ml-p-s-picking/venv/bin/python -I` (numpy 2.5.1, scipy 1.17.1, obspy
1.4.2, seisbench 0.12.2, torch, onnxruntime 1.26.0) and Go 1.26.6:

```sh
S=<scratch>; FX=crates/qn-picker/tests/fixtures
zstd -dc ../gdms-eq/20260928_18_surface.mseed.zst  > $S/surface.mseed
zstd -dc ../gdms-eq/20260928_18_borehole.mseed.zst > $S/borehole.mseed
export SEISBENCH_CACHE_ROOT=$S/sbcache          # PhaseNet "ethz" v2 is downloaded once
python -I $FX/gen/make_station_fixtures.py $S/surface.mseed $S/borehole.mseed $FX
python -I $FX/gen/make_model_fixtures.py  $FX     # needs station/ECB.*
python -I $FX/gen/make_obspy_fixtures.py  $FX     # needs station/EAH.*
cp $FX/gen/go/* $S/go/ && (cd $S/go && go run . $FX/go)
```

Data: Taiwan GDMS (CWA) raw counts of 2026-09-28 18 UTC from gdms-eq's hourly
archive, around the M5.0 off Hualien (origin ≈ 18:20:45). Model: SeisBench
`PhaseNet.from_pretrained("ethz", version_str="2")`, exported by gdms-eq's
`tools/export_ethz100.py` to `assets/models/phasenet_ethz_100hz.onnx`.

## `station/` — pipeline parity with SeisBench (tests/phasenet_parity.rs)

| file | content |
|---|---|
| `ECB.i32` | TW.ECB.10.HL{Z,N,E} (surface accelerometer, `surface` file), 18:19:00.00 + 24000 samples at 100 Hz, shape (3, 24000), rows Z, N, E, raw counts |
| `EAH.i32` | TW.EAH.00.HH{Z,1,2} (borehole broadband, `borehole` file; 1→N, 2→E), 18:20:00.00 + 15000 samples |
| `<STA>.json` | net/sta/loc, channel codes per row, `start` (epoch s), `rate`, `n`, and per setting the curve files, SeisBench `classify` picks and the self-check |
| `<STA>_<setting>_{p,s}.f32` | SeisBench `annotate()` P and S curves on the input grid (length `n`, NaN where SeisBench gives nothing: 250 blinded samples at each end) |

Settings: `hp0` = no filter (how SeisBench runs the model), `hp1` = 1 Hz
high-pass (gdms-eq's default). The curves were made exactly as gdms-eq's
`picker.Prepare` + SeisBench would: counts → float64, remove mean + LS line
(`scipy.signal.detrend(type="linear")` = gdms-eq `dsp.Detrend`); `hp1` only:
causal 4-pole Butterworth high-pass at 1 Hz started in steady state
(`sosfilt(butter(4, 1, "highpass", fs=100, output="sos"), zi=sosfilt_zi·x[0])`
= gdms-eq `SosFilt(ButterHighpass(4,1,100), x, true)`); → float32 →
`annotate()` with the model's defaults (overlap 1500, blinding 250, stacking
avg) and `classify(P_threshold=0.3, S_threshold=0.3)` (gdms-eq's thresholds;
SeisBench's own defaults for these weights are 0.361 / 0.345).

Self-check (gdms-eq's stitching re-implemented in Python on onnxruntime vs
SeisBench, max |Δ|): ECB hp0 P 4.8e-7 S 1.9e-7; ECB hp1 P 8.9e-7 S 2.1e-7;
EAH hp1 P 4.4e-7 S 2.5e-7; NaN patterns identical. SeisBench picks: ECB hp1
P 18:20:56.29 (0.878), P 18:20:58.61 (0.401), S 18:21:04.58 (0.843); EAH hp1
P 18:20:56.52 (0.909), S 18:21:05.49 (0.514).

Rust result (asserted ≤ 1e-4 for curves, ≤ 0.01 s for picks): curves max |Δ|
ECB hp0 4.2e-7, ECB hp1 8.1e-7, EAH hp1 5.5e-7; every pick within 0.005 s
(sub-sample parabola vs SeisBench's arg-max sample), probabilities within 2e-7.

## `model/` — model parity with onnxruntime (tests/phasenet_parity.rs)

| file | content |
|---|---|
| `windows.f32` | 3 synthetic windows (3, 3, 3001) raw counts: Gaussian noise ×1e4 (`default_rng(0)`); noise ×100 + a 6 Hz decaying P burst on Z at sample 1200 and 3 Hz S bursts on N/E at 1900; all zeros |
| `meta.json` | window names; the 3 real windows are **not** stored again: they are `station/ECB.i32` at the sample offsets listed (quiet, around P, around S) |
| `ort_out.f32` | onnxruntime (CPUExecutionProvider) output for all 6 windows, (6, 3, 3001), P/S/noise |

Self-check: max |onnxruntime − torch (`annotate_batch_pre` + forward)| =
1.4e-6. Rust (tract) vs onnxruntime: 7.6e-6 (asserted ≤ 1e-4) for batch sizes
1, 4 and 8.

## `go/` — gdms-eq golden outputs (unit tests in src/)

`gen/go/gdmseq.go` holds gdms-eq's functions copied verbatim (checked by a
whitespace/comment-insensitive diff against `internal/dsp/dsp.go`,
`internal/dsp/resample.go`, `internal/picker/picker.go`,
`internal/focal/read.go`); `gen/go/main.go` feeds them deterministic inputs
(formulas + a fixed 64-bit LCG) and saves inputs and outputs:

| file | content |
|---|---|
| `detrend_{in,out}.f64` | `Detrend` (n 1000) |
| `sos_hp_4_1_100.f64`, `sos_hp_2_4_100.f64`, `sos_lp_4_10_100.f64` | `ButterHighpass`/`ButterLowpass` sections, 6 coefficients each |
| `hp_steady_in.f64`, `hp_steady_out.f64`, `hp_zero_out.f64` | `SosFilt(ButterHighpass(4,1,100), x, steady)` (n 3000, DC 5000 + 0.2 Hz + 5 Hz); steady output agrees with scipy `sosfilt_zi` to 1e-10 |
| `resample_in.f64`, `resample_<in>_<out>.f64` | `Resample` 20/40/50/125/200 → 100 Hz and 100 → 40 Hz (n 1000) |
| `curve.f64`, `trigger_peaks.json` | `triggerOnset(c, thr, thr/2)` and `peaks(c, thr)` for thr 0.3, 0.5 on a crafted curve (peak at index 0, plateau, double peak, NaN run, a run into the end) |
| `window_starts.json` | `windowStarts(n, w, overlap)` |
| `onset.json`, `onset_<case>.i32` | `focal.Onset` (first motion) on 6 s int32 traces: up, down, noise, emergent, bands disagree, too short |
| `repick.json`, `repick_<case>.i32` | `focal.Repick` (Maeda AIC near a prediction): strong, weak, out of range |

Rust agreement: coefficients ≤ 1e-15, filters ≤ 1e-9, resampling ≤ 1e-12,
triggers/peaks/onsets/repicks exact.

## `obspy/` — ObsPy reference (unit tests in src/trigger.rs)

| file | content |
|---|---|
| `stalta_in.f64` | 6000 samples at 100 Hz: `default_rng(1)` noise ×10 + a Ricker (5 Hz) at 20 s + a 4 Hz decaying burst at 35 s |
| `classic_50_500.f64`, `classic_100_1000.f64`, `recursive_50_500.f64` | `classic_sta_lta` / `recursive_sta_lta` (the C versions) |
| `trigger.json` | `trigger_onset` of those with (3, 1.5) and (2.5, 1.0) |
| `aic_in.f64`, `aic_out.f64` | `aic_simple` on `stalta_in[1500:2500]`; `meta.json` also holds `aic_simple([1,2,3])` |
| `real_classic_50_500.f64`, `real_recursive_50_500.f64` | the same on `station/EAH.i32` row Z, first 6000 samples, as float64 |

Rust agreement: relative ≤ 1e-9 (asserted), triggers identical.
