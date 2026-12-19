# Italy: the NEIC central Apennines model

| id | model | files | box (approximate) |
|---|---|---|---|
| `neic_cia` | NEIC CIA: the central Italian Apennines | `neic_cia.tt.gz` (table), `cia.mod.gz` (profile) | 41–44.5° N, 11–15° E; stations within 0.5°, sources within 300 km |

Source: the USGS National Earthquake Information Center's travel-time
package, https://code.usgs.gov/ghsc/neic/algorithms/neic-traveltime,
`models/mcia.mod` (a crust spliced onto AK135). The package's README calls
it the Central Italian Apennines model and also says it "is intended to be
used in parts of California", apparently a slip; the box here is the
central Apennines, drawn round (NEIC publishes no area). Licence: public
domain in the United States (USGS) and CC0 1.0 Universal elsewhere (the
package's `LICENSE.md`). Citation: U.S. Geological Survey, National
Earthquake Information Center, neic-traveltime earth model cia.

- `cia.mod.gz`: NEIC's file, gzip-compressed with `qn_velocity::gz::compress`
  and otherwise unchanged (format: see `../usa/README.md`).
- `neic_cia.tt.gz`: the first-arrival table computed by QuakeNeko from it,
  as the USA tables are (`../usa/README.md`; AGPL-3.0-only):

  ```text
  cargo run --release -p qn-velocity --example iasp91_table -- neic_cia [--check]
  ```

- The model's 1-D layered model is the profile averaged into layers
  (`VelocityProfile::layered`, "NEIC CIA 1-D").

Checks: 0.5 km against 0.25 km shells, max 0.0003 s (P) and 0.0004 s (S);
bilinear interpolation at the cell midpoints, sources above 50 km, P max
0.09 / 0.02 / 0.03 s below 200 / 200–1000 / beyond 1000 km, S 0.15 / 0.07 /
0.03 s (deeper sources: P 0.01 / 0.11 / 0.13 s, S 0.02 / 0.23 / 0.25 s, the
410 and 660 km triplications). Against ObsPy TauP through the same profile
(`crates/qn-velocity/tests/neic_parity.rs`, 160 nodes): P mean 0.0003 s,
max 0.0020 s; S 0.0003 s, 0.0020 s; except one node, a source 6 km deep at
150 km. CIA's crust has a 6.0 km/s layer at 4.5–7.5 km over a 5.55 km/s
one: the last ray that rises from a source in it reaches the surface about
144 km away, beyond which TauP's first P and S turn deeper (1.06 s and
2.14 s later at 150 km) and the table carries the edge ray on (a diffracted
lid wave), as it does for Sn under a slow mantle.
