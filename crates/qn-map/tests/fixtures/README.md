# qn-map test fixtures

Tiles laid out as `<source>/<z>/<x>/<y>.<ext>` (what `qn_map::DirLoader` reads;
a missing or empty file is an empty tile). All were fetched once with
`curl -A "QuakeNeko/0.1"`; the tests never use the network.

| path | source | why |
|---|---|---|
| `basemap/6/{52..54}/{27,28}.pbf` | copied from TREM-Lite native `testdata/tiles/6` | byte-for-byte parity with TREM-Lite (`54/28.pbf` is TREM-Lite's empty tile) |
| `terrain/6/{52..54}/{27,28}.png` | copied from TREM-Lite native `testdata/terrain/6` | hillshade parity with TREM-Lite |
| `trem_lite_map_tiles.txt` | copied from TREM-Lite native `testdata/golden/map_tiles.txt` | the golden those tiles must reproduce |
| `basemap/7/{106,107}/{54..56}.pbf` | `https://static.lb.exptech.dev/api/v1/map/tiles/{z}/{x}/{y}.pbf` | Taiwan at z7 (640×800 view centred on 23.7°N 121.0°E) |
| `terrain/7/{106,107}/{54..56}.png` | `https://static.lb.exptech.dev/api/v1/map/terrain/{z}/{x}/{y}.png` | the same view with relief |
| `basemap/9/428/{219,220}.pbf` | basemap, as above | under the z10/z13 views (overzoomed z9) |
| `streets/13/6861/3507.pbf` | `https://static.lb.exptech.dev/api/v1/map/gsi/{z}/{x}/{y}.pbf` | Taipei (Zhongzheng / Da'an), DPIP's OSM street source |
| `streets/13/6863/3533.pbf` | street source, as above | Hualien city |

Goldens:

* `golden/tiles.txt` — what every fixture decodes and cuts to (layer counts,
  index spans, SHA-256 prefixes of the vertex/index buffers and of the names);
  written by `tests/pins.rs` with `UPDATE_GOLDEN=1`.
* `golden/render/*.png` — off-screen renders of the whole widget
  (`tests/render.rs`), made on macOS (Apple GPU, PingFang TC for the names);
  rewritten with `UPDATE_GOLDEN=1`, compared with a tolerance on macOS only.

Re-fetch a tile (only when the server's data changed on purpose):

```sh
curl -sf -A "QuakeNeko/0.1" -o basemap/7/107/55.pbf \
  https://static.lb.exptech.dev/api/v1/map/tiles/7/107/55.pbf
```

then `UPDATE_GOLDEN=1 cargo test -p qn-map` and review the diffs.
