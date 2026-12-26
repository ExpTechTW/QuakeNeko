# Source list fixtures

`source-list.json` is a realistic configured source list: a compact JSON
array of the shape of the `sources` section's `sources` field
(docs/SETTINGS_FORMAT.md 4.3), on one line with no trailing newline and
without the Rust-only `streams`.

It was written by hand to match what one Settings → Sources session leaves
behind. It was not copied from anyone's machine. The session:

1. The defaults are read and normalised. This gives the two built-ins in
   `normalizeSource` key order.
2. Three presets are added with `presetSource`. They keep the preset spread key
   order (`name` … `poll_secs`, then `id`, `enabled`, `auto_connect`,
   `use_seedlink`, `use_fdsn`). Their ids have the `src-<slug>-<base36>-<seq>`
   form of `nextSourceId`.
3. Then these toggles:
   - ExpTech Studio: auto-connect off;
   - GEOFON: SeedLink off, so the source is FDSN only;
   - GeoNet: disabled, auto-connect off;
   - Local Winston: auto-connect off.

The ExpTech entries are configuration data only. No test connects to them, or
to any other host in this file.

Read by the unit tests in `crates/qn-engine/src/sources.rs`
(`golden_source_list_*`). The tests check:

- the value deserialises into `DataSourceConfig`;
- it round-trips without losing `auto_connect`. Every stored field comes back
  equal, plus the Rust-only `streams`;
- it is already normalised: normalising it changes nothing;
- the lists derived from it: the sources started at launch, the FDSN endpoints
  in priority order and the history fallbacks.

If the stored format changes, update this file by hand to keep it a value that
the app could have written.
