# Source list fixtures

`qn.sources.v1.json` is a realistic value of the desktop frontend's
`qn.sources.v1` localStorage key: the compact `JSON.stringify` text that
`writeSources` (`apps/desktop/src/engine/sources.ts`) stores, on one line with
no trailing newline.

It was written by hand to match what one Settings → Sources session leaves
behind. It was not copied from anyone's machine. The session:

1. The defaults are read and normalised. This gives the two built-ins in
   `normalizeSource` key order.
2. Three presets are added with `addPreset`. They keep the preset spread key
   order (`name` … `poll_secs`, then `id`, `enabled`, `auto_connect`,
   `use_seedlink`, `use_fdsn`). Their ids have the `src-<slug>-<base36>-<seq>`
   form of `nextId`.
3. Then these toggles:
   - ExpTech Studio: auto-connect off;
   - GEOFON: SeedLink off, so the source is FDSN only;
   - GeoNet: disabled, auto-connect off;
   - Local Winston: auto-connect off.

The ExpTech entries are configuration data only. No test connects to them, or
to any other host in this file.

Read by the unit tests in `crates/qn-engine/src/sources.rs`
(`golden_local_storage_value_*`). The tests check three things:

- the value deserialises into `DataSourceConfig`;
- it round-trips without losing `auto_connect`. Every stored field comes back
  equal, plus the Rust-only `streams`;
- it is already normalised: `sources_from_json` returns it unchanged.

If the stored format changes, update this file by hand to keep it a value that
the frontend could have written.
