# qn-magnitude test fixtures

## `gdms_magnitude.json` — gdms-eq's magnitude code

Generated with Go 1.26.6 from gdms-eq commit
`f7b48b4d7747343a98daab2f92c5268c8f8af0da`. `gen_gdms/` holds everything that
is not a verbatim copy of gdms-eq:

- `cmd/gen/main.go` — the generator: a synthetic event (13 stations, origin
  2024-01-01T00:00:00Z at 23.5°N 121°E, 10 km) and the calls below;
- `internal/wave/fake.go` — an in-memory stand-in for gdms-eq's archive
  (`Instrument`, `Seg3`, `Archive.Read3C` returning the samples with
  `from <= t < to`, two segments around a dropped sample for a gap);
- `internal/{magnitude,moment}/export_gen.go` — one-line wrappers exposing
  unexported functions (`measureOne`, `combine`, `combinePd`, `medianOf`,
  `on`, `station`, `spreading`, `fitStation`, `median`).

To regenerate:

    # from the QuakeNeko repository root, with gdms-eq checked out beside it
    R=$TMPDIR/qn-mag-ref/go && mkdir -p $R && cp -r crates/qn-magnitude/tests/fixtures/gen_gdms/. $R/
    for p in dsp magnitude moment resp; do mkdir -p $R/internal/$p && cp ../gdms-eq/internal/$p/*.go $R/internal/$p/; done
    rm -f $R/internal/*/*_test.go
    (cd $R && go run ./cmd/gen) > crates/qn-magnitude/tests/fixtures/gdms_magnitude.json

gdms-eq's `internal/{dsp,magnitude,moment,resp}` are used unchanged; only the
waveform read is replaced, by records the generator synthesises.

### Synthetic waveforms

Waveforms are not stored: each component is described by its generator
parameters (`stations[].instruments[].gen`) and rebuilt by
`tests/common/mod.rs::generate`, a line-for-line port of `generate` in
`main.go`. Sample `i` at `t = i / rate`:

    s ← s·6364136223846793005 + 1442695040888963407   (u64, wrapping; s₀ = seed)
    u = (s >> 11) / 2⁵³
    v = offset + noise·(2u − 1) + Σ_micro A·sin(2π f t)
        + Σ_waves [t ≥ t0] (1 − e^(−d/0.1))·e^(−d/τ) · Σ_{k=0..17} a_k sin(2π f_k d + 1.3k + shift)
    d = t − t0,  f_k = 10^(−0.7 + 0.1k),  a_k = amp·2πf_k / (1 + (f_k/fc)²)
    count = round(v)  (half away from zero, as int32)

Each component's `checksum` (Σ counts, Σ counts²) is checked by the tests,
so a divergence of the Rust generator from Go's fails loudly.

The stations exercise: the first band, band fallback (EEE), a borehole
sensor with correction (BBB), an instrument without response epochs
(BBB.10.HN), clipping with fallback to an accelerometer (DDD), beyond
`MaxDist`/`MaxR` (FFF), a record starting late (GGG), a gap (HHH), the next
event arriving with S (III), no SNR in any band (JJJ), a P too weak for Pd
(KKK), an ML outlier (LLL), and Δ > 80 km on both instrument types.

### Contents

`ml_one` (`measureOne` per station × instrument × band), `ml` (`Measure`
with `BoreholeCorr` 0.25), `ml_star` (`Rescale` on Guan 2020), `pd_one`
(`PdOne`), `pd` (`MeasurePd` with `BoreholeCorr` 0.2), `mw_spectra`
(`station`), `mw` (`moment.Measure`), and `formulas`: Shin1993/Guan2020 on a
grid of distances, depths and latitudes around every branch boundary,
`combine`, `on`, `combinePd`, `MpdOf`, the medians, `spreading`, and
`fitStation` on noisy Brune spectra.

## `wphase/` — Syngine Green's functions for the W phase

Ten `prem_a_10s` Green's functions from IRIS Syngine (30 km, 45°, 2 s) and
Syngine's own ZNE synthetic of one moment tensor at that distance, for the
unit tests of `qn_magnitude::wphase`; how they were fetched, with the exact
requests, is in `wphase/README.md`.

## `isc_parity/` — ISC station magnitudes

Station amplitudes of two events and the mb and Ms_20 the ISC computed from
them, for `tests/isc_parity.rs`; source, columns and tolerances are in
`isc_parity/README.md`.
