# QC fixtures: teleseismic interference vs real baseline drift

Four single-channel 180 s windows of raw counts, each one that the
`BaselineDrift` rules of `src/qc.rs` flag, pinning which of them is
`TeleseismicInterference` (`qc::tests::surface_wave_window_is_teleseismic_interference`,
`real_drift_windows_stay_baseline_drift`, the scan tests, and the magnitude
and auto-pick tests that keep a teleseismic channel). Total 54 KB.

Each is exactly the samples the app's live QC inspects for a window ending at
`t_end`: the channel's records merged by `qn_mseed::read_traces`, then
`Trace::slice(t_end - 180, t_end)` (both ends included), written unchanged
(no filtering, no resampling) as Steim-2 in 512-byte records, quality `D`.

| file | NSLC | rate | samples | first – last sample (UTC) | QC |
|---|---|---|---|---|---|
| `tw_yulb_bhz_teleseismic.mseed` | `TW.YULB..BHZ` | 20 Hz | 3600 | 2026-12-18 13:09:20.019 – 13:12:19.969 | teleseismic |
| `jp_jka_bhe_drift.mseed` | `JP.JKA..BHE` | 20 Hz | 3601 | 2026-12-18 12:49:30.000 – 12:52:30.000 | baseline drift |
| `tw_eld_hhe_drift.mseed` | `TW.ELD.10.HHE` | 100 Hz | 18001 | 2026-09-28 18:27:00.000 – 18:30:00.000 | baseline drift |
| `tw_ecb_hle_drift.mseed` | `TW.ECB.10.HLE` | 100 Hz | 18001 | 2026-09-28 18:19:00.000 – 18:22:00.000 | baseline drift |

## Sources

- **YULB, JKA**: EarthScope `fdsnws-dataselect`, 2026-12-18 12:45–13:45 UTC
  (`net=TW` and `net=JP`), fetched on 2026-12-18. The event is the M7.1 east
  of Hokkaido (USGS us7000u727, 12:54:45.853 UTC, 44.0264° N 147.6085° E,
  79.7 km).
  - YULB is 29.8° away: the window is the Rayleigh train (4.0–3.0 km/s
    arrivals 13:08:35–13:13:11). Every Taiwan broadband's QC turned to
    baseline drift during it.
  - JKA (Hokkaido, 3.6°) ends before the origin: the horizontal's own
    long-period wander (periods beyond 50 s, no change from the minutes
    before).
- **ELD, ECB**: CWA data, gdms-eq's hour `../gdms-eq/20260928_18_surface.mseed.zst`
  (`zstd -d` to a scratch copy; the repository is read-only).
  - ELD's broadband drifts all hour (88 % of its 180 s windows flagged).
  - ECB's accelerometer is offset after a local M5's strong motion
    (the event of `../gdms_m5.mseed`).

## How they were cut

A throwaway program (not kept), for each file, did:

```rust
let traces = qn_mseed::read_traces(&std::fs::read(src)?)?;
let tr = traces
    .iter()
    .filter(|t| t.nslc.to_string() == nslc)
    .filter_map(|t| t.slice(t_end - 180.0, t_end))
    .max_by_key(|t| t.data.len())
    .unwrap();
std::fs::write(out, qn_mseed::write_trace(&tr, &qn_mseed::WriteOptions::default())?)?;
```

with `(src, nslc, t_end, out)`:

```
TW.mseed      TW.YULB..BHZ   2026-12-18T13:12:20Z  tw_yulb_bhz_teleseismic.mseed
JP.mseed      JP.JKA..BHE    2026-12-18T12:52:30Z  jp_jka_bhe_drift.mseed
surface.mseed TW.ELD.10.HHE  2026-09-28T18:30:00Z  tw_eld_hhe_drift.mseed
surface.mseed TW.ECB.10.HLE  2026-09-28T18:22:00Z  tw_ecb_hle_drift.mseed
```

It read each file back and checked the samples were identical.

## Why these windows

They come from a replay of the live QC (180 s windows every 10 s) over the
whole hour of each source. The drift fixtures are the real drift windows
closest to passing the teleseismic test:

- ELD 18:30 and JKA 12:52:30 have an oscillating baseline (≥ 6 median
  crossings, trend R² ≤ 0.15). They are told apart by the spectrum alone.
- ECB is a local-earthquake window.

| fixture | `lp_hf_db` (≥ 33) | `ulp_lp_db` (≤ 6) | crossings (≥ 6) | trend R² (≤ 0.15) |
|---|---|---|---|---|
| YULB | 63.04 | −19.75 | 18 | 0.005 |
| JKA | 29.42 | 12.45 | 20 | 0.019 |
| ELD | 17.00 | 8.73 | 8 | 0.015 |
| ECB | −9.61 | 7.80 | 11 | 0.656 |
