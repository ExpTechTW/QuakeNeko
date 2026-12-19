# USA: NEIC regional models and the SCSN Hadley-Kanamori model

| id | model | files | box (approximate) |
|---|---|---|---|
| `neic_wus` | NEIC WUS: U.S. earthquakes west of the Great Plains | `neic_wus.tt.gz` (table), `wus.mod.gz` (profile) | 31–50° N, 125–104° W; stations within 1°, sources within 900 km |
| `neic_cus` | NEIC CUS: U.S. earthquakes east of the Rocky Mountains | `neic_cus.tt.gz`, `cus.mod.gz` | 24–50° N, 104–66° W; 1°, 900 km |
| `neic_ogs` | NEIC OGS: the Oklahoma Geological Survey's model, between the two | `neic_ogs.tt.gz`, `ogs.mod.gz` | 33.6–37° N, 103–94.4° W; 0.5°, 300 km |
| `scsn_hk` | SCSN Hadley-Kanamori: southern California | `scsn_hk.vel.gz` | 32–37° N, 121–114° W; 0.5°, 300 km |

The boxes are approximate: NEIC's regionalisation is not published with
the models, and SCSN's network area is drawn round.

## NEIC WUS, CUS, OGS

Source: the USGS National Earthquake Information Center's travel-time
package, https://code.usgs.gov/ghsc/neic/algorithms/neic-traveltime,
`models/mwus.mod`, `mcus.mod`, `mogs.mod` (crustal models spliced onto
AK135; the package's README describes them as above). Licence: public
domain in the United States (USGS) and CC0 1.0 Universal elsewhere (the
package's `LICENSE.md`). Citation: U.S. Geological Survey, National
Earthquake Information Center, neic-traveltime earth models wus, cus, ogs.

- `wus.mod.gz`, `cus.mod.gz`, `ogs.mod.gz`: NEIC's files, gzip-compressed
  with `qn_velocity::gz::compress` and otherwise unchanged. Format: a header
  `name samples [radii]`, then one sample per line from the centre out:
  index, radius km, density, vpv, vph, vsv, vsh, eta, Qμ, Qκ (the package's
  README leaves density out of its column list; AK135's centre values,
  13.0122 g/cm³, 11.2622 and 3.6678 km/s, place it). QuakeNeko reads depth
  = 6371 km − radius, vpv and vsv (`profile_format = "neic"`,
  `qn_velocity::VelocityProfile`); the crust is isotropic, so vpv = vph.
- `neic_*.tt.gz`: first-arrival tables computed by QuakeNeko from those
  profiles (the tables AGPL-3.0-only, as the rest of QuakeNeko):

  ```text
  cargo run --release -p qn-velocity --example iasp91_table -- regional
  cargo run --release -p qn-velocity --example iasp91_table -- neic_wus [--check]
  ```

  Rays are traced exactly through the profile, linear between its samples,
  cut into spherical shells of 0.5 km (0.1 km above 10 km) and at its
  discontinuities, down to 1000 km: first P and S for a surface receiver,
  0–2000 km (every 2 km to 50 km, 5 km to 500 km, 10 km beyond: 266
  distances) from sources 0–700 km deep (JMA's 106 depths), to 1 ms. Every
  shell's turning rays are sampled, and the ray that bounds a shadow runs on
  along its edge: under the CUS and OGS Moho the S slowness r/v grows with
  depth, no S ray turns there, and Sn is that head wave. About 180 KB each.
  Each table's `surface_velocity_kms` (the profile's top) carries a
  station's height.
- The model's 1-D layered model is the profile averaged into layers
  (`VelocityProfile::layered`, named "<name> 1-D").

Checks (`--check`; `crates/qn-velocity/tests/neic_parity.rs`; the
example's tests):

| check | WUS | CUS | OGS |
|---|---|---|---|
| 0.5 km against 0.25 km shells, P / S max | 0.0003 / 0.0027 s | 0.0003 / 0.0116 s | 0.0017 / 0.0029 s |
| bilinear interpolation at the cell midpoints, P max: sources above 50 km, < 200 / 200–1000 / > 1000 km | 0.09 / 0.01 / 0.02 s | 0.07 / 0.02 / 0.02 s | 0.11 / 0.10 / 0.08 s |
| the same, deeper sources | 0.01 / 0.11 / 0.13 s | 0.01 / 0.11 / 0.13 s | 0.01 / 0.11 / 0.13 s |
| the same for S, sources above 50 km | 0.16 / 0.06 / 0.01 s | 0.11 / 0.04 / 0.04 s | 0.20 / 0.17 / 0.15 s |
| the same for S, deeper | 0.02 / 0.24 / 0.25 s | 0.02 / 0.24 / 0.36 s | 0.02 / 0.23 / 0.25 s |
| ObsPy TauP through the same profile, 160 nodes, P mean / max | 0.0003 / 0.0010 s | 0.0002 / 0.0020 s | 0.0003 / 0.0030 s |
| the same, S (Sn where TauP has none: CUS 58, OGS 49 nodes) | 0.0006 / 0.0050 s | 0.0020 / 0.0129 s | 0.0005 / 0.0091 s |

The deep-source interpolation maxima are the 410 and 660 km triplications.
TauP leaves Sn out under CUS's and OGS's mantle (27 of its S are empty, a
shadow, and elsewhere its first S is a later crustal wave); the test takes
the earlier of TauP and the Moho head wave it integrates itself. Traced
the same way, NEIC's `mak135.mod` gives the catalogue's AK135 table to
within its 0.1 s rounding (max 0.050 s at the nodes to 18°), its velocities
being AK135's published nodes exactly.

## SCSN Hadley-Kanamori

The Hadley-Kanamori 1-D model the Southern California Seismic Network has
long located with, as tabulated on SCECpedia
(https://strike.scec.org/scecpedia/Hadley-Kanamori): Vp 5.5, 6.3, 6.7 and
7.8 km/s from 0, 5.5, 16 and 32 km (the last a half-space), Vs = Vp / 1.73.
`scsn_hk.vel.gz` is those values typed into the catalogue's `.vel` format
(`top vp` lines and a `vpvs 1.73` line), gzip-compressed. The values are
facts from the publications; the file is AGPL-3.0-only as the rest of
QuakeNeko. Citations: Hadley, D. & Kanamori, H. (1977). Seismic structure
of the Transverse Ranges, California. *Geol. Soc. Am. Bull.* 88,
1469–1478; Hutton, K., Woessner, J. & Hauksson, E. (2010). Earthquake
monitoring in southern California for seventy-seven years (1932–2008).
*Bull. Seismol. Soc. Am.* 100, 423–446.
