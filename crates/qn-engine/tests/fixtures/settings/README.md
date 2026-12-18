# Settings fixtures

Fixtures for `tests/config.rs`: the settings sections of
docs/SETTINGS_FORMAT.md (section 4).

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

The `responses` epochs were rewritten on 2026-12-16 (P19), the same way: the
first version predated the responses codec (P15) and its `epoch` objects did
not parse as `RespEpoch`. The rest of the file is unchanged.

On 2026-12-16 (UI redesign phase 5) the `workspace` section of both archives
got the side column widths, `left_width_px` and `right_width_px`, inserted by
hand in key order: 320 and 340 (the defaults) in `defaults-v1.json`, 400 and
420 in `settings-v1-all.json.gz`. Nothing else changed.

On 2026-12-16 (UI redesign phase 9b) the `display` section of both archives
got `density`, inserted by hand in key order (first): `"compact"` (the
default) in `defaults-v1.json`, `"spacious"` in `settings-v1-all.json.gz`.
The gzip file was unpacked, edited and packed again with Python's
`gzip.compress(..., compresslevel=9, mtime=0)`. Nothing else changed.

On 2026-12-17 STA/LTA left the app and PhaseNet became the only picker, so
the `locate` section lost its `method` field: the `"method": "phasenet"`
line was taken out of the `locate` data of both archives by hand (the gzip
file unpacked and packed again as above). Nothing else changed.

On 2026-12-18 the map got its intensity mode, so the `map` section of both
archives got `intensity_scale` and `mode`, inserted by hand in key order:
`"cwa"` and `"locate"` (the defaults) in `defaults-v1.json`, `"jma"` and
`"intensity"` in `settings-v1-all.json.gz` (unpacked and packed again as
above). Nothing else changed.

To change a fixture, edit it by hand (for the gzip file: `gunzip`, edit,
`gzip -n -9`) and keep it something the page or the writer could have
produced.
