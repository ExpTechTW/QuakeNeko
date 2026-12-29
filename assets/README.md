# Assets

Data files the program reads. Everything here is loaded by the engine
(`crates/`); the page has no files in this folder.

| Folder | Holds | Origin | Licence | Made with | Loaded by |
|---|---|---|---|---|---|
| [`depth/`](depth/README.md) | `default_depth_0p5.csv.gz`: median earthquake depth per 0.5° cell, for origins whose depth the data cannot fix | USGS ComCat catalogue | public domain | `tool/data/default_depth/build.py` ([README](../tool/data/default_depth/README.md)) | `qn_pipeline::default_depth`, embedded |
| [`fonts/`](fonts/README.md) | the three faces of the report image | Noto Sans CJK TC, Noto Sans TC, M+ 2p | SIL Open Font License 1.1 (Noto); the M+ Fonts Project's own terms (M+) | HarfBuzz `hb-subset` (the two Noto subsets) | `qn_engine::assets::load_report_fonts`, bundled as resources of the desktop app |
| `gf/` | `gf_taiwan_reg.bin.zst`: regional Green's functions of Taiwan for the CMT (Mw\*), in the `GFS2` form ([below](#the-greens-function-store)) | a Pyrocko store that gdms-server's `build_gf_store.py` (outside this repository) computed for the crust in `traveltime/regional/taiwan/taiwan_1d.vel.gz` | not stated in the repository | the `pack_store` test, from the plain store | `qn_engine::assets::load_gf_store`, bundled as a resource, never embedded |
| `map/` | `basemap.bin` (`EQBM` v2, zoom 8 Web Mercator): coastlines, and Taiwan's counties and townships with their names | land: Natural Earth 1:50m land and 1:10m minor islands; Taiwan layers: not stated in the repository | not stated in the repository | `tool/data/build_basemap.py`: downloads Natural Earth, replaces the land layer and copies the Taiwan layers from the existing file | `crates/qn-report/src/basemap.rs`, embedded |
| `models/` | `phasenet_ethz_100hz.onnx`: the P and S picker | SeisBench PhaseNet, weights `ethz` version 2, exported by gdms-eq's `tools/export_ethz100.py` (outside this repository) | not stated in the repository | that script; the [picker fixtures](../crates/qn-picker/tests/fixtures/README.md) compare the file with SeisBench | `qn_engine::assets::PHASENET_ONNX` and `qn_picker::PhaseNet`, embedded |
| `stations/` | `GDMSstations.csv`: 685 Taiwan stations (152 CWASN, 533 TSMIP), no header, columns `network,station,latitude,longitude,elevation_m` | the station list of gdms-eq (outside this repository) | not stated in the repository | no script | `qn_engine::assets::GDMS_STATIONS_CSV`, embedded, parsed by `qn_pipeline::load_station_csv` |
| [`traveltime/`](traveltime/README.md) | the travel-time catalogue: `catalog.toml` and every velocity model, table and station term it names | per model: `source` and `citation` in `catalog.toml` | per model: `licence` in `catalog.toml` | see its README | `qn_velocity::catalog`, embedded by `crates/qn-engine/build.rs` |

The PhaseNet model takes 3001 samples at 100 Hz of the components Z, N and E
and gives the probabilities of P, S and noise. Removing the mean and dividing by
the peak are part of the model file.

"Embedded" files are part of the binary. "Bundled" ones lie beside it and are
listed in `apps/desktop/src-tauri/tauri.conf.json`: a new font or a renamed
store needs a change there too.

The worldwide station catalogue is not an asset. It is
`data/stations-global.tsv.gz`, built by `tool/data/build_station_catalog.py`,
and the app downloads it. The same holds for the depths, slabs, tide gauges and
coasts of the tsunami simulation in [`data/tsunami/`](../data/tsunami/README.md).

## The Green's-function store

`GFS1` is the plain form: 32-bit samples up to 1 Hz. The inversion uses nothing
above 0.1 Hz, so the asset is in the compact form, `GFS2`: every second sample
after a low-pass, as whole numbers of at most 12 bits, stored as differences.
Reading puts the samples between them back. The program reads both forms; the
layout is described in `crates/qn-magnitude/src/gf_compact.rs`.

`GFS2` loses a little, so pack a store from its plain original, never from the
asset. The plain original of this one is in the git history:

```sh
git show 53a9835:assets/gf/gf_taiwan_reg.bin.zst > plain.bin.zst
QN_GF_SOURCE=$PWD/plain.bin.zst QN_GF_TARGET=$PWD/compact.bin \
  cargo test --release -p qn-magnitude pack_store -- --ignored --nocapture
zstd -19 -f compact.bin -o assets/gf/gf_taiwan_reg.bin.zst
```

`pack_store` prints how far the two are apart in the bands of the inversion and
fails when 1 % of the nodes differ by 0.3 % of their peak or more, or one by 2 %.
Then compare the solutions of 400 synthetic earthquakes made with the plain
store:

```sh
QN_GF_SOURCE=$PWD/plain.bin.zst cargo test --release -p qn-magnitude --lib -- \
  --ignored --nocapture the_asset_gives_the_solutions_of_the_plain_store
```

It fails unless 99 % have the same place, time, quality and stations and every
Mw agrees within 0.01.

`QN_GF_STORE=<file>` makes the program read another store.
