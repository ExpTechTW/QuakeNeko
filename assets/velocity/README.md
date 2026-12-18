# `iasp91_tt.txt`

IASP91 (Kennett & Engdahl 1991) first-arrival P and S travel times, in
seconds, from a source 0–700 km deep to a receiver at the surface 0–100°
away. The automatic monitor's teleseismic check reads it
(`qn_velocity::GlobalTravelTimes`, bilinear in distance and depth).

Grid: distance every 0.5° (201 values); 39 source depths, every 5 km through
the crust and denser around IASP91's first-order changes (20, 35, 120, 210,
410, 660 km). Times are rounded to 0.1 s. About 98 KB.

## How it was produced

```text
cargo run --release -p qn-velocity --example iasp91_table > assets/velocity/iasp91_tt.txt
```

`crates/qn-velocity/examples/iasp91_table.rs` traces rays exactly through
IASP91 cut into 0.5 km spherical shells of constant velocity: 30 000
slownesses per source depth, up-going and down-going branches, and the
first arrival at a distance is the earliest crossing of any branch, so the
410 and 660 km triplications are handled. Past the ray that grazes the
core–mantle boundary the time continues along that ray's slowness (Pdiff,
Sdiff). There are no core phases (PKP, SKS), and no ellipticity or station
elevation corrections.

## Checks

`cargo run --release -p qn-velocity --example iasp91_table -- --check`
(about 2 min) prints:

| check | result |
|---|---|
| homogeneous sphere, straight chords, 1–90° | max error 0.0000 s |
| 0.5 km shells against 0.25 km shells | max difference 0.0003 s |
| linear interpolation at the midpoints between nodes, P | ≤ 0.36 s from 5° to 100°, ≤ 0.93 s below 5° |
| the same, S | ≤ 0.72 s from 5° to 100°, ≤ 1.61 s below 5° |

The table against reference values (`crates/qn-velocity/tests/global.rs`):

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
