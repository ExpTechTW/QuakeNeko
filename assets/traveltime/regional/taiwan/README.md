# Taiwan

The Taiwan models of the travel-time catalogue (`../../catalog.toml`). All
three hold in TW-PS-H14's grid, 21.3–26.1° N, 119–125° E (stations within
1° of it belong to the network, sources within 900 km are within reach), and
share the station terms. Every file is gzip (`qn_velocity::gz::compress`);
`gunzip -c` gives the original.

| file | model (id) | source |
|---|---|---|
| `taiwan_h14_1d.vel.gz` | Taiwan H14 1-D (`taiwan_h14_1d`, the default) | TW-PS-H14 averaged horizontally over 22.0–25.3° N, 120.1–121.9° E and made into layers by the harmonic mean of velocity within each (the travel-time-preserving average); gdms-eq `resource/taiwan_h14_1d.vel` |
| `taiwan_1d.vel.gz` | Taiwan 1-D (`taiwan_1d`) | the Taiwan crust (Moho 33 km) gdms-server builds its regional Green's-function store from; gdms-eq `resource/taiwan_1d.vel` |
| `tw_ps_h14.bin.gz` | TW-PS-H14 3-D (`tw_ps_h14`) | IRIS EMC `TW-PS-H14.nc`, converted to the `TWH14` format by gdms-eq `tools/export_h14.py` (`resource/tw_ps_h14.bin`, 1 MB, 151 KB compressed): Vp and Vs on a 0.08° grid, 27 depths from −5 to 300 km; its 1-D fallback is Taiwan H14 1-D |
| `station_terms.csv.gz` | the station terms of all three | gdms-eq `resource/station_terms.csv`: static P and S terms of 74 stations, estimated on the 3-D travel times from the 2012–2026 events (`loc`: the instrument each was estimated on) |

A `station_terms_ssst.csv` (source-specific terms, gdms-eq's format) put
beside `station_terms.csv.gz` in the extracted catalogue is read too; none is
bundled.

The `.vel` files are one layer per line, `top vp vs` (km below sea level,
km/s), the last a half-space; their headers say more.

## Citation and licence

TW-PS-H14, and the H14 1-D average derived from it: Huang, H.-H., Wu,
Y.-M., Song, X., Chang, C.-H., Lee, S.-J., Chang, T.-M. & Hsieh, H.-H.
(2014). Joint Vp and Vs tomography of Taiwan: implications for
subduction–collision orogeny. *Earth Planet. Sci. Lett.* 392, 177–191.
doi:10.1016/j.epsl.2014.02.026. The 3-D model is used as distributed by IRIS
EMC (Earth Model Collaboration), citing the publication.

Taiwan 1-D, the H14 1-D layering and the station terms come from gdms-eq
(ExpTech) and are AGPL-3.0-only, as the rest of QuakeNeko.
