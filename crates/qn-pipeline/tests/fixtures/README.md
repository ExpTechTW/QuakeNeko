# qn-pipeline test fixtures

Golden data pinning `qn-pipeline` against gdms-eq (`../gdms-eq`, Go 1.26.6,
onnxruntime 1.26.0 from `../ml-p-s-picking/venv`) on real CWA data, made on
2026-11-07 by the programs in `gen/`. Total ≈ 1.9 MB.

The Go programs were run from a scratch copy of gdms-eq (`rsync` of the
repository without its archives, `go.mod`'s `replace` lines pointed at the
absolute paths of `../HypoGo` and `../eq-pic`), each in `cmd/<name>/`; the
Python scripts with `../ml-p-s-picking/venv/bin/python -I` (ObsPy 1.4.2):

```sh
S=<scratch>; FX=crates/qn-pipeline/tests/fixtures; G=../gdms-eq
zstd -d $G/20260928_18_surface.mseed.zst -o $S/surface.mseed
zstd -d $G/20260928_18_borehole.mseed.zst -o $S/borehole.mseed
# gdms-eq's hour as its service runs it, and in the variants below
ORT_DYLIB=…/libonnxruntime.1.26.0.dylib go run ./cmd/dumphour -file $G/…surface.mseed.zst,$G/…borehole.mseed.zst \
    -hour 2026-09-28T18 -terms resource/station_terms.csv -ssst resource/station_terms_ssst.csv \
    -tt3d $S/tt3d_go -borehole resource/borehole_delays.csv -out $S/gdms_full.json
#   … nobh (no -borehole), static (-terms -tt3d), 1d_terms (-terms), 1d (none) → $S/gdms_<name>.json
python -I gen/py/cut.py $S/surface.mseed $S/borehole.mseed $FX/gdms_m5.mseed
# RESP: the 87 channels' files from ../gdms-server/Resp_CWASN → $S/resp_orig
python -I gen/py/trim_resp.py $S/resp_orig $FX/resp
go run ./cmd/respgolden -orig $S/resp_orig -trim $FX/resp -out $S/resp_golden.json   # compacted into $FX
python3 gen/py/make_m5_json.py $S $FX/gdms_m5.json
go run ./cmd/solvegolden $FX/gdms_m5.json $S/tt3d_go $S/solve_golden.json
python3 gen/py/make_m5_json.py $S $FX/gdms_m5.json      # again, now with "solve"
go run ./cmd/assocgolden $FX/assoc_golden.json
```

## `assoc_golden.json` — associator parity (`tests/assoc_parity.rs`)

`gen/go/assocgolden`: gdms-eq's `internal/assoc` itself on the scene of its
own `TestTwoEventsInNoise` — the 152 CWASN stations, `taiwan_h14_1d.vel`, two
overlapping events (23.75/121.81/16 km at 100 s, 24.1/120.9/8 km at 112 s),
P and half the S picks with N(0, 0.2 s) errors, 50 noise P picks, Go
`math/rand` seed 3 — run with two consumers: accept everything, and one that
rejects candidates of fewer than 10 picks and uses/absorbs the rest (which
re-searches stale candidates). Holds the stations, the 387 picks (sorted),
the node count (40 992) and every candidate offered: node, origin time,
seed, picks, score.

Rust: every candidate identical (picks and seeds exactly, node, `t0` and
score to 1e-9 — the JSON's floats), in both runs.

## `resp/`, `resp_golden.json` — RESP parser parity (`tests/resp_parity.rs`)

The SEED RESP files (`RESP.TW.<STA>.<LOC>.<CHA>`, from
`../gdms-server/Resp_CWASN`) of the 87 channels in `gdms_m5.mseed`,
**trimmed** by `gen/py/trim_resp.py` to fit the size budget (the originals
are 4.6 MB): only the epoch in force on 2026-09-28 18:20 UTC, and of it only
the `B050`/`B052` header and the lines of stages 0 and 1; comments, other
epochs and stages 2+ (digitiser, FIR coefficients, decimation) are dropped,
so the files are no longer valid input for evalresp. `gen/go/respgolden`
parses the original and the trimmed files with gdms-eq's `resp.LoadDir` and
checks that every channel's epoch at the event is identical, then writes it
(`resp_golden.json`: start/end, sensitivity and frequency, input unit, A0,
poles, zeros, velocity/acceleration, the response at 1 Hz).

Rust: everything identical; the 1 Hz response to 1e-9 (relative).

## `gdms_m5.mseed`, `gdms_m5.json` — end to end (`tests/e2e_gdms.rs`)

`gdms_m5.mseed`: 120 s (18:20:00.00–18:21:59.99 UTC, 12 000 samples at
100 Hz) of 23 CWA stations around the M5.0 of 2026-09-28 18:20:45 off
Hualien, cut from gdms-eq's hourly archive by `gen/py/cut.py` and rewritten
as big-endian Steim-2, 4096-byte records, raw counts unchanged (87 channels,
1.4 MB). Per station the instrument gdms-eq picks on (the borehole broadband
`00.HH{Z,1,2}` where there is one, else the surface accelerometer
`10.HL`/`10.HN`) and, where that is a borehole sensor, the surface
instrument gdms-eq measures ML on: SHUL, HWA, EAH, EWT, EDH, NDS
(`00.HH` + `10.HN`/`10.HL`); EGC, ESL, ETM, ECB, EHP, ENA, CHK, YUS, WPL,
NSK, WNT, STY, NNS, ECS, WGK, TCU (`10.HL`); ESA (`10.HN`). Epicentral
distances 25–127 km, azimuths 211°–2° (the event is offshore; gap ≈ 200°).
Every instrument's segment in gdms-eq's archive is continuous from 17:54:00.

`gdms_m5.json` (`gen/py/make_m5_json.py`):

- `catalogue`: gdms-eq's catalogue entry for the event
  (`../gdms-eq/out/examples/hour_20260928_18.json`): 23.7434 N 121.8078 E,
  16.92 km, ML 5.21, 143 arrivals. It carries no pick times.
- `rerun`: gdms-eq re-run on the hour by `gen/go/dumphour` (cmd/evalhour's
  setup) in five configurations — `full` (the service: station terms + SSST +
  3-D tables + borehole delays; 23.7438/121.8059/16.85 km, ML 5.216 — within
  0.2 km of the catalogue, which was made by an earlier build), `nobh`,
  `static` (static terms + 3-D), `1d_terms` (H14 1-D + static terms) and `1d`.
- `phases`, `amplitudes`: the `full` run's event: its 129 phases (pick time,
  probability, residual, used) and 72 station ML readings (instrument, ML,
  used), 60 of them used.
- `picks`: every pick the `full` run made at the 23 stations in the 120 s
  (43: the event's 39 P/S, an S at 18:20:14 and four picks of a small
  aftershock at 18:21:33).
- `solve`: gdms-eq's `pipeline.Solve` (associate → locate → rescan ×2 →
  gate, `gen/go/solvegolden`) on those 43 picks with the H14 1-D model
  (`1d`), with static station terms (`1d_terms`), and with terms and the 3-D
  tables (`3d_terms`) — gdms-eq's answer for the same 23 stations.

### Results and tolerances

| check | result | asserted |
|---|---|---|
| picks, PhaseNet windows on gdms-eq's grid (start 18:20:01.04 = 17:54:00 + 104 × 1501 samples) | all 43 matched; ≤ 0.0001 s before 18:21:30, ≤ 0.049 s after (gdms-eq's later windows reach past the record's end) | < 0.001 s / < 0.05 s |
| picks, the record's own start (18:20:00, off the grid) | 36 event picks matched, 32 within 0.05 s, worst 0.084 s | all < 0.1 s, ≥ 80 % ≤ 0.05 s |
| picks on gdms-eq's whole span 17:54–19:06 (ignored test, needs the archive) | all 43 within 0.0001 s | < 0.001 s |
| hypocentre, H14 1-D + terms, vs gdms-eq `Solve` on the same stations | 0.000 km, 0.000 km (23 P 13 S) | < 0.5 km |
| … vs the catalogue (3-D, ~70 stations) | Δh 1.45 km, Δz 6.30 km | < 3 km, < 9 km |
| … off the grid, vs `Solve` | Δh 0.84 km, Δz 0.26 km | < 1.5 km |
| Taiwan 1-D (gdms-server crust) + terms vs catalogue | Δh 0.98 km, Δz 5.41 km | < 5 km, < 9 km |
| 3-D + terms vs `Solve` 3-D (ignored test, builds 23 tables, release) | 0.000 km, 0.000 km (23 P 14 S) | < 0.5 km |
| … vs the catalogue | Δh 0.30 km, Δz 1.77 km, ML 5.186 | < 2 km, < 3 km, ± 0.2 |
| ML (23 stations) vs catalogue | 5.206 vs 5.212 | ± 0.2 |
| station ML vs gdms-eq's on the same instrument | worst 0.066 (nearest stations; their hypocentral distance differs with the 1-D depth) | < 0.1 |

Why these tolerances: PhaseNet's averaged probabilities depend on where its
30-s windows (every 1501 samples) fall, so a record cut elsewhere moves a
pick by up to ~0.1 s; on the same grid the port is exact. The 1-D model
cannot place this offshore event as the 3-D model does: gdms-eq's own
solution for these stations is 1.0 km / 8.1 km from its catalogue in 1-D
and 0.3 km / 1.8 km in 3-D, so the 1-D depth bound is 9 km and the 3-D
bounds are tight. The catalogue ML averages ~60 stations; gdms-eq's own
readings at these 23 average 0.05 lower.

The ignored tests: `cargo test --release -p qn-pipeline --test e2e_gdms --
--ignored` (the 3-D one builds tables in `$TMPDIR/qn-pipeline-tt3d-test`;
the whole-hour one needs `QN_GDMS_HOUR=<surface.mseed>:<borehole.mseed>`).

## `judge_bits.txt` — bit snapshot of the association verdicts (`tests/judge_bits.rs`)

A self-snapshot (32 KB), not a reference answer: it pins `likelihood.rs` and
`workflow.rs` to the bit, so that a refactor for speed can be shown to change
nothing. The scenes are built
in the test itself: `judge.rs`'s three (quiet near stations, a hole after
the quake, the rescan's two competing picks), the 14-station network plus
two co-located duplicates with two quakes, missed, late and non-finite
picks and noise picks (with and without a cached grid), 160 noise picks
alone (evidence from records and from the picks), and gdms-eq's own 43
picks on `gdms_m5.mseed` with the RESP responses and the 1-D model with
station terms.

One line per judged candidate (verdict, the bits of its LLR, Occam factor
and magnitude, the hashes of the same candidate scored directly through
the model and through a closure, then an FNV-1a hash of its location,
picks and every station term), per accepted event and its
`rescan_matches`, and per run the hash of every pick's Pd and probability.
Every `f64` enters as `to_bits`, so the comparison is exact. The text the
hashes are of goes to `$CARGO_TARGET_TMPDIR/judge_bits/` on each run.

The last bits come from the platform's libm and from the opt-levels of the dev
profile (workspace `Cargo.toml`), so the file is recorded on Apple Silicon
macOS and the test runs only there. Regenerate it only for an intended change
of the results, or from unchanged code after a change of those opt-levels:

```sh
QN_BLESS=1 cargo test -p qn-pipeline --test judge_bits
```

## `qc/` — teleseismic interference vs baseline drift (`src/qc.rs`)

Four 180 s single-channel windows (54 KB) of raw counts that the drift rules
flag: one Taiwan broadband during the 2026-12-18 M7.1's surface waves and
three real drifts (CWA ELD and ECB, JMA JKA). Sources, spans and how they
were cut are in `qc/README.md`.

## `teleseism_20261218/`

The 2026-12-18 M 7.1 east of Hokkaido (USGS us7000u727, 12:54:45.853Z,
44.0264N 147.6085E, 79.7 km) as the live monitor's pick pool saw it, for
`realtime::teleseism::tests::nemuro_ghost_is_suppressed`. Picks only, no
waveforms (about 3 KB).

- `stations.csv`: the monitor's 18 stations that day and the four ExpTech
  (ET) stations, coordinates from their StationXML (elevations left at 0).
- `picks.csv`: the PhaseNet picks of a replay of 12:50–13:45 through the
  monitor (the engine's settings: 30 s cycles, 300 s window, bundled
  PhaseNet, TW-H14 1-D) that reached the pool by 13:07 (two of them before
  the event), with `seen`, the cycle each first reached the pool. The ET
  stations' data were not available, so seven `hypothetical` P picks were
  added at the stations that did not pick it (the four ET, IU.TATO, TW.YHNB,
  TW.NACB): IASP91 P from the USGS hypocentre + 3 s (the real Taiwan P were
  2.6–3.9 s late) + a fixed offset of −0.7 … +0.8 s, `seen` at the first
  cycle 35 s after the pick (PhaseNet's commit lag in the replay).

With these, the associator accepts a ghost 25.6N 122.3E 229 km at 13:01:30;
the sentinel detects the teleseism at 12:57:00 from the distant P.
