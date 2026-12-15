# qn-locate test fixtures

## `hypogo_geiger_parity.json`

Golden outputs of HypoGo's `geiger` method (`../HypoGo/method/geiger`, HypoGo
commit `1253788f729ef985b6f485963038b5919dc23928`) run the way gdms-eq's
`internal/locate.Locate` runs it: `geiger.Local()` with `ExactPhases`, the
gdms-eq `Config` fields mapped one to one, `Workers: 1`, `Shape: geo.Sphere`,
picks at `epoch + round(t·1e9) ns`, `Disabled` when the weight is ≤ 0.
`tests/parity.rs` locates the same arrivals with `qn_locate::locate_detailed`
and compares.

- **Model**: a homogeneous half-space with straight rays, Vp 6.0, Vs 3.5 km/s
  (HypoGo's `ttt/homogeneous`, the same formula as
  `qn_core::traveltime::Homogeneous`, receiver elevation honoured). The case
  `field_fd_partials` instead gives HypoGo the times through a `ttt.Field`
  (the 3-D table interface), whose partials HypoGo forms by ±0.5 km central
  differences; the Rust test reproduces that with a model wrapper (`FieldFd`).
- **Network**: 20 Taiwan-like stations (approximate CWASN-style sites, 0–3.85
  km elevation), stored once under `stations`.
- **Cases** (13): inland shallow noiseless; offshore Hualien noisy; deep slab
  noisy; three gross outliers (gated); fixed depth (12 km for an 8 km event);
  Huber loss; five P arrivals only; HYPO71 weights 1/0.75/0.5/0.25 with one
  disabled pick; outside the network to the south-east; no start (station
  centroid); a custom configuration (XNear 20, XFar 60, NearStations 3,
  SWeight 1, two trial depths, gate and loss scales); a 0.8 km deep event
  started at 0.5 km (airquake folding); the field case. Origin at t = 10 s;
  Gaussian noise from Go's `math/rand` seed 20261107 (P σ, S 2σ).
- **Format**: `cases[].config` uses `LocateConfig` field names (omitted =
  default); `obs[]` = station id, phase, time (s, ns-quantised), a-priori
  weight; `expect` = HypoGo's origin (`t0` in s on the same clock), weighted
  RMS, ERH/ERZ (`null` = no covariance), GAP, DMIN, counts, QS/QD/Q,
  iterations, converged, the winning truncated misfit, the number of starts,
  and per arrival residual / travel time (`null` = none), weight, distance,
  azimuth, used. Floats are written with 12 significant digits; the inputs
  (ns-quantised times, station coordinates) survive that exactly.

### Tolerances (tests/parity.rs) and observed agreement

Counts, quality letters, iteration counts, `converged`, the number of starts
and every arrival's `used` flag must be **equal**. The floats must agree
within these tolerances:

| quantity | tolerance | observed max |
|---|---|---|
| epicentre | 1e-6 km | 5.1e-8 km |
| depth | 1e-6 km | 4.8e-11 km |
| origin time | 1e-7 s | 4.9e-10 s |
| weighted RMS | 1e-8 s | 4.0e-13 s |
| ERH / ERZ | 1e-6 km | 3.4e-12 / 1.9e-11 km |
| GAP | 1e-6° | 4.9e-10° |
| DMIN, distances | 1e-6 km | 4.9e-10 km |
| azimuths | 1e-6° | 5.0e-10° |
| winning misfit | 1e-8 | 1.0e-11 |
| residuals, travel times | 1e-7 s | 5.1e-12 / 4.9e-10 s |
| weights | 1e-6 | 8.6e-13 |

The observed differences come from the 12-digit rounding of the fixture and
from the geometry formulas (HypoGo's chord-to-arc distances against
`qn_core::geo`'s spherical formulas, which agree to ~1e-12 km).

### Regenerating

`hypogo_parity_gen.go` is the generator. It is not part of any build here.
Copy it into a scratch directory outside this repository as `main.go`, next
to this `go.mod`:

```
module parity

go 1.24

require github.com/anyshake/HypoGo v0.0.0

replace github.com/anyshake/HypoGo => /path/to/HypoGo
```

then run `GOFLAGS=-mod=mod go run . > hypogo_geiger_parity.json` (Go 1.26).
The output is deterministic.

## `geiger_snapshot.json`

A self-snapshot, not a reference answer: it pins the locator's current
behaviour bit for bit so that refactors meant to be exact (the per-point
travel-time memo in `Evaluator`, the single-elimination `invert4`) can be
checked. `tests/locate_bitwise.rs` runs 56 scenarios (the 13 HypoGo parity
cases above, two of them again with parallel trial starts, and the
`tests/locate.rs` situations: homogeneous and two-layer models, noise,
outliers, fixed depth, airquakes, the depth cap, distance limits, disabled
picks, models with missing times or non-finite partials, degenerate
geometry) and compares, per scenario, the result or error, the hypocentre
and misfit as `f64::to_bits` in hex, iterations, starts, and an FNV-1a
digest over the bits of every `Location` field (all arrivals and the
covariance included).

The bits depend on how the crates are compiled: the workspace dev profile
builds qn-core unoptimised and qn-locate at opt-level 2, release optimises
everything, and the two give different last bits. The file therefore holds
a `dev` and a `release` section; the test reads the one for its build. Both
sections were produced by the code before the memo (commit `6aa399c`) on
macOS aarch64; another platform's libm may need its own regeneration.

Regenerate a section (only after a deliberate behaviour change) with

```
QN_UPDATE_GEIGER_SNAPSHOT=1 cargo test -p qn-locate --test locate_bitwise
QN_UPDATE_GEIGER_SNAPSHOT=1 cargo test --release -p qn-locate --test locate_bitwise
```

The same test asserts that the scenario set asks the model for at most 3/4
of the 291 776 travel times it needed before the memo (`CALLS_BEFORE_MEMO`).
