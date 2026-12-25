# QuakeNeko settings archive (`quakeneko-settings`, version 1)

This is the standard file format for exporting QuakeNeko settings and importing them back.
Audience: implementers of the export and import code, and anyone who wants to read or
generate these files with other tools.

Status: specification, written 2026-12-15 together with docs/STATE.md, which describes the
store and the phases. The implementation is split in two:

- the container (gzip, JSON envelope, limits, errors) lives in `crates/qn-store`;
- the sections (shapes, validation, merge rules) live in `crates/qn-engine/src/config.rs`,
  plus `responses.rs` for the `responses` section.

No backward compatibility: builds before the store are not imported; settings start from
defaults (decision of 2026-12-16).

The key words MUST, SHOULD and MAY are used as in RFC 2119.

---

## 1. What a file carries

**Carried:**
- the settings sections in section 4;
- optionally, the user's instrument responses.

**Never carried:**
- caches: the INFO STREAMS lists, the global station catalogue, 3-D travel-time tables,
  extracted assets;
- saved and automatic events, which stay files in `Documents/QuakeNeko/events`;
- logs;
- waveform data;
- secrets (section 6).

An archive holds **any subset** of the sections, so a file may hold only `sources`, for
example. Importing it never touches a section that is not in the file.

---

## 2. The file

| Property | Rule |
|---|---|
| Name | `quakeneko-YYYYMMDD-HHMM.json.gz`, for example `quakeneko-20261215-1036.json.gz`. The time is the export time in the app's display timezone (`general.timezone`). The name is a convention: readers MUST NOT depend on it |
| Compression | gzip (RFC 1952), one member. Any `gunzip` can open it |
| Content | one JSON document (RFC 8259), UTF-8, no byte-order mark |
| Layout | writers SHOULD pretty-print with 2-space indentation, so `gunzip -c file \| less` is readable. Readers MUST accept any whitespace |
| Plain JSON | readers MUST also accept an uncompressed JSON file, for example one a user unpacked to edit. Detect gzip by its magic bytes `1f 8b`, not by the file extension |
| Limits | compressed ≤ 256 MiB; uncompressed ≤ 1 GiB; nesting ≤ 64 levels. Over a limit the reader fails with `too_large` and does not read further |

---

## 3. The top-level object

```json
{
  "format": "quakeneko-settings",
  "version": 1,
  "app_version": "26.1.0-26w50a",
  "created": "2026-12-15T02:36:12Z",
  "sections": {
    "sources":  { "schema": 1, "data": { "sources": [ … ] } },
    "monitor":  { "schema": 1, "data": { "step_s": 30, … } }
  }
}
```

| Field | Type | Required | Meaning |
|---|---|---|---|
| `format` | string | yes | always `"quakeneko-settings"`. Any other value: `not_an_archive` |
| `version` | integer | yes | version of the **container** (this envelope). This document defines 1. A reader MUST refuse a version it does not know (`unsupported_version`) |
| `app_version` | string | yes | the QuakeNeko version that wrote the file, for example `26.1.0-26w50a`. For display only; never used for decisions |
| `created` | string | yes | RFC 3339 time in UTC with a `Z` suffix |
| `sections` | object | yes | section name → envelope. It MAY be empty |

Each section envelope is an object:

| Field | Type | Required | Meaning |
|---|---|---|---|
| `schema` | integer ≥ 1 | yes | version of this section's `data` shape (section 7) |
| `data` | object | yes | the section's data. It is **always an object**, never a bare array or scalar, so fields can be added later |

Readers MUST ignore unknown top-level fields and unknown envelope fields.

---

## 4. Sections

**Naming.** Section names are lower-case snake_case and stable forever. A name that is
removed is never reused for something else.

**Fields** inside `data` are snake_case. When a field is missing, the reader uses its default
(section 7). The defaults are pinned by the fixture
`crates/qn-engine/tests/fixtures/settings/defaults-v1.json`, which the tests compare against
`MonitorSettings::default()`, `defaultWorkspace()` and the Rust built-in sources.

**Two kinds of section:**
- *Engine-validated* sections are checked field by field by the engine, on import and on
  every write.
- *App-validated* sections (`keybindings`, `workspace`) are UI state that only the frontend
  reads. The engine checks only that `data` is an object of at most 1 MiB, and the two
  column widths of `workspace` (4.12). The app validates each field when it loads, and
  replaces an invalid field with its default, as `loadWorkspace` does today.

**Section summary:**

| Section | Schema | Kind | Exported by default | Import modes |
|---|---|---|---|---|
| `general` | 1 | engine | yes | overwrite, skip |
| `time` | 1 | engine | yes | overwrite, skip |
| `sources` | 1 | engine | yes | **merge** (default), overwrite, skip |
| `subscriptions` | 1 | engine | yes | **merge** (default), overwrite, skip |
| `stations` | 1 | engine | yes | overwrite, skip |
| `monitor` | 1 | engine | yes | overwrite, skip |
| `locate` | 1 | engine | yes | overwrite, skip |
| `display` | 1 | engine | yes | overwrite, skip |
| `channel_prefs` | 1 | engine | yes | **merge** (default), overwrite, skip |
| `map` | 1 | engine | yes | overwrite, skip |
| `keybindings` | 1 | app | yes | **merge** (default), overwrite, skip |
| `workspace` | 1 | app | yes | overwrite, skip |
| `window` | 1 | engine | **no** (specific to one machine's screens) | overwrite, skip |
| `responses` | 1 | engine | **no** (can be tens of MB; the UI shows the size) | **merge** (default), overwrite, skip |

**Not in archives:** the `discord` section (the Discord webhooks of the live monitor's
reports: `webhooks[]` with `label`, `url`, `enabled`, `min_magnitude`; `update_mode`
`new`/`edit`; `image_theme` `dark`/`light`) is stored and validated like an engine section
and shown in the settings view, but it has no codec: no archive carries it, and a file that
has one gets an `unknown_section` warning. Each webhook URL holds a token that can post to
the user's channel (section 6).

### 4.1 `general`

App-wide appearance and shell behaviour.

```json
{ "locale": "zh-TW", "timezone": "taipei", "theme": "dark",
  "run_in_background": true, "hardware_acceleration": true }
```

| Field | Type | Default | Rule |
|---|---|---|---|
| `locale` | string | `"zh-TW"` | one of `zh-TW`, `zh-CN`, `en`, `ja` |
| `timezone` | string | `"taipei"` | `taipei` or `utc`: the display timezone of every time label |
| `theme` | string | `"dark"` | `system`, `light` or `dark` |
| `run_in_background` | boolean | as `defaultWorkspace()` | closing the main window hides it in the tray |
| `hardware_acceleration` | boolean | `true` | GPU for the webview, waveforms and map. Applies at the next launch |

### 4.2 `time`

```json
{ "ntp_server": null }
```

| Field | Type | Default | Rule |
|---|---|---|---|
| `ntp_server` | string or null | `null` | `null` means the built-in server (`time.exptech.com.tw`, with `time.apple.com` as fallback). Otherwise a host name or IP literal, with an optional `:port`, validated by `qn_engine::config::validate_ntp_server`. No scheme |

### 4.3 `sources`

The configured data sources, in priority order: the first source wins when two serve the
same channel.

```json
{ "sources": [
  { "id": "earthscope-tw", "name": "EarthScope", "protocol": "seedlink",
    "enabled": true, "auto_connect": true,
    "endpoint": "rtserve.earthscope.org:18000", "fdsn": "https://service.earthscope.org",
    "discover_taiwan": true, "filter": "TW.*.*.BH?, IU.TATO.00.BH?", "poll_secs": 10,
    "use_seedlink": true, "use_fdsn": true, "streams": [] }
] }
```

| Field | Type | Default | Rule |
|---|---|---|---|
| `id` | string | — (required) | unique in the list. 1–64 characters of `[A-Za-z0-9._-]` |
| `name` | string | — (required) | 1–100 characters, for display |
| `protocol` | string | `"seedlink"` | `seedlink`, `fdsn`, `winston` or `earthworm` |
| `enabled` | boolean | `true` | listed and usable. `false` hides it from the connection menu and from history fetches |
| `auto_connect` | boolean | `true` | connect when the app starts (enabled sources only) |
| `endpoint` | string | `""` | `host:port` for SeedLink, Winston and Earthworm; an `http(s)` base URL for FDSN |
| `fdsn` | string | `""` | optional paired FDSN base URL, used for metadata and archive |
| `discover_taiwan` | boolean | `false` | Taiwan discovery: `TW.*.*.BH?` and `IU.TATO.00.BH?`, with fallback |
| `filter` | string | `""` | NSLC wildcard patterns separated by commas or spaces |
| `poll_secs` | integer | `10` | 1–3600. The poll interval for FDSN, Winston and Earthworm |
| `use_seedlink` | boolean | `true` | stream live data on a SeedLink source |
| `use_fdsn` | boolean | `true` | use the paired FDSN endpoint |
| `streams` | array of NSLC strings | `[]` | explicit initial streams, `NET.STA.LOC.CHA`, with `--` or an empty LOC meaning blank |

**Validation:** the same normalisation the engine applies to its own edits
(`qn_engine::sources::DataSourceConfig::normalize`).

**Built-in sources** (ids from `builtin_sources()`):
- an import may change their fields but never removes them;
- after any import, a missing built-in is added back.

**merge:**
1. For each incoming source, match by `id`. A match is replaced with the incoming source; a
   new id is appended, keeping the order of the file.
2. Local sources that are not in the file are kept, in their place.

**overwrite:** the list becomes the file's list, plus any built-in that is missing.

**After any import:**
- history selection keys that point at a removed source id are dropped from `stations`;
- the "needs Apply" state is recomputed;
- live connections change only when the user presses Apply.

### 4.4 `subscriptions`

Channels the user subscribed to by hand, and discovered channels the user turned off.

```json
{ "pinned": ["JP.YOJ..BHZ"], "unpinned": ["TW.NACB..BHE"] }
```

| Field | Type | Default | Rule |
|---|---|---|---|
| `pinned` | array of NSLC strings | `[]` | kept subscribed across restarts, whatever the source filters say |
| `unpinned` | array of NSLC strings | `[]` | never subscribed by discovery or filters |

**Rules for both fields:**
- each is a set: sorted on write and de-duplicated;
- one NSLC MUST NOT be in both;
- NSLC strings are written upper-case, with an empty location code as `--`.

**merge:**
- `pinned` becomes local ∪ file, and `unpinned` becomes local ∪ file;
- then, when one channel ends up in both, the file wins. A channel pinned in the file is
  removed from `unpinned`, and the other way round.

**overwrite:** both sets are replaced.

### 4.5 `stations`

Station choices that outlive one window.

```json
{ "history_selection": ["earthscope-tw-fdsn|TW.NACB"], "picker_mode": "map", "favourites": [] }
```

| Field | Type | Default | Rule |
|---|---|---|---|
| `history_selection` | array of strings | `[]` | `<source id>\|<NET.STA>` keys for history fetches. Keys whose source id is not in `sources` after the import are dropped |
| `picker_mode` | string | `"map"` | `map` or `list` |
| `favourites` | array of `NET.STA` strings | `[]` | **reserved**: no UI uses it yet. Writers emit `[]`, and readers keep what is there |

### 4.6 `monitor`

The automatic monitor. Its fields are exactly those of `qn_engine::MonitorSettings`.

```json
{ "step_s": 30, "window_s": 300, "notify_magnitude": 3.0, "sound": true,
  "popup": true, "autostart": true, "exclude": [] }
```

| Field | Type | Default | Rule |
|---|---|---|---|
| `step_s` | number | `30` | in the range from `MonitorSettings::validate` (today 1–600) |
| `window_s` | number | `300` | today 30–3600 |
| `notify_magnitude` | number | `3.0` | today −5 to 10 |
| `sound` | boolean | `true` | |
| `popup` | boolean | `true` | |
| `autostart` | boolean | `true` | |
| `exclude` | array of `NET.STA` strings | `[]` | |

**Ranges:** the engine's limits are authoritative. A value out of range fails validation; it
is never clamped silently.

### 4.7 `locate`

Location choices. Auto-pick always runs the automatic picker, so there is no picker to choose.

```json
{ "model": "taiwan_h14_1d", "station_terms": true }
```

| Field | Type | Default | Rule |
|---|---|---|---|
| `model` | string | `"taiwan_h14_1d"` | a bundled velocity model id (`BundledModel`) |
| `station_terms` | boolean | `true` | ignored for models without station terms |

**Unknown values:** a `model` this build does not know fails validation with
`invalid_value`. The section then cannot be imported, and the local value stays.
A stored `model` this build does not bundle reads back as the default model
(the next write stores it).

### 4.8 `display`

Waveform and spectrogram display.

```json
{ "density": "compact", "pick_display": "all", "row_height_px": null, "startup_span_s": 300,
  "spectro_palette": "inferno", "spectro_db": { "mode": "auto", "min": 0, "max": 100 },
  "spectro_window_s": 5 }
```

| Field | Type | Default | Rule |
|---|---|---|---|
| `density` | string | `"compact"` | `compact`, `standard` or `spacious`: the interface density of every window (`data-density` on the root; docs/UI_REDESIGN.md section 5) |
| `pick_display` | string | `"all"` | `current` or `all` |
| `row_height_px` | integer or null | `null` | `null` fits the rows to the view. Otherwise 16–2000 |
| `startup_span_s` | number | as `defaultWorkspace()` | > 0, at most 86 400 |
| `spectro_palette` | string | `"inferno"` | one of `SPECTRO_PALETTES` (`fe/wave/spectro.ts:5`) |
| `spectro_db` | object | `{mode: "auto", min: 0, max: 100}` (`DEFAULT_SPECTRO_DB`) | `{mode: "auto" \| "manual", min, max}` with `min < max` |
| `spectro_window_s` | number | `5` | 0.25–64 |

### 4.9 `channel_prefs`

Per-channel overrides of the display settings.

```json
{ "channels": {
  "TW.NACB..BHZ": { "spectro_db": { "mode": "manual", "min": -20, "max": 30 }, "spectro_window_s": 4 }
} }
```

**Shape:**
- keys are NSLC strings, as in `subscriptions`;
- each value has the optional fields `spectro_db` and `spectro_window_s`, with the same rules
  as in `display`;
- an entry with neither field is dropped.

**merge:** per NSLC, the file's entry replaces the local one; other local entries are kept.

**overwrite:** the whole map is replaced.

### 4.10 `map`

```json
{ "base": "standard", "show_catalog": true, "show_labels": true, "show_circles": true,
  "mode": "locate", "intensity_scale": "cwa" }
```

| Field | Type | Default | Rule |
|---|---|---|---|
| `base` | string | `"standard"` | `standard`, `terrain` or `streets` |
| `show_catalog`, `show_labels`, `show_circles` | boolean | as `defaultWorkspace()` | |
| `mode` | string | `"locate"` | `locate` (定位: stations, events, location decorations) or `intensity` (震度: each station's measured intensity only) |
| `intensity_scale` | string | `"cwa"` | the scale the intensity mode draws: `cwa` (CWA 2020), `cwa_old` (CWA pre-2020, the PGA-only scale in force until 2019-12-31), `jma` (JMA instrumental intensity), `lpgm` (JMA long-period ground motion), `mmi` (Modified Mercalli) or `csis` (GB/T 17742-2020) |

The intensity mode hides the locate layers but leaves `show_catalog`, `show_labels` and
`show_circles` as they are: switching back to `locate` shows the map as it was.

### 4.11 `keybindings` (app-validated)

```json
{ "overrides": { "zoom_in": { "key": "=", "mod": true } } }
```

**Shape:**
- `overrides` maps a binding id to `{key, mod?, shift?, alt?}`;
- unknown ids and invalid combinations are dropped when the app loads, as
  `readKeybindingOverrides` does.

**merge:** per binding id, the file wins.

**overwrite:** the map is replaced, so `{}` restores every default.

### 4.12 `workspace` (app-validated)

The main window's layout and channel list. These are the persisted fields of the
WorkspaceStore (`fe/state/workspace.ts`, `Persisted`), minus the parts that moved to
`general`, `locate`, `display`, `channel_prefs` and `map`. Keys are snake_case.

```json
{ "rows": [ { "nslc": "TW.NACB..BHZ", "kind": "wave" } ], "live_span_s": 300,
  "filter": { … }, "last_filter": { … }, "left": { … },
  "event_panel": { … }, "left_width_px": 320, "right_width_px": 340,
  "heli": { "nslc": "TW.NACB..BHZ", "follow": true, "filter": { … }, "kind": "wave" },
  "auto_seen": { … } }
```

**Shape:**
- the shapes of `filter`, `left`, `event_panel`, `heli` and `auto_seen` are those of the
  TypeScript types with the same names, with their keys converted to snake_case;
- `left_width_px` and `right_width_px` are the widths of the left column and the right
  column in CSS px, whole numbers: 240–680 (default 320) and 280–720 (default 340). They
  are `LEFT_WIDTH` and `RIGHT_WIDTH` in `fe/state/workspace.ts`, `LEFT_WIDTH_RANGE` and
  `RIGHT_WIDTH_RANGE` in `crates/qn-engine/src/config.rs`;
- the old `top` slice is dead (TopPane is being deleted) and is not part of the section. A
  reader ignores it, like any unknown field.

**Validation:**
- the engine types the two widths (`WorkspaceDoc`): a missing width reads as its default,
  and a width that is not a whole number in its range fails with `invalid_value` at its
  name, on import and on every write;
- the app loads every field with the existing per-field readers. An invalid field falls back
  to its default.

**Import:** applies to the main window. Other windows keep their own rows.

### 4.13 `window`

Window geometry. This section is specific to one machine's screens, so it is not exported
by default.

```json
{ "windows": { "main": { "x": 0, "y": 66, "width": 2984, "height": 1704, "maximized": true } } }
```

**Shape:** keys are window labels; values are `x`, `y` (integers), `width`, `height`
(positive integers) and `maximized` (boolean, default `false`).

**When it applies:** at the next launch. A window that would be off-screen is moved back on
screen, as `tauri/window_state.rs` does today.

### 4.14 `responses`

The instrument response epochs in the local response database.

```json
{ "include_downloaded": false,
  "epochs": [
    { "nslc": "TW.NACB..BHZ", "start": "2010-01-01T00:00:00Z", "end": null,
      "origin": "user", "format": "stationxml", "source_file": "TW.xml",
      "sensitivity": 1.2e9, "input_units": "M/S", "stage_count": 3,
      "epoch": { … } }
  ] }
```

| Field | Type | Rule |
|---|---|---|
| `include_downloaded` | boolean | `true` when the exporter also included `origin: "fdsn"` rows |
| `epochs[].nslc` | string | as in `subscriptions` |
| `epochs[].start`, `end` | string, or null for `end` | RFC 3339 UTC. `end: null` means open-ended. Second precision is enough for response epochs; writers MAY add fractions |
| `epochs[].origin` | string | `user` (imported from a file) or `fdsn` (downloaded with `level=response`) |
| `epochs[].format`, `source_file`, `input_units`, `stage_count`, `sensitivity` | as in the `response_epochs` table | |
| `epochs[].epoch` | object | the full epoch (`RespEpoch`), exactly as the `epoch_json` column stores it |

**What is exported:**
- only `origin: "user"` rows, unless the user ticks "include downloaded responses";
- `fdsn` rows can always be downloaded again.
- Temporary epochs (response files dropped on a review desk and kept "for now") live
  only in memory until QuakeNeko quits: they are never in the response database, so
  they are never exported. Saving one turns it into a `user` row.

**merge:** per (`nslc`, `start`), the file's epoch replaces the local one; other local
epochs are kept.

**overwrite:** deletes every local epoch whose `origin` appears in the file, then inserts
the file's epochs. A file without `fdsn` rows therefore keeps the local downloaded ones.

---

## 5. Import modes

| Mode | Meaning |
|---|---|
| `overwrite` | the section becomes the file's data, after migration (section 7) and validation |
| `merge` | only for `sources`, `subscriptions`, `channel_prefs`, `keybindings` and `responses`. The keyed merge rule of that section applies. **The file wins on conflicts** |
| `skip` | the section is left as it is |

**Applying is atomic.**
- All the chosen sections are written in one SQLite transaction. If any of them fails, none
  changes, and the app reports the error.
- After the commit, every window receives the new settings at once (the `config` and
  `responses` notices, docs/STATE.md 3.5).

**Some settings take effect later:**
- `general.hardware_acceleration` and `window` apply at the next launch. The preview says
  so.
- `sources` change the configuration, not the connections. The usual "needs Apply"
  highlight appears.

---

## 6. Secrets and privacy

- **No secret is exported.** No archive holds a password, token or key (checked against
  `DataSourceConfig` on 2026-12-15). The one secret the database stores is the token in
  each Discord webhook URL (the `discord` section, 2026-12-21): it is never written to an
  archive, and the engine shows it only masked (`…/webhooks/{id}/****`) in logs, problems,
  messages and events. Only the settings view carries the URLs, because the settings page
  edits them.
- **Credentials in URLs are removed.** Writers MUST remove the userinfo of every URL in
  `sources[].endpoint` and `sources[].fdsn` (`https://user:pass@host/` → `https://host/`).
  The export reply MUST list each source that was changed, so the user can see it.
- **Future secrets** belong in the operating-system keychain. This format will never hold
  them, and the database should not (the Discord webhook URLs are the exception above). If
  a section ever needs a reference, it holds a key name only.
- **No machine identity.** Writers MUST NOT add a host name, user name or file system paths.
  The only path-like value, `responses.epochs[].source_file`, is the base name the user
  imported, not a full path.

---

## 7. Compatibility

### 7.1 Versions

- **`version` (the container)** changes only when the envelope itself changes in a way an
  old reader cannot handle. This document is version 1.
- **`schema` (each section)** changes when that section's `data` changes incompatibly:
  - a field is renamed or removed;
  - a field changes type or meaning;
  - a default changes in a way that matters.

  Adding an optional field with a default is **not** a schema change.

### 7.2 Writers MUST

- write `format`, `version`, `app_version`, `created` and `sections`;
- write each section at the newest `schema` they know;
- write every known field of a section, defaults included, so a file says exactly what it
  sets;
- keep unknown fields they read from the store and write them back unchanged. A newer app
  version may have added them.

### 7.3 Readers MUST

- refuse a container `version` they do not know, and read nothing;
- ignore sections whose name they do not know, and list them as `unknown_section`
  warnings;
- migrate a section with an older `schema` forward, one step at a time, with the same
  migration functions the database uses;
- refuse a section whose `schema` is newer than they know (`newer_schema`). Other sections
  stay importable;
- treat a missing field as its default;
- ignore unknown fields, and keep them when they store the section;
- fail validation, rather than repair silently, when a value is out of range or of the wrong
  type. **App-validated sections are the exception:** they repair field by field, as they do
  on every load (but for the two widths of `workspace`, which fail validation, 4.12).

### 7.4 Round trip

Export, then import with `overwrite` on every section, MUST leave the store unchanged except
`revision` and `updated_at`. This is tested with the fixture in section 10.

---

## 8. Validation errors

The reader and the preview report a list of problems:

```json
{ "code": "invalid_value", "section": "sources", "path": "sources[2].poll_secs",
  "message": "must be between 1 and 3600, got 0" }
```

`section` and `path` are present when they apply. The `path` uses JSON-path-like dots and
`[index]`.

**File-level problems.** Nothing can be imported:

| Code | When |
|---|---|
| `not_gzip_or_json` | neither gzip magic bytes nor valid JSON |
| `corrupt_gzip` | the gzip stream or its CRC is broken |
| `invalid_json` | the JSON does not parse. `message` holds the line and column |
| `not_an_archive` | `format` is missing or is not `quakeneko-settings` |
| `unsupported_version` | the container `version` is unknown |
| `too_large` | over a limit in section 2 |
| `missing_field` | a required top-level field is missing |

**Section-level problems.** That section cannot be imported; the others can:

| Code | When |
|---|---|
| `newer_schema` | the section was written by a newer QuakeNeko |
| `invalid_section` | `data` is not an object, or `schema` is not a positive integer |
| `invalid_value` | a field fails its rule |
| `duplicate_key` | for example two sources with one `id` |

**Warnings.** Import proceeds:

| Code | When |
|---|---|
| `unknown_section` | a section name this version does not know. It is ignored |
| `dropped_reference` | for example a history key whose source does not exist after the import |
| `applies_on_restart` | `general.hardware_acceleration`, `window` |

---

## 9. Preview

Before applying, the app shows a preview built by the engine:

- **File:** `app_version`, `created` and the container version.
- **Per section in the file:**
  - its summary, as data the page words in its locale (for example
    `{"kind": "sources", "count": 4, "names": ["EarthScope", "ExpTech Studio", …]}`);
  - its size;
  - which modes are allowed, and the default mode;
  - the problems;
  - diff counts against the local store, for the default mode:
    - *keyed sections* (`sources`, `subscriptions`, `channel_prefs`, `keybindings`,
      `responses`): `added`, `changed`, `removed` (removed is always 0 for `merge`) and
      `unchanged`;
    - *other sections*: the list of fields that differ.
- **Defaults in the preview:**
  - sections with no change are unticked;
  - sections with problems are disabled;
  - every other section is ticked with its default mode.

---

## 10. Fixtures and inspecting by hand

**Fixtures**, each folder with a README:
- `crates/qn-store/tests/fixtures/` holds the container fixtures, tested with test codecs:
  - `sources-only-v1.json.gz`;
  - one broken file for each file-level error code.
- `crates/qn-engine/tests/fixtures/settings/` holds the fixtures tested with the real codecs:
  - `settings-v1-all.json.gz`: every section, plus a few response epochs;
  - `defaults-v1.json`.

**Inspecting by hand:**

```bash
gunzip -c quakeneko-20261215-1036.json.gz | jq '.sections | keys'
gunzip -c quakeneko-20261215-1036.json.gz | jq '.sections.sources.data.sources[].name'
```

**Editing by hand:** unpack, edit, then either pack again with `gzip` or import the plain
`.json`.

---

## 11. Change log

| Container version | Date | Change |
|---|---|---|
| 1 | 2026-12-15 | first version. All sections at schema 1 |
| 1 | 2026-12-16 | `workspace` gets `left_width_px` and `right_width_px`, with defaults (still schema 1, section 7.1) |
| 1 | 2026-12-16 | `display` gets `density`, default `compact` (still schema 1, section 7.1) |
| 1 | 2026-12-21 | the `discord` settings section, never in an archive (section 4) |
