# qn-velocity golden fixtures

Golden values from the Go reference implementation, gdms-eq
(`../gdms-eq/internal/velmodel` and `../gdms-eq/internal/tt3d`), produced by
throwaway Go programs that copy those packages' source files verbatim into
their own module (internal packages cannot be imported) and call them. The
programs' own sources are kept under `go/` for reproducibility; the copied
gdms-eq files are not (take them from gdms-eq).

All generators are built for **amd64** and run under Rosetta: the Go
compiler on arm64 fuses `x*y + z` into FMA instructions, Rust never does, so
only an amd64 (GOAMD64=v1) build is bitwise comparable.

## `velmodel_golden.csv`, `velmodel_table_golden.csv`

Generator: `go/velmodel_golden/main.go` (+ `velmodel/velmodel.go` copied from
gdms-eq).

```sh
mkdir -p /tmp/g/velmodel && cp go/velmodel_golden/main.go /tmp/g/ \
  && cp ../gdms-eq/internal/velmodel/velmodel.go /tmp/g/velmodel/ \
  && printf 'module golden\n\ngo 1.26\n' > /tmp/g/go.mod
# The catalogue's files are gzip: decompress the models into one directory.
mkdir -p /tmp/g/vel && T=<QuakeNeko>/assets/traveltime \
  && gunzip -c $T/regional/taiwan/taiwan_1d.vel.gz > /tmp/g/vel/taiwan_1d.vel \
  && gunzip -c $T/regional/taiwan/taiwan_h14_1d.vel.gz > /tmp/g/vel/taiwan_h14_1d.vel
cd /tmp/g && GOARCH=amd64 go build -o gen . \
  && ./gen /tmp/g/vel <QuakeNeko>/crates/qn-velocity/tests/fixtures
```

- `velmodel_golden.csv` — `Model.Travel(phase, dist, depth, elev)` for four
  models (`taiwan_1d.vel` and `taiwan_h14_1d.vel` via `velmodel.Load`, Swarm's
  default model with Vs = Vp/1.73, and a synthetic model with a low-velocity
  layer), P and S, over 11 distances × 9 depths (including exact layer tops)
  × 3 elevations (0, 0.4, −3 km — the last below the clamp), plus 30 seeded
  random points per model and phase: 2616 rows, 1130 of them head waves.
  Columns `model,phase,dist,depth,elev,t,dtdd,dtdz,head`; floats in Go's
  shortest round-trip form.
- `velmodel_table_golden.csv` — `NewTable(100, 5, 50, 5, 4)` on `taiwan_1d`
  looked up at 50 random off-node points (some beyond the grid), P and S.

Tolerances (`tests/parity_1d.rs`): |ΔT|, |Δ dt/dΔ|, |Δ dt/dz| ≤ 1e-9 and the
head-wave flag identical; table lookups ≤ 1e-6 s. Observed: max |ΔT|
4.9e-12 s and max |Δ derivative| 1.6e-15 s/km — not bit-identical, since the
Rust head-wave and `1/c³` expressions are arranged for speed; the port still
uses Go's `math.Hypot`/`Max`/`Min` rather than libm's. The Rust
implementation's own bits are pinned by `tests/layered_bitwise.rs`.

## `march_golden.csv`, `h14_at_golden.csv`, `sslb_small.tt3d`, `sslb_small_times.csv`

Generator: `go/tt3d_golden/main.go` and `go/tt3d_golden/export.go` (the
latter goes into the copied `tt3d` package and exposes `march`,
`saveStation`, `loadStation`), with gdms-eq's `model.go`, `frame.go`,
`march.go`, `table.go`, `io.go` copied into `tt3d/`.

```sh
mkdir -p /tmp/t/tt3d && cp go/tt3d_golden/main.go /tmp/t/ \
  && cp go/tt3d_golden/export.go /tmp/t/tt3d/ \
  && for f in model frame march table io; do cp ../gdms-eq/internal/tt3d/$f.go /tmp/t/tt3d/; done \
  && printf 'module golden\n\ngo 1.26\n' > /tmp/t/go.mod
gunzip -c <QuakeNeko>/assets/traveltime/regional/taiwan/tw_ps_h14.bin.gz > /tmp/t/tw_ps_h14.bin
cd /tmp/t && GOARCH=amd64 go build -o gen . \
  && ./gen /tmp/t/tw_ps_h14.bin <QuakeNeko>/crates/qn-velocity/tests/fixtures
```

- `march_golden.csv` — the raw `march` T field (f32) on a 13 × 11 × 9 grid
  with irregular levels and a layered slowness with a lateral gradient, from a
  source on a node and one off it (moved to its nearest node). Tolerance
  ≤ 1e-6 relative; bit-identical, and asserted so.
- `h14_at_golden.csv` — `Model.At` of the bundled model
  (`assets/traveltime/regional/taiwan/tw_ps_h14.bin.gz`) at 109 points, inside
  and outside the box and above sea level. Tolerance ≤ 1e-12;
  bit-identical, and asserted so.
- `sslb_small.tt3d` — station SSLB (23.7876, 120.9540, 0.45 km) built by Go's
  `Build` on the small domain 23.5–24.0 N, 120.8–121.2 E, 40 km deep, 10 km
  margin, saved by Go's `saveStation` (format version 1). The Rust tests load
  it (cache files are interchangeable) and rebuild the same station:
  stored values must differ in at most 0.1 % of nodes by at most one 2 ms
  unit (libm vs Go math ulps could flip a rounding); observed **0 differing**
  of 8925 per phase.
- `sslb_small_times.csv` — `Table.Time` of the tables loaded back from that
  file at 200 random points, P and S (`ok` = inside the table). Tolerance
  ≤ 1e-9 s from the loaded file (observed 2.4e-13 s: Go's and the platform's
  sin/cos/log differ in the last place), ≤ 2 ms (one storage unit) from the
  Rust-built tables.

## `taup/taup_first_arrivals.csv`, `taup/taup_depth_phases.csv`

ObsPy 1.5.2 TauP's first P and S in IASP91 and AK135, against which
`tests/taup_parity.rs` checks the global tables
(`assets/traveltime/global/iasp91.tt.gz`, `ak135.tt.gz`), and its P, pP and sP
in AK135, against which `tests/depth_phases.rs` checks
`ak135_depth_phases.tt.gz`. Generators, commands and grids: `taup/README.md`.

## `jma/jma_elevation.csv`

Rows of JMA's official station-height tables (JMA2001A 0.5, 1, 2 km up and
0.5 km down; JMA2020A/B/C on the sea floor 1, 3, 6 km down), against which
`tests/jma_parity.rs` checks the station-height term on the catalogue's JMA
tables. Source, licence, generator and grid: `jma/README.md`.

## `neic/neic_taup_first_arrivals.csv`, `neic/ak135.mod.gz`

ObsPy 1.5.2 TauP's first P and S through the bundled NEIC regional models,
against which `tests/neic_parity.rs` checks the NEIC tables, and NEIC's
AK135 file, which the generator's test traces against the AK135 table.
Generator, command and grid: `neic/README.md`.
