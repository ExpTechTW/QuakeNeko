# Settings fixtures

Fixtures for `tests/config.rs`: the settings sections of
docs/SETTINGS_FORMAT.md (section 4) and the old `localStorage` keys that are
imported into them once (docs/STATE.md, section 3.4).

All files were written by a small Python script on 2026-12-15, by hand to
match what the page and the writer produce. Nothing was copied from anyone's
machine. The gzip file was written with `gzip.compress(..., compresslevel=9,
mtime=0)`, so its header holds no time and no file name.

The ExpTech entries are configuration data only. No test connects to any
host in these files.

## Archives

| File | Content | Test |
|---|---|---|
| `defaults-v1.json` | a plain-JSON archive (container version 1) with every section at schema 1 holding its defaults: `general`, `time`, `sources` (the two built-ins), `subscriptions`, `stations`, `monitor` (`MonitorSettings::default()`), `locate`, `display`, `channel_prefs`, `map`, `keybindings`, `workspace` (the page's `defaultWorkspace()` layout, rows from `taiwan_bhz()`) and `window` | must equal the `Default` impls (`default_sections()`); numbers compare as `f64` |
| `settings-v1-all.json.gz` | every section set away from its defaults, in the stored (normalised) form, plus a `responses` section with two user response epochs (a StationXML one, open-ended, and a SEED RESP one with an end). NSLC codes are canonical (`TW.NACB.--.BHZ`); data keys are sorted, pretty-printed with 2 spaces, as `qn_store::export` writes it. Each `epoch` is a `qn_dsp::RespEpoch` as the `epoch_json` column stores it, and the index fields (`format`, `source_file`, `sensitivity`, `input_units`, `stage_count`) are the ones the responses codec derives from it | `tests/config.rs`: preview, overwrite import, export (the same data back), and export then overwrite leaves the store unchanged; `config::codecs()` has no `responses` codec, so there it is listed as `unknown_section`. The desktop backup tests (`apps/desktop/src-tauri/src/commands/backup.rs`, P19) run the same steps with `config::backup_codecs()`, `responses` included |

## Legacy `localStorage` (`legacy/`)

Each file is a JSON object from key to the string the page stored under it
(`JSON.stringify` output, or a bare string for `theme`, `locale`, `timezone`
and `ntp.server`). The test passes it to
`config::legacy::sections_from_local_storage`, then to
`ConfigStore::import_legacy`.

| File | Content | Expected |
|---|---|---|
| `all-keys.json` | all 14 keys of `config::legacy::KEYS`: `qn.sources.v1` (the P2 golden value from `tests/fixtures/sources/qn.sources.v1.json`), `qn.subscribed.v1`, `qn.history.selection.v1` (one key of a source that no longer exists), `qn.history.pickerMode.v2` = `list`, `qn.monitor.v1` to `qn.monitor.v4` (old keys left behind next to v4), `ntp.server`, `qn.workspace.v2` (layout, `map` and `prefs`), `theme` = `light`, `locale` = `ja`, `timezone` = `utc`, `qn.keybindings.v1` | every section imported; v4 wins; the history key of the removed source is dropped with a `dropped_reference` warning; `prefs` split into `locate`, `display`, `channel_prefs` and `general`; the workspace keeps its layout slices in snake_case without `top` |
| `monitor-v3.json` | `qn.monitor.v3`, `v2` and `v1` | v3 wins (step 20, window 600, no `popup` so `true`) |
| `monitor-v2.json` | `qn.monitor.v2` and `v1` | v2: step 15 becomes 30, its default window 3600 becomes 300, autostart on |
| `monitor-v1.json` | `qn.monitor.v1` | v1: step 15 becomes 30, window 240 becomes 300, autostart on |
| `invalid-values.json` | every key present with broken values (cut-off JSON, wrong types, unknown enum values, out-of-range numbers, bad NSLC keys) | each field falls back to its default on its own; numbers the page clamped are clamped (`rowHeightPx` 9999 to 360, `startupSpanS` to one day); `workspace` is copied as it is for the app to repair |
| `empty.json` | no keys | every section imported with its defaults |

The `responses` epochs were rewritten on 2026-12-16 (P19), the same way: the
first version predated the responses codec (P15) and its `epoch` objects did
not parse as `RespEpoch`. The rest of the file is unchanged.

To change a fixture, edit it by hand (for the gzip file: `gunzip`, edit,
`gzip -n -9`) and keep it something the page or the writer could have
produced.
