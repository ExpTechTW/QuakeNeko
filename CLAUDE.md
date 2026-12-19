# QuakeNeko

A modern, Swarm-like seismic waveform viewer and earthquake locator in Rust:
real-time IRIS streaming (SeedLink / FDSN), manual and automatic (PhaseNet
ETHZ) P/S picking, HYPO71-style location in 1-D or 3-D velocity models,
magnitudes, i18n, deep customisation. GUI: Tauri 2 desktop app with a
React frontend (`apps/desktop`).

## Crates (`crates/`)

| crate | role |
|---|---|
| `qn-core` | shared types: `Nslc`, `Trace`, `TraceBuffer`, `Station`, `Pick`, `Origin`, `Event`, geo, time, the `TravelTimeModel` trait |
| `qn-mseed` | miniSEED 2 (and 3) decode/encode, Steim1/2 |
| `qn-net` | SeedLink client (threads), FDSN station/dataselect/event, StationXML |
| `qn-dsp` | filters (Butterworth SOS), detrend/taper, FFT/spectra/spectrogram, response removal, Wood-Anderson |
| `qn-magnitude` | ML (Shin 1993, CWA), Mw, Mpd — ported from `../gdms-eq/internal/magnitude` |
| `qn-velocity` | 1-D layered (HYPO71), 3-D TW-PS-H14 fast-marching tables, station terms — ported from `../gdms-eq/internal/{velmodel,tt3d}` |
| `qn-locate` | HYPO71-style Geiger location (HypoGo `geiger` port, `../HypoGo`), quality A–D |
| `qn-picker` | PhaseNet for local/regional; guided AIC onset beyond 1000 km (`guided`: an event's AK135 P guides a Maeda AIC onset on the 0.5–2 Hz vertical, SNR-gated); PhaseNet ETHZ 100 Hz via `tract-onnx`, first-motion polarity, arrival SNR — ported from `../gdms-eq/internal/picker` |
| `qn-pipeline` | glue the app's real backend calls: 3-C grouping, parallel auto-picking, association (gdms-eq `assoc` port), locate with model registry (1-D / 3-D with background table builds), magnitudes, RESP parsing, HYPO71/JSON export |
| `qn-engine` | application core. No GUI or Tauri dependency; the desktop shell calls into it |
| `quakeneko-desktop` (`apps/desktop/src-tauri`) | the app (binary): Tauri 2 shell around `qn-engine` — commands, windows, tray, updater; the React frontend is `apps/desktop/src` |

Reference implementations live next to this repo and are **read-only**:
`../gdms-eq` (Go: picker, locate, tt3d, magnitude), `../HypoGo` (Go: geiger
and other locators), `../swarm` (Java: the USGS Swarm fork this replaces).

## Desktop app (`apps/desktop`)

Tauri 2 shell and React frontend. The frontend only displays: it sends intents
and draws what Rust returns. Data, time and signal processing live in
`qn-engine`.

```bash
cd apps/desktop
bun install
bun run tauri dev
bun run lint && bun run typecheck && bun run test
QN_BROWSER=webkit bunx playwright test   # about a minute, the desktop app's engine
```

## Conventions

- Time: `qn_core::Epoch` = `f64` UTC epoch seconds. Depth km positive down;
  station elevation metres in `Station`, km in `qn_velocity::Receiver`.
- Samples stored `f32`; DSP works in `f64`.
- Errors: `thiserror` enums in library crates, `anyhow` only in the app.
- No `unwrap()` on I/O or network data in library code; panics only for
  programmer errors.
- `cargo fmt` style; `cargo clippy --workspace --all-targets` clean.

## Tests pin behaviour

Every public function gets tests. Prefer: analytic expectations (exact
solutions, round trips, invariants), golden fixtures under
`crates/<crate>/tests/fixtures/` (small, committed, with a README saying how
they were produced), and parity against the Go/Python reference where one
exists. Tests must run offline; anything that needs the network is
`#[ignore]` with a comment. Run with `cargo test --workspace`.

## Assets (`assets/`)

`models/phasenet_ethz_100hz.onnx` (SeisBench PhaseNet "ethz", demean + peak
norm baked in, 3001×3 ZNE in, P/S/N out), `stations/GDMSstations.csv`, and
`traveltime/`, the travel-time catalogue: `catalog.toml` describes every
velocity model and table (id, name, scope/region, `kind` = data format,
file, velocity profile, station terms, fallback, validity box, roles,
source/licence/citation) and drives the one loading path
(`qn_velocity::catalog`); data files are gzip (`qn_velocity::gz`), under
`global/` (IASP91, AK135 first-arrival tables), `regional/<region>/`
(Taiwan: 1-D `.vel` layers, TW-PS-H14 3-D in `TWH14` format, station terms;
Japan: JMA's official tables in JMA's format; USA/Italy: tables computed
from NEIC profiles, SCSN Hadley-Kanamori; India: NCS layers) and
`generic/` (Swarm default). Adding a model = its gzip file + a manifest
entry (see `traveltime/README.md`).
