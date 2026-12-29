# W-phase fixtures — Syngine Green's functions and a synthetic

Used by the unit tests of `qn_magnitude::wphase` (`src/wphase.rs`,
`include_bytes!`): `greens_match_syngine` checks that the Green's
functions combined by `WGreens::synthetic` (rotation, signs, geocentric
geometry) reproduce Syngine's own synthetic of the same moment tensor, and
the inversion tests build their synthetic records from the same Green's
functions.

## Source

IRIS Syngine (EarthScope, <https://service.earthscope.org/irisws/syngine/1/>),
model `prem_a_10s` (anisotropic PREM, 10 s; Instaseis), retrieved
2026-12-30.

The geometry: a source on the equator at 0°E, 30 km deep; a receiver at
geocentric latitude 30° (geographic 30.16692385°, WGS84) and longitude
`acos(cos 45° / cos 30°)` = 35.26438968°E, so that the geocentric distance
is exactly 45° (Syngine converts geographic latitudes to geocentric ones
before computing distances and azimuths).

| file | what | request |
|---|---|---|
| `gf_prem_a_10s_d30000_x4500_t2000.qngf` | the Green's functions (ZSS ZDS ZDD RSS RDS RDD TSS TDS) for a 30 km source at 45°, 2 s, 651 samples from the origin, displacement (m), as `WGreens::to_bytes` writes them (magic `QNWGF2`, little-endian, `f32` samples) | read off the Z, R and T synthetics of `PROBE_TENSOR` at the north pole, 30 km deep, at the three places of `GfKey::probes` |
| `syngine_zne.csv` | Syngine's Z, N, E synthetic (m, columns `z,n,e`, 651 rows every 2 s from the origin) of the tensor `[Mrr, Mtt, Mpp, Mrt, Mrp, Mtp]` = `[1.0, −0.4, −0.6, 0.7, −0.3, 0.5] × 10¹⁹` N·m at that receiver | the source at 0°, 0°, `components=ZNE` |

Both are asked for by POST at `/irisws/syngine/1/query`
(`qn_net::SyntheticRequest`) with `origintime=1970-01-01T00:00:00`,
`starttime=0`, `endtime=1300`, `dt=2`, `units=displacement`,
`format=miniseed`.

Both are written, and checked against each other (relative residual below
10⁻⁴; 4·10⁻⁸ on 2026-12-30), by the network test

    QN_WRITE_FIXTURE=1 cargo test -p qn-engine --release --test wphase_parity -- --ignored --nocapture syngine_conventions

(`crates/qn-engine/tests/wphase_parity.rs`), which builds the requests with
`qn_net::SyngineClient`.
