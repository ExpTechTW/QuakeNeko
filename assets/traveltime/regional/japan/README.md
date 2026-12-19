# Japan: JMA's official travel-time tables

出典：気象庁ホームページ（https://www.data.jma.go.jp/eqev/data/bulletin/catalog/appendix/trtime/trt_j.html）

The Japan Meteorological Agency's travel-time tables and velocity
structures (走時表・射出角表・速度構造データファイル), from the page above,
under the terms of the JMA website: the Public Data License 1.0 of the
Government of Japan (公共データ利用規約 第1.0版, PDL1.0). QuakeNeko uses
them processed (加工して使用): see "How QuakeNeko uses them" below.

| id | model | table (zip, member) | structure | box (approximate) |
|---|---|---|---|---|
| `jma2001` | JMA2001, JMA's standard model | `tjma2001.gz` ← `tjma2001.zip`: `tjma2001` | `vjma2001.gz` ← `vjma2001.zip` | 24–50° N, 122.5–150° E; stations within 0.25°, sources within 900 km |
| `jma2020a` | JMA2020A, off the Pacific coast of Tohoku (東北太平洋沖用) | `tjma2020a.gz` ← `tjma2020a.zip`: `tjma2020a/tjma2020a.-00000` | `vjma2020a.gz` | 35.5–41.5° N, 141–145.5° E; 0.5°, 300 km |
| `jma2020b` | JMA2020B, Tohoku outer rise (東北アウターライズ用) | `tjma2020b.gz` ← `tjma2020b/tjma2020b.-00000` | `vjma2020b.gz` | 35.5–41.5° N, 143–147° E; 0.5°, 300 km |
| `jma2020c` | JMA2020C, Nankai Trough (南海トラフ用) | `tjma2020c.gz` ← `tjma2020c/tjma2020c.-00000` | `vjma2020c.gz` | 30.5–35° N, 131–139° E; 0.5°, 300 km |

Citations: Ueno, H., Hatakeyama, S., Aketagawa, T., Funasaki, J. &
Hamada, N. (2002). Improvement of hypocenter determination procedures in
the Japan Meteorological Agency. *Quarterly Journal of Seismology* 65,
123–134 (in Japanese) for JMA2001; the page above for JMA2020A/B/C.

## The files

Each file is JMA's file gzip-compressed with `qn_velocity::gz::compress`
(`cargo run -p qn-velocity --example gzip_asset -- <in> <out.gz>`); the
contents are byte for byte JMA's, CRLF line ends included. The tables are
the station-at-sea-level ones: `tjma2001` (identical, but for its line
ends, to `tjma2001h.+00000`, the zero-height table of JMA2001A) and the
`-00000` table of each JMA2020 model (the sea-floor tables go down to
8 km).

- Tables: one line per node, `P <tp> S <ts> <depth km> <distance km>`
  (first P and S, s, to 1 ms), for 106 source depths (every 2 km to 50 km,
  5 km to 200 km, 10 km to 700 km) × 236 epicentral distances (every 2 km
  to 50 km, 5 km to 200 km, 10 km to 2000 km). `qn_velocity::catalog` reads
  them as they are (`format = "jma"`, `GlobalTravelTimes::parse_jma`).
- Structures: one line per 0.5 km, `<vp> <vs> <depth km>`, 0–700 km and
  deeper (`profile_format = "jma"`, `qn_velocity::VelocityProfile`).

## How QuakeNeko uses them

- Times between the nodes are bilinear in distance and depth; at a node
  they are JMA's exactly (`crates/qn-velocity/tests/jma_parity.rs` checks
  all 25 016 nodes of each table).
- A station's height adds `elev × √(1/v₀² − p²)` with `v₀` the structure's
  surface velocity (P 4.8 km/s; S 2.844 km/s for JMA2001, 2.796, 2.759 and
  2.796 km/s for JMA2020A/B/C) and `p` the table's slowness, as for every
  table in the catalogue (`GlobalTravelTimes`). JMA's own height tables are
  not bundled; how far this term is from them is below.
- The model's 1-D layered model (association, magnitudes, the fallback of
  the locator) is the structure averaged into layers
  (`VelocityProfile::layered`: tops at 0, 2, 4, 6, 9, 12, … 200 km and at
  the structure's discontinuities, each layer's velocity the harmonic mean
  over it, a half-space at 200 km), named "<name> 1-D".
- JMA publishes no area for its tables: the boxes are approximate.
  JMA2001's stops at 122.5° E, with a 0.25° station margin, so that no
  station of Taiwan's network (to 122.08° E) counts as Japan's.

## What the tables tell about how JMA built them

`cargo run --release -p qn-velocity --example iasp91_table -- jma2001`
traces first arrivals through JMA's structure with the regional tables'
tracer and compares them with JMA's table at all its nodes:

| structure, Earth | JMA2001 P mean / max | S mean / max |
|---|---|---|
| linear between the 0.5 km nodes, spherical (R = 6371 km), receiver at 0 km | 0.0010 / 0.0045 s | 0.0015 / 0.0072 s |
| each node's velocity held to the next node, spherical | 0.040 / 0.079 s | 0.064 / 0.128 s |
| linear, flat Earth | 3.27 / 16.05 s | 5.66 / 28.85 s |

JMA2020A/B/C behave the same (linear and spherical: mean 0.0009–0.0020 s,
max 0.008–0.018 s at 22–46 km from sources above 10 km). So the tables are
rays through a spherical Earth of radius 6371 km whose structure is linear
between the published 0.5 km nodes, with the receiver at sea level; what is
left is JMA's 1 ms rounding (the mean offset is −0.001 s). The example's
test pins the JMA2001 numbers at six depths.

JMA's height tables (`tjma2001h.zip`, `tjma2020?.zip`) were compared the
same way (scratch analysis, not shipped): they extend the structure above
sea level with its top gradient, place a station below sea level inside the
structure, and measure the distance at the radius of the shallower end of
the ray. Integrating the vertical slowness through the structure that way
reproduces them to a mean of 0.0004–0.003 s.

## The station-height term against JMA's height tables

`crates/qn-velocity/tests/jma_parity.rs` compares the bundled sea-level
table plus QuakeNeko's height term with JMA's own height tables at 204
nodes each (fixture: `crates/qn-velocity/tests/fixtures/jma/`), |ours −
JMA| in s, mean / max / max away from sources above 10 km closer than
20 km:

| table | P | S |
|---|---|---|
| JMA2001A +0.5 km | 0.004 / 0.10 / 0.016 | 0.007 / 0.17 / 0.029 |
| JMA2001A +1 km | 0.009 / 0.20 / 0.028 | 0.016 / 0.35 / 0.050 |
| JMA2001A +2 km | 0.028 / 0.42 / 0.048 | 0.048 / 0.73 / 0.080 |
| JMA2001A −0.5 km | 0.006 / 0.11 / 0.019 | 0.010 / 0.18 / 0.036 |
| JMA2020A −1 km | 0.008 / 0.21 / 0.036 | 0.015 / 0.37 / 0.065 |
| JMA2020A −3 km | 0.028 / 0.62 / 0.110 | 0.049 / 1.10 / 0.197 |
| JMA2020A −6 km | 0.084 / 1.23 / 0.242 | 0.145 / 2.17 / 0.431 |
| JMA2020B −1 / −3 / −6 km | 0.008 / 0.028 / 0.070 mean | 0.014 / 0.049 / 0.122 mean |
| JMA2020C −1 / −3 / −6 km | 0.008 / 0.027 / 0.067 mean | 0.015 / 0.048 / 0.116 mean |

The largest are always a source at 0–2 km nearly below the station. For
land stations the term is good to a few hundredths of a second; for
sea-floor stations several km down (what JMA2020 is for) it is not, and
JMA's way above would bring it to a few thousandths.
