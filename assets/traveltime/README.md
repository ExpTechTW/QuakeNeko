# Travel-time catalogue

Every velocity model and travel-time table QuakeNeko bundles, in one folder:

```text
catalog.toml                  the manifest: one [[model]] per model (schema in its header)
global/                       global first-arrival tables
regional/<region>/            regional models (README.md in each)
generic/                      models of no particular place
```

`catalog.toml` is the only place a model is described: its id (what settings
and the page use), display name (what an origin's `velocity_model` says),
scope and region, data format (`kind`), file, station terms, 1-D fallback,
validity box, the roles the app gives it, and its source, licence and
citation. `qn_velocity::catalog` parses it (compiled in as
`Catalog::bundled()`) and loads every model by its `kind`;
`qn_pipeline::models::ModelRegistry` resolves models through it, and the
desktop app embeds the manifest and every file it names (`crates/qn-engine/build.rs`)
and extracts them, in this layout, under its data directory.

Every data file is gzip, written by `qn_velocity::gz::compress`: no time
stamp, no stored file name, so compressing the same bytes again gives the
same file (a test, `qn_velocity::catalog`, recompresses each committed file
and compares). The loaders read gzip and plain files alike.

## Models

| id | name | scope / region | kind | roles | file |
|---|---|---|---|---|---|
| `iasp91` | IASP91 | global | table | `teleseism` | `global/iasp91.tt.gz` |
| `ak135` | AK135 | global | table | `desk_global` | `global/ak135.tt.gz` |
| `taiwan_1d` | Taiwan 1-D | regional / taiwan | layers | | `regional/taiwan/taiwan_1d.vel.gz` |
| `taiwan_h14_1d` | Taiwan H14 1-D | regional / taiwan | layers | `default` | `regional/taiwan/taiwan_h14_1d.vel.gz` |
| `tw_ps_h14` | TW-PS-H14 3-D | regional / taiwan | grid3d (fallback `taiwan_h14_1d`) | `tables` | `regional/taiwan/tw_ps_h14.bin.gz` |
| `swarm_default` | Swarm default | generic | layers (Swarm format, Vp/Vs 1.73) | | `generic/swarm_default.txt.gz` |

The three Taiwan models share `regional/taiwan/station_terms.csv.gz` and the
validity box of TW-PS-H14's grid (21.3–26.1° N, 119–125° E, stations within
1°, sources within 900 km). The roles: `default`, the model a locate uses
unless another is chosen and the monitor's 1-D model; `tables`, the 3-D
model whose station tables are built in the background; `desk_global`, the
global table the review desk locates in beside the chosen model;
`teleseism`, the global table of the monitor's teleseismic sentinel.

Sources, licences and citations:

- **IASP91** — the table is computed by QuakeNeko (below) from IASP91's
  published polynomials; AGPL-3.0-only as the rest of QuakeNeko. Kennett,
  B. L. N. & Engdahl, E. R. (1991). Traveltimes for global earthquake
  location and phase identification. *Geophys. J. Int.* 105, 429–465.
- **AK135** — computed by QuakeNeko from AK135's velocity–depth nodes (the
  values of ObsPy 1.5.2's `obspy/taup/data/ak135.tvel`, LGPL-3.0); the table
  AGPL-3.0-only. Kennett, B. L. N., Engdahl, E. R. & Buland, R. (1995).
  Constraints on seismic velocities in the Earth from traveltimes. *Geophys.
  J. Int.* 122, 108–124.
- **Taiwan 1-D, Taiwan H14 1-D, TW-PS-H14 3-D, the Taiwan station terms** —
  see [regional/taiwan/README.md](regional/taiwan/README.md).
- **Swarm default** — USGS Swarm's HYPO71 crustal model
  (`DefaultVelocityModel.txt`, `vp top` per line), Vs = Vp / 1.73 as Swarm's
  default ratio; public domain (U.S. Geological Survey software).

## Adding a model

Put its file, gzip-compressed with
`cargo run -p qn-velocity --example gzip_asset -- <in> <out.gz>`, under the
folder of its scope and region, and add a `[[model]]` entry to
`catalog.toml` (a regional model needs its validity box; give `source`,
`licence` and `citation`, and add it to the table above). Nothing else is
needed when its format is one the catalogue reads (`layers`, `table`,
`grid3d`); a new format is a new `kind` and its loader in
`qn_velocity::catalog`. The page's model menu
(`apps/desktop/src/event/panel.ts`) lists models by id.

## The global tables (`global/`)

First-arrival P and S travel times, in seconds, from a source 0–700 km deep
to a receiver at the surface 0–100° away, in two global 1-D models
(`qn_velocity::GlobalTravelTimes`, bilinear in distance and depth):

- `iasp91.tt.gz`: IASP91. The automatic monitor's teleseismic check reads it.
- `ak135.tt.gz`: AK135. The review desk locates every event in the chosen
  model and in AK135 and keeps the AK135 solution when the picks fit it
  clearly better, or in AK135 alone when the stations lie outside the chosen
  regional model's area (`qn_pipeline::locate::locate_chosen_or_global`).

Grid (both): distance every 0.5° (201 values); 39 source depths, every 5 km
through the crust and denser around IASP91's first-order changes (20, 35,
120, 210, 410, 660 km). Times are rounded to 0.1 s. About 98 KB of text
each, 35 KB compressed. AK135's table also gives its upper crust
(`surface_velocity_kms 5.8 3.46`), through which a station's height is
added; a table without that line uses IASP91's (5.8, 3.36 km/s).

### How they were produced

```text
cargo run --release -p qn-velocity --example iasp91_table
cargo run --release -p qn-velocity --example iasp91_table -- ak135
```

Each writes its catalogue file, gzip-compressed (`--out <path>` writes
elsewhere). `crates/qn-velocity/examples/iasp91_table.rs` (named for the
first table it wrote) traces rays exactly through the model cut into 0.5 km
spherical shells of constant velocity: 30 000 slownesses per source depth,
up-going and down-going branches, and the first arrival at a distance is
the earliest crossing of any branch, so the 410 and 660 km triplications
are handled. Past the ray that grazes the core–mantle boundary the time
continues along that ray's slowness (Pdiff, Sdiff). There are no core
phases (PKP, SKS), and no ellipticity or station elevation corrections.

IASP91 comes from its published polynomials, AK135 from its velocity–depth
nodes (embedded in the example), linear in depth between them, down to the
core–mantle boundary at 2889 km (IASP91) and 2891.5 km (AK135).
Regenerating either table gives the committed file byte for byte; the
example's test (`cargo test -p qn-velocity --example iasp91_table`, part of
`cargo test --workspace`) regenerates both and compares.

### Checks

`cargo run --release -p qn-velocity --example iasp91_table -- [ak135] --check`
(under a minute) prints:

| check | IASP91 | AK135 |
|---|---|---|
| homogeneous sphere, straight chords, 1–90° | max error 0.0000 s | 0.0000 s |
| 0.5 km shells against 0.25 km shells | max difference 0.0003 s | 0.0002 s |
| linear interpolation at the midpoints between nodes, P | ≤ 0.36 s from 5° to 100°, ≤ 0.93 s below 5° | the same |
| the same, S | ≤ 0.72 s from 5° to 100°, ≤ 1.61 s below 5° | ≤ 0.72 s, ≤ 1.56 s |

Against ObsPy 1.5.2 TauP (`crates/qn-velocity/tests/taup_parity.rs`,
fixture and command in `crates/qn-velocity/tests/fixtures/taup/`): first P
and S (core phases left out) at 1015 points per model, 0.5–95° and 0–600 km,
mean / largest |table − TauP|:

| model | P | S |
|---|---|---|
| IASP91 | 0.023 / 0.461 s | 0.026 / 0.635 s |
| AK135 | 0.023 / 0.461 s | 0.026 / 0.412 s |

The largest errors are all at 10 km and 1.25°, where the first arrival turns
from the crustal wave to Pn (Sn) between two distance nodes.

The IASP91 table against reference values (`crates/qn-velocity/tests/global.rs`):

| value | table | reference |
|---|---|---|
| P, surface source, 30° | 370.3 s | 370.3 s (IASP91) |
| S, surface source, 30° | 670.3 s | 670.3 s (IASP91) |
| P, 55 km source, 67° | 647.05 s | 647.04 s (TauP iasp91, the ObsPy `TauPyModel` example) |
| P straight down from 35 km | 5.8 s | 20/5.8 + 15/6.5 = 5.756 s |
| S straight down from 35 km | 10.0 s | 20/3.36 + 15/3.75 = 9.952 s |

The larger interpolation error below 5° comes from the 0.5° distance step
on the near-source hyperbola; it stays well inside the teleseismic check's
6 s pick tolerance.
