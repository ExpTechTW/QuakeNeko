# `iasp91_tt.txt`, `ak135_tt.txt`

First-arrival P and S travel times, in seconds, from a source 0–700 km deep
to a receiver at the surface 0–100° away, in two global 1-D models
(`qn_velocity::GlobalTravelTimes`, bilinear in distance and depth;
`qn_velocity::GlobalModel`):

- `iasp91_tt.txt`: IASP91 (Kennett & Engdahl 1991). The automatic monitor's
  teleseismic check reads it.
- `ak135_tt.txt`: AK135 (Kennett, Engdahl & Buland 1995). The review desk
  locates every event in the chosen model and in AK135 and keeps the AK135
  solution when the picks fit it clearly better, or in AK135 alone when the
  stations lie outside the chosen regional model's area
  (`qn_pipeline::locate::locate_chosen_or_global`).

Grid (both): distance every 0.5° (201 values); 39 source depths, every 5 km
through the crust and denser around IASP91's first-order changes (20, 35,
120, 210, 410, 660 km). Times are rounded to 0.1 s. About 98 KB each.
`ak135_tt.txt` also gives its upper crust (`surface_velocity_kms 5.8 3.46`),
through which a station's height is added; a table without that line uses
IASP91's (5.8, 3.36 km/s).

## How they were produced

```text
cargo run --release -p qn-velocity --example iasp91_table > assets/velocity/iasp91_tt.txt
cargo run --release -p qn-velocity --example iasp91_table -- ak135 > assets/velocity/ak135_tt.txt
```

`crates/qn-velocity/examples/iasp91_table.rs` (named for the first table it
wrote) traces rays exactly through the model cut into 0.5 km spherical
shells of constant velocity: 30 000 slownesses per source depth, up-going
and down-going branches, and the first arrival at a distance is the earliest
crossing of any branch, so the 410 and 660 km triplications are handled.
Past the ray that grazes the core–mantle boundary the time continues along
that ray's slowness (Pdiff, Sdiff). There are no core phases (PKP, SKS), and
no ellipticity or station elevation corrections.

IASP91 comes from its published polynomials, AK135 from its velocity–depth
nodes (the values of ObsPy 1.5.2's `obspy/taup/data/ak135.tvel`, TauP's
AK135, embedded in the example), linear in depth between them, down to the
core–mantle boundary at 2889 km (IASP91) and 2891.5 km (AK135).
Regenerating `iasp91_tt.txt` gives the committed file byte for byte.

## Checks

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
