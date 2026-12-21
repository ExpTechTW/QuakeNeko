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
scope and region, data format (`kind`, `format`), file, velocity profile,
station terms, 1-D fallback, validity box, the roles the app gives it, and
its source, licence and citation. `qn_velocity::catalog` parses it (compiled in as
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
| `ak135_depth_phases` | AK135 depth phases | global | depth_phase_table | `depth_phases` | `global/ak135_depth_phases.tt.gz` |
| `taiwan_1d` | Taiwan 1-D | regional / taiwan | layers | | `regional/taiwan/taiwan_1d.vel.gz` |
| `taiwan_h14_1d` | Taiwan H14 1-D | regional / taiwan | layers | `default` | `regional/taiwan/taiwan_h14_1d.vel.gz` |
| `tw_ps_h14` | TW-PS-H14 3-D | regional / taiwan | grid3d (fallback `taiwan_h14_1d`) | `tables` | `regional/taiwan/tw_ps_h14.bin.gz` |
| `jma2001` | JMA2001 | regional / japan | table (JMA format; profile `vjma2001.gz`) | | `regional/japan/tjma2001.gz` |
| `jma2020a` | JMA2020A | regional / japan | table (JMA format; profile `vjma2020a.gz`) | | `regional/japan/tjma2020a.gz` |
| `jma2020b` | JMA2020B | regional / japan | table (JMA format; profile `vjma2020b.gz`) | | `regional/japan/tjma2020b.gz` |
| `jma2020c` | JMA2020C | regional / japan | table (JMA format; profile `vjma2020c.gz`) | | `regional/japan/tjma2020c.gz` |
| `neic_wus` | NEIC WUS | regional / usa | table (profile `wus.mod.gz`) | | `regional/usa/neic_wus.tt.gz` |
| `neic_cus` | NEIC CUS | regional / usa | table (profile `cus.mod.gz`) | | `regional/usa/neic_cus.tt.gz` |
| `neic_ogs` | NEIC OGS | regional / usa | table (profile `ogs.mod.gz`) | | `regional/usa/neic_ogs.tt.gz` |
| `scsn_hk` | SCSN Hadley-Kanamori | regional / usa | layers | | `regional/usa/scsn_hk.vel.gz` |
| `neic_cia` | NEIC CIA | regional / italy | table (profile `cia.mod.gz`) | | `regional/italy/neic_cia.tt.gz` |
| `ncs_india` | NCS India | regional / india | layers | | `regional/india/ncs_india.vel.gz` |
| `ncs_delhi` | NCS Delhi | regional / india | layers | | `regional/india/ncs_delhi.vel.gz` |
| `ncs_chamoli` | NCS Chamoli | regional / india | layers | | `regional/india/ncs_chamoli.vel.gz` |
| `swarm_default` | Swarm default | generic | layers (Swarm format, Vp/Vs 1.73) | | `generic/swarm_default.txt.gz` |

Every regional model has a validity box; outside Taiwan they are
approximate (each region's README gives them), and none takes a station of
Taiwan's network (a test checks the GDMS station list). A regional table
needs a 1-D model for association, magnitudes and the locator's fallback:
the regional tables here have no `fallback` but a velocity `profile` (the
structure or model the table comes from), and their 1-D model is that
profile averaged into layers (`qn_velocity::VelocityProfile::layered`,
named "<name> 1-D"). Choosing a model by its id works for every model
above (settings take any catalogue id). The review desk also tries up to
two models of other regions whose validity box holds the picked stations
and reaches the start, the smallest box first (JMA2020A, B or C before
JMA2001; 3-D models left out), and keeps one only when the picks fit it
more than 10 % better than the chosen model, or the chosen model's box
does not hold them (`qn_pipeline::models::other_region_models`,
`qn_pipeline::locate::locate_desk`). The event's magnitudes then take
their windows within 1000 km from the 1-D model of the regional model the
origin was located in (JMA2001's "JMA2001 1-D", say), and from AK135
beyond (`qn_pipeline::magnitude::located_regionally`); an origin in a
global table, Swarm's default or a custom model uses the `default` model's.

The three Taiwan models share `regional/taiwan/station_terms.csv.gz` and the
validity box of TW-PS-H14's grid (21.3–26.1° N, 119–125° E, stations within
1°, sources within 900 km). The roles: `default`, the model a locate uses
unless another is chosen and the monitor's 1-D model; `tables`, the 3-D
model whose station tables are built in the background; `desk_global`, the
global table the review desk locates in beside the chosen model;
`teleseism`, the global table of the monitor's teleseismic sentinel;
`depth_phases`, the table of teleseismic depth phases a focal depth is
measured with (below).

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
- **AK135 depth phases** — computed by QuakeNeko from the same AK135
  nodes (below); the table AGPL-3.0-only. The model: Kennett, Engdahl &
  Buland (1995), above. The method it serves, focal depths from
  teleseismic depth phases: Engdahl, E. R., van der Hilst, R. & Buland, R.
  (1998). Global teleseismic earthquake relocation with improved travel
  times and procedures for depth determination. *Bull. Seismol. Soc. Am.*
  88, 722–743; Bondár, I. & Storchak, D. (2011). Improved location
  procedures at the International Seismological Centre. *Geophys. J. Int.*
  186, 1220–1244.
- **Taiwan 1-D, Taiwan H14 1-D, TW-PS-H14 3-D, the Taiwan station terms** —
  see [regional/taiwan/README.md](regional/taiwan/README.md).
- **JMA2001, JMA2020A/B/C** — 出典：気象庁ホームページ（https://www.data.jma.go.jp/eqev/data/bulletin/catalog/appendix/trtime/trt_j.html）.
  The Japan Meteorological Agency's official travel-time tables and velocity
  structures, under the Public Data License 1.0 of the Government of Japan
  (公共データ利用規約 第1.0版, PDL1.0); bundled unchanged (gzip only) and
  used processed (加工して使用: interpolated, with a station-height term
  and a layered 1-D model derived from the structure). Ueno, H. et al.
  (2002), *Quarterly Journal of Seismology* 65, 123–134 (JMA2001). See
  [regional/japan/README.md](regional/japan/README.md).
- **NEIC WUS, CUS, OGS, CIA** — the USGS NEIC's regional earth models
  (https://code.usgs.gov/ghsc/neic/algorithms/neic-traveltime), public
  domain in the United States and CC0 1.0 elsewhere; the tables are
  computed by QuakeNeko from them (AGPL-3.0-only). See
  [regional/usa/README.md](regional/usa/README.md),
  [regional/italy/README.md](regional/italy/README.md).
- **SCSN Hadley-Kanamori** — Hadley & Kanamori (1977), Hutton et al.
  (2010), as tabulated on SCECpedia. See
  [regional/usa/README.md](regional/usa/README.md).
- **NCS India, Delhi, Chamoli** — the National Center for Seismology's
  models, as printed in its monthly bulletin; Lienert et al. (1986). See
  [regional/india/README.md](regional/india/README.md).
- **Swarm default** — USGS Swarm's HYPO71 crustal model
  (`DefaultVelocityModel.txt`, `vp top` per line), Vs = Vp / 1.73 as Swarm's
  default ratio; public domain (U.S. Geological Survey software).

These credits live here, in each region's README and in each model's
`licence` field; the desktop app's About view (`apps/desktop/src/shell/AboutSettings.tsx`)
shows only the version and updates and has no credits or licences section.

## Adding a model

Put its file, gzip-compressed with
`cargo run -p qn-velocity --example gzip_asset -- <in> <out.gz>`, under the
folder of its scope and region, and add a `[[model]]` entry to
`catalog.toml` (a regional model needs its validity box; give `source`,
`licence` and `citation`, and add it to the table above). Nothing else in
the engine is needed when its format is one the catalogue reads (`layers` in `vel` or
`swarm` format, `table` in QuakeNeko's `qn` or JMA's `jma` format,
`grid3d`, `depth_phase_table`; a table's `profile` in JMA's or NEIC's format); a new format is a
new `format` or `kind` and its loader in `qn_velocity::catalog`. A table
computed from a profile (QuakeNeko's format, with a `profile`) is written
by `cargo run --release -p qn-velocity --example iasp91_table -- <id>`
(see the regional tables below). The page's model menu lists the models
the engine serves from the catalogue (`config.velocity_models`), grouped by
region, under each model's name in the page's language. A new model needs
that name in every locale (`velocity.model.<id>` in
`apps/desktop/src/i18n/locales/*.json`) and its line in the page's copy of
the catalogue for the first frame (`BUNDLED_VELOCITY_MODELS` in
`apps/desktop/src/engine/client.ts`), which the page's tests check; a new
region needs its label (`apps/desktop/src/event/panel.ts`, `REGION_KEYS`).

## The global tables (`global/`)

First-arrival P and S travel times, in seconds, from a source 0–700 km deep
to a receiver at the surface 0–100° away, in two global 1-D models
(`qn_velocity::GlobalTravelTimes`, bilinear in distance and depth):

- `iasp91.tt.gz`: IASP91. The automatic monitor's teleseismic check reads it.
- `ak135.tt.gz`: AK135. The review desk locates every event in AK135 beside
  the regional models (the chosen one, other regions' that hold the
  stations) and keeps the AK135 solution when the picks fit it more than
  10 % better than the best regional one, or when no regional model holds
  the stations (`qn_pipeline::locate::locate_desk`).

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

## The depth-phase table (`global/ak135_depth_phases.tt.gz`)

Teleseismic depth phases in AK135, for a receiver at the surface: the
travel times of P (the first arrival), pP (P up from the source, reflected
at the free surface, then P down and back up) and sP (S up, converted to P
at the surface, then the same P ray), in seconds, from a source 0–700 km
deep (every 2 km, 351 depths) to 15–100° away (every 0.5°, 171
distances), to 0.01 s. The delays pP − P and sP − P grow with the source's
depth and hardly with its distance; they are what measures a teleseismic
focal depth (Engdahl, van der Hilst & Buland 1998; Bondár & Storchak
2011). `qn_velocity::DepthPhaseTable` reads it through the catalogue
(`DepthPhaseTable::bundled(dir)`, the model with the `depth_phases` role,
read once per directory): `times(Δ, z)` gives the three times, `delays(Δ,
z)` the two delays, `time(phase, Δ, z)` one phase, all bilinear between
the nodes and `None` outside the grid or next to a blank node.

The three phases come from the same rays, so the delays are consistent:
each is the earliest of its branches at a distance (the upper mantle's
triplications), goes on along the core-grazing ray's slowness beyond it
(Pdiff, pPdiff, sPdiff), and is blank (`-`) where it does not reach. P and
sP reach every node; pP is blank at 3 923 of its 60 021 nodes, the shorter
distances from deep sources (from 15.5° at 100 km, 25° at 600 km, 37° at
700 km; a source just below 410 or 660 km has pP begin farther, its
near-horizontal rays running along the discontinuity). There are no core
phases, no water layer (pwP), no ellipticity and no station elevation.
The P column is the first arrival `ak135.tt.gz` holds (the same model
and shells along other slownesses, within 0.0006 s of that table's
tracer), to 0.01 s instead of 0.1 s.

The file (QuakeNeko's text, documented in `qn_velocity::depth_phases`):
`#` comments, `name`, the distances (`delta_first_deg`, `delta_step_deg`,
`delta_count`), the depths (`depth_first_km`, `depth_step_km`,
`depth_count`), then one row per phase and depth, `P|pP|sP <depth km>` and
the 171 times. 1.25 MB of text, 489 KB compressed (the desktop app embeds
it).

### How it was produced

```text
cargo run --release -p qn-velocity --example iasp91_table -- ak135_depth_phases
```

(under a second; `--out <path>` writes elsewhere). The example traces
AK135, from the same nodes as `ak135.tt.gz`, cut into 0.5 km spherical
shells of constant velocity down to the core, along one set of slownesses
shared by every source depth: 30 000 even ones from 0 to the surface's,
plus each source's horizontal P and S rays and the core-grazing ray. For a
slowness `p`, U is the leg from the source up to the surface and F the P
ray from the surface down to its turning point; in distance and time the
down-going P is 2F − U, the up-going P is U, pP is U + 2F and sP is
U<sub>S</sub> + 2F. P and pP take the slownesses up to the source's
horizontal P ray, sP those up to its horizontal S ray (its P leg may turn
above the source). Regenerating gives the committed file byte for byte;
the example's test (`cargo test -p qn-velocity --example iasp91_table`)
regenerates it and compares.

### Checks

`cargo run --release -p qn-velocity --example iasp91_table -- ak135_depth_phases --check`
(about ten seconds) prints:

| check | P | pP | sP |
|---|---|---|---|
| homogeneous sphere, 15–70°: straight chord (P), Fermat's reflected ray (pP, sP) | 0.000012 s | 0.000002 s | 0.000002 s |
| against the first-arrival tables' tracer, 14 depths | 0.0006 s | | |
| 0.5 km against 0.25 km shells, 14 depths | 0.006 s | 0.028 s | 0.006 s |
| bilinear interpolation at the midpoints between nodes, 30–90° | ≤ 0.018 s | ≤ 0.020 s | ≤ 0.022 s |

and in 30–90° the delays interpolate to 0.036 s (pP − P) and 0.038 s
(sP − P) at most, both at the Moho (35 km, between two depth nodes), and
to 0.0003 s on average. Over the whole table the interpolation error
averages 0.0015–0.0043 s; it reaches 0.17–0.18 s for P and sP where a
triplication's branches cross between nodes below 30°, and for pP 5.5 s
at 411 km and 22°, where pP from just below the 410 km discontinuity
begins 1.5° farther than from on it and the earliest pP there changes
branch between two depth nodes.

Against ObsPy TauP's AK135 (ObsPy 1.5.0;
`crates/qn-velocity/tests/depth_phases.rs`, fixture and command in
`crates/qn-velocity/tests/fixtures/taup/`): the earliest P, pP and sP at
174 points, 10, 33, 80, 150, 300 and 600 km deep and 25–95° every 2.5°,
mean / largest |table − TauP|:

| P | pP | sP | pP − P | sP − P |
|---|---|---|---|---|
| 0.0030 / 0.0070 s | 0.0030 / 0.0080 s | 0.0029 / 0.0070 s | 0.0032 / 0.0100 s | 0.0033 / 0.0100 s |

that is, the table's rounding to 0.01 s. The same test file checks what
the physics says: the delays are 0 from the surface and within 0.015 s of
`pP − P = 2zη_P`, `sP − P = z(η_P + η_S)` in the top layer; pP − P and
sP − P grow with depth at every distance from 30° to 90° and sP − P is the
larger; they change by at most 0.45 % per 0.5° there beyond the rounding.

## The regional tables (`regional/`)

- **Japan** (`regional/japan/`): JMA's official tables, read in JMA's own
  format (`format = "jma"`: `P tp S ts depth distance` rows on JMA's grid,
  106 depths to 700 km × 236 distances to 2000 km, 1 ms), with JMA's
  velocity structures as their profiles. About 0.98 MB compressed for the
  four models. They are exact at JMA's nodes; traced through JMA's
  structure in a spherical Earth, linear between its 0.5 km nodes, the
  example reproduces them to 0.001 s on average (0.005 s P, 0.007 s S at
  most for JMA2001). QuakeNeko's station-height term is within a few
  hundredths of a second of JMA's height tables for land stations and
  0.07–0.15 s on average for sea-floor stations 6 km down: see
  [regional/japan/README.md](regional/japan/README.md).
- **USA and Italy** (`regional/usa/`, `regional/italy/`): tables computed
  by `crates/qn-velocity/examples/iasp91_table.rs` from the NEIC models
  (`cargo run --release -p qn-velocity --example iasp91_table -- regional`
  writes all four): first P and S to 2000 km (266 distances, every 2 km to
  50 km, 5 km to 500 km, 10 km beyond) from sources 0–700 km deep (JMA's
  106 depths), rays traced exactly through the profile in 0.5 km spherical
  shells (0.1 km above 10 km), to 1 ms, about 180 KB each. The example's
  test regenerates their headers and some rows byte for byte. Against
  ObsPy TauP through the same profiles, at 160 nodes per model, they agree
  to 0.002 s on average and 0.013 s at most
  (`crates/qn-velocity/tests/neic_parity.rs`; Sn as a head wave where TauP
  has none), but for one CIA node in a crustal shadow, where the table is
  1–2 s earlier. See the regions' READMEs.
- **India** and southern California's **Hadley-Kanamori** model are flat
  1-D layers (`kind = "layers"`), the published values typed in.

Adding the regional models added about 1.72 MB of compressed data to the
catalogue (and so to the desktop app, which embeds it).
