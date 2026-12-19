# JMA station-height tables (`tests/jma_parity.rs`)

`jma_elevation.csv`: rows of the Japan Meteorological Agency's official
travel-time tables for stations off sea level, at source depths 0, 4, 10,
20, 40, 60, 100, 150, 200, 300, 400 and 600 km and distances 0, 6, 10, 20,
30, 50, 75, 100, 150, 200, 300, 400, 500, 700, 1000, 1500 and 2000 km (all
nodes of JMA's grid; 204 rows per table, 2652 in all):

- JMA2001A (`tjma2001h.zip`, the JMA2001 structure with the station at a
  height): `tjma2001h.+00500`, `+01000`, `+02000` (0.5, 1, 2 km up) and
  `tjma2001h.-00500` (0.5 km down);
- JMA2020A/B/C (`tjma2020a.zip`, `tjma2020b.zip`, `tjma2020c.zip`, the
  sea-floor tables): `tjma2020?.-01000`, `-03000`, `-06000` (1, 3, 6 km
  down).

Columns: `model,elevation_m,depth_km,distance_km,p_s,s_s` (the station's
height in metres, negative below sea level; times as JMA writes them, to
1 ms).

Source: 出典：気象庁ホームページ（https://www.data.jma.go.jp/eqev/data/bulletin/catalog/appendix/trtime/trt_j.html）,
under the Public Data License 1.0 of the Government of Japan (PDL1.0). The
rows are copied as published; only their selection is ours (加工して使用).

Made on 2026-12-19 from the zips downloaded from that page, offline, from
the repository root (the zips are read as data, never extracted):

```sh
python3 -I crates/qn-velocity/tests/fixtures/jma/make_jma_elevation.py <directory with the zips>
```

The test compares the catalogue's JMA tables (the station-at-sea-level
tables, `assets/traveltime/regional/japan/`) plus QuakeNeko's station-height
term with these rows and pins the mean and largest differences per table and
phase.
