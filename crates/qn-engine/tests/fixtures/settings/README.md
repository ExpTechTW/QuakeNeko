# Settings fixtures

Two settings archives: the format and its sections are in
[docs/SETTINGS_FORMAT.md](../../../../../docs/SETTINGS_FORMAT.md).

Both are written by hand to match what the page and the writer produce.
Nothing was copied from anyone's machine. The ExpTech entries are
configuration data only: no test connects to any host in these files.

| File | Content | Read by |
|---|---|---|
| `defaults-v1.json` | a plain-JSON archive (container version 1) with every section of `config::codecs()` at schema 1 holding its defaults: `general`, `time`, `sources` (the two built-ins), `subscriptions`, `stations`, `monitor`, `locate`, `display`, `channel_prefs`, `map`, `keybindings`, `workspace` and `window` | `tests/config.rs`: must equal `default_sections()`, numbers compared as `f64`; `apps/desktop/src/engine/client.test.ts`: the page's `MockEngine` starts from the same data |
| `settings-v1-all.json.gz` | the same sections set away from their defaults, in the stored (normalised) form, plus a `responses` section with two user response epochs: a StationXML one, open-ended, and a SEED RESP one with an end | `tests/config.rs`: preview, overwrite import, export (the same data back), and export then overwrite leaves the store unchanged. There `responses` is an `unknown_section`, because `config::codecs()` does not hold its codec. With `config::backup_codecs()`, `responses` included: `apps/desktop/src-tauri/src/commands/backup.rs` and `bridge.rs`, and `client.test.ts` for the mock |

In `settings-v1-all.json.gz` the NSLC codes are canonical
(`TW.NACB.--.BHZ`), and the data keys are sorted and pretty-printed with 2
spaces, as `qn_store::export` writes them. Each `epoch` is a
`qn_dsp::RespEpoch` as the `epoch_json` column stores it, and the index fields
(`format`, `source_file`, `sensitivity`, `input_units`, `stage_count`) are the
ones the responses codec derives from it.

The `workspace` of `defaults-v1.json` is the engine's default. It does not have
`map_legend` and `event_panel.open.summary`, which the page's
`defaultWorkspace()` fills in.

To change a fixture, edit it by hand (for the gzip file: `gunzip`, edit,
`gzip -n -9`, so that its header holds no time and no file name) and keep it
something the page or the writer could have produced.
