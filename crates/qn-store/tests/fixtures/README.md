# qn-store archive fixtures

Container fixtures for `tests/archive.rs`, which reads them with test codecs
(docs/SETTINGS_FORMAT.md, section 10). The real section codecs are tested
with their own fixtures in `crates/qn-engine/tests/fixtures/settings/`.

All files were written by a small Python script (`gzip.compress(...,
compresslevel=9, mtime=0)`, so the gzip header holds no time and no file
name), on 2026-12-15. They were written by hand to match what the writer
produces. Nothing was copied from anyone's machine.

| File | Content | Read as |
|---|---|---|
| `sources-only-v1.json.gz` | a valid archive, container version 1, holding only `sources` (schema 1): EarthScope, ExpTech Studio (auto-connect off), GEOFON (SeedLink off) and a local Winston server with one explicit stream. The JSON is pretty-printed with 2 spaces and sorted data keys, as `qn_store::export` writes it | a readable archive; its preview and merge import |
| `broken-not-gzip-or-json.txt` | two lines of plain text | `not_gzip_or_json` |
| `broken-corrupt-gzip.json.gz` | `sources-only-v1.json.gz` with the first byte of the CRC-32 trailer inverted | `corrupt_gzip` |
| `broken-invalid-json.json.gz` | the first half of the `sources-only-v1` JSON, gzipped | `invalid_json` |
| `broken-not-an-archive.json.gz` | a gzipped JSON document of window geometry, not an archive (no `format`) | `not_an_archive` |
| `broken-unsupported-version.json.gz` | `sources-only-v1` with `"version": 2` | `unsupported_version` |
| `broken-too-large.json.gz` | a `workspace` section whose data nests 71 objects deep (75 levels with the envelope; the limit is 64) | `too_large` |
| `broken-missing-field.json.gz` | `sources-only-v1` without `created` and `sections` | `missing_field` (twice) |

The size limits (256 MiB compressed, 1 GiB uncompressed) are tested with
small `Limits` and data built in the test, not with large files.

The ExpTech entries are configuration data only. No test connects to any
host in these files.

To change a fixture, edit it by hand (`gunzip`, edit, `gzip -n -9`) and keep
it something the writer could have produced, or a minimal example of one
error.
