# State and settings

Who owns each piece of state, how a change of it reaches every window, and how to add a setting.
Read this before you add or change anything that is stored, or that more than one window shows.

Three terms are used throughout:

- **Engine**: one `qn_engine::Engine`, a set of threads that hold waveforms, picks and events. The
  main window has the *live* engine, which streams. Each manual window (the review desk) has an
  engine of its own, which is *offline*: it loads files and archives and never streams.
- **Shell**: the Rust side of the desktop app (`apps/desktop/src-tauri`). It wraps each engine in a
  `Shell` and routes windows to shells.
- **Page**: the React app in one window (`apps/desktop/src`).

The data path of waveforms is in [ARCHITECTURE.md](ARCHITECTURE.md). The fields of every settings
section, their ranges and the archive format are in [SETTINGS_FORMAT.md](SETTINGS_FORMAT.md).

## Rules

- **One owner per fact.** Every fact has one owner that holds it and one path that writes it.
  Everything else is a mirror that follows the owner's change notices, or a cache that is thrown
  away when it disagrees.
- **One settings writer.** Only `crates/qn-engine/src/config.rs` writes the `settings` table:
  `ConfigStore` for commands, and the section codecs for an archive import, by the same rules. The
  page never stores a setting itself.
- **Store first, then tell.** A change is validated and committed before any engine or window hears
  of it. The store's change notice, not the command that caused it, tells the others. A command
  handler that also notified the windows would miss imports and changes by another process.
- **App-wide changes go through the hub.** A notice that concerns every window is published into
  every shell. A command that changes app-wide state goes to the live engine, whichever window
  sends it.
- **The engine reads, the page does not push.** The live engine reads its sources, pins and monitor
  settings from the store when it starts. A page that loads again sends nothing, so a reload never
  reconnects, unpins or restarts anything.
- **One place for source rules.** Everything derived from the source list (endpoints, signature,
  startup set, history archives, fallbacks) is computed in `crates/qn-engine/src/sources.rs`. The
  page gets the results in the settings view.
- **Ranges come from the engine.** The page takes the monitor's and Discord's limits from
  `ConfigView.limits`, not from constants of its own.
- **One station registry.** Every engine of the process reads and writes the same
  `StationRegistry`.
- **One function per command family.** The Tauri command and the browser bridge call the same `run`
  function in `apps/desktop/src-tauri/src/commands/`, so tests over the bridge exercise what the
  app runs.
- **One name converter.** `apps/desktop/src/state/sections.ts` is the only place that turns the
  store's `snake_case` fields into the page's `camelCase` ones and back.
- **Bad values are refused, not repaired.** A value that breaks a rule fails the write, with the
  path of the field. A missing field takes its default. A field this build does not know is kept.
  Accepted values are then brought to one stored form: sets sorted, channel names in upper case, and
  for a source (`DataSourceConfig::normalize`) texts trimmed, `poll_secs` limited to 3–300 s and the
  SeedLink and FDSN switches set to a pair that works.

## Owners

| Fact | Owner | Changed by |
|---|---|---|
| Settings sections (`general`, `display`, `map`, …) | `ConfigStore` over `quakeneko.db` | `config_command`, an archive import; see [Settings sections](#settings-sections) |
| Instrument response epochs | `ResponseStore` over the same file | response commands, FDSN downloads, an archive import |
| Temporary response epochs | a second `ResponseStore`, in memory | response commands; gone when the app quits |
| Cached SeedLink stream lists | table `cache_seedlink_streams` | discovery; may be emptied at any time |
| Time | the one `NetClock` in `SharedState` | NTP; the server is `time.ntp_server` |
| Station coordinates and channels | `StationRegistry` in `SharedState` | any engine that learns a station |
| 3-D travel-time tables | `TableRegistry` in `SharedState`, files in the cache folder | the first engine that needs them |
| Earthquake catalogue | the live engine | its poll, `refresh_catalog` |
| Running sources and their status | the live engine | its connections |
| Live subscriptions | the live engine; pins and unpins in `subscriptions` | `subscribe_channels`, `unsubscribe_channels` |
| Monitor state and automatic events | the live engine; files in `auto/` of the events folder | the monitor |
| Saved events | JSON files in the events folder (`Documents/QuakeNeko/events`) | saving an event, in any engine |
| Waveforms | the `ChannelStore` of each engine | streams, archives, files |
| Picks, events, undo history | the `EventSession` of each engine | `event_command` |
| Tsunami simulations and their results | the live engine, in memory | [`tsunami_*`](#tsunami-simulations); gone when their window closes |
| Rows, zoom, open panels | the page's `WorkspaceStore`; the main window's layout is kept in `workspace` | the user |

## The store

`crates/qn-store` is one SQLite database with typed access. It knows nothing about sources,
monitors or windows and depends on no other crate of the workspace.

The windowed app opens `quakeneko.db` in the app data folder. Smoke, record and the other check
modes, the bridge and tests use an in-memory store, so they never touch the user's file.

- **Tables.** `settings` holds one JSON document per section, with its schema number and the
  revision of its last write. `meta` holds the store's revision and the signature of the sources
  last applied. `response_epochs` holds instrument responses. Tables named `cache_*` hold what can
  be fetched again.
- **Writes** go through `Store::write(|tx| …)`: one immediate transaction. It raises the store's
  revision by one and, after the commit, sends a `StoreChange` that names the sections and tables
  written. An error rolls everything back and sends nothing. A write to a table that is not a
  section must call `touch_table`, or nobody hears of it.
- **Reads** use a pool of four read-only connections, so a reader never waits for a writer.
- **Other processes.** A thread checks SQLite's `data_version` every 2 s. When another process (a
  development build on the same file) has written, subscribers get a `StoreChange` marked
  `External`.
- **Migrations** are the SQL files in `crates/qn-store/migrations/`, compiled in and run in order at
  open. Before the first one the content is written to `quakeneko.db.bak-v<old>` with `VACUUM INTO`. Never
  copy or rename the database file without its `-wal` file: what is not yet in the main file would be lost.
- **A file from a newer build** is opened read-only: its settings are used, and writes are refused.
- **A damaged file** is renamed to `quakeneko.db.corrupt-<time>` and a fresh one is made. If no
  store can be opened at all, the app runs on an in-memory one. These cases are written to the log
  only.
- **`qn_store::peek`** reads one section without opening the store. The shell needs
  `general.hardware_acceleration` before any webview exists, and before it knows whether another
  instance is running. Use it for nothing else.

## Settings sections

A section is a Rust struct that implements two traits: `qn_store::JsonDocument` (name, schema,
defaults, how two versions merge) and `ConfigSection` in `config.rs` (rules, normalisation,
references to other sections, what an export leaves out).

| Section | What it holds | Written with |
|---|---|---|
| `general` | language, time zone, theme, run in background, hardware acceleration | `set` |
| `time` | the NTP server, `null` for the built-in one | `set` |
| `sources` | the data sources, in priority order | `source_upsert`, `source_remove`, `source_move` |
| `subscriptions` | channels pinned and unpinned by hand | `subscribe_channels`, `unsubscribe_channels` |
| `stations` | history station selection, picker mode, favourites | `set` |
| `monitor` | the auto monitor's settings | `monitor_command{monitor_configure}` |
| `locate` | velocity model, station terms | `set` |
| `display` | density, pick display, row height, startup span, spectrogram | `set` |
| `channel_prefs` | spectrogram overrides per channel | `channel_prefs_set` |
| `map` | base map, layers, map mode, intensity scale | `set` |
| `keybindings` | changed shortcuts | `set` |
| `workspace` | the main window's layout | `set` with `base_revision`, from the main window only |
| `window` | position and size of the main window | the shell (`window_state.rs`) |
| `discord` | webhooks | `set` |
| `responses` | archive form of `response_epochs`, not a row of `settings` | response commands |

- `keybindings` and most of `workspace` are checked by the page, because only the page knows what a
  shortcut or a panel is. The store limits them to 1 MiB each and checks the two column widths.
- `discord` holds webhook URLs, which are secrets. It is in the view, because the settings page
  edits it, and never in an archive. Nothing else may show a URL unmasked.
- A stored section written by a newer build reads as its defaults, is listed in
  `ConfigView.read_only_sections`, and refuses writes.
- A stored model id that the travel-time catalogue no longer has reads as the default model.

## Shared state

`SharedState` (`crates/qn-engine/src/shared.rs`) holds everything that exists once per process: the
store, `ConfigStore`, both response stores, the station registry, the table services, the latest
catalogue and the clock. The shell builds it before the first engine and passes it to every engine
as `EngineConfig::shared`.

It is passed in and is not a `static`, because test binaries start many engines in one process and
must not leak settings between tests. An engine without it still runs, with a private station
registry and private tables, and has no settings.

### The clock

One `NetClock` serves every engine and window. When `time.ntp_server` changes, by a command from any
window or by an import, the `qn-shared` thread points the running clock at the new server. A write
that does not change the server leaves the clock alone. How time is used is in
[ARCHITECTURE.md, "Time"](ARCHITECTURE.md#time).

### Station metadata

An engine records every station it learns, with coordinates, in the `StationRegistry`. The
registry's revision moves on, and the other engines take over what they lack at their next tick.

What the response store filled in is removed before a station is recorded. Otherwise a deleted
response would live on in the registry.

A channel can have several epochs, each with the response of its own instrument. Merging metadata, the
registry and the response store never write a dated response into an entry of other dates or of none:
they add the epoch beside it, and `Station::channel` takes the one that covers the time asked for,
one with a known response first. When no epoch covers the time of the data (the middle of a loaded
file or history window), the channel gets an entry without dates and with an unknown response, so its
place and its direction still count. The page gets each channel once, as it was at that time
(`stations_at`).

When the global station catalogue has loaded, the shell sends `ApplyGlobalCatalog` to every engine.

### Responses

Imports, downloads and deletions write the `response_epochs` table and tell nobody themselves. The
`qn-shared` thread sees the change of the table, publishes the `responses` notice to every window
and sends `RefreshResponses` to every engine, which fills its stations again from the store.

An epoch has an origin: `user` for an imported file, `fdsn` for a download. A download never
replaces a stored epoch; an import does. Temporary epochs follow the same path, over their own
in-memory store. In a lookup the closer channel match wins, and at an equal match the temporary epoch.

### Travel-time tables

`TableRegistry` keeps one table service per velocity folder, cache folder and set of build
parameters. All engines share it, so a station's table is built once and one cache file has one
writer. One station is built at a time, since a build needs about 0.3–0.5 GB of memory. A finished
table is read in place from its mapped file: 8 MB a station that the system loads as they are read
and drops when memory is short, not memory of the program.

### The earthquake catalogue

Only the live engine polls it. The items go to every window as the `catalog` notice, and into
`SharedState`, where a manual engine finds the event a user opens.

## Sources and subscriptions

### Connecting sources

The configured list and the running connections are two different things.

- An edit in Settings is saved at once and changes no connection. **Apply** (`sources_apply`)
  connects all enabled sources as configured and records their signature. While the enabled sources
  differ from that signature, `ConfigView.needs_apply` is true.
- `source_connect` and `source_disconnect` start and stop one source for this session. They do not
  change the settings. A source that was applied is connected again in its applied form, so an edit
  cannot reach the connection without Apply.
- A disconnected source stays in the `sources` notice as `disconnected`.
- At startup the engine connects sources that are enabled and have `auto_connect`.
- The two built-in sources can be disabled but not removed.

### Subscriptions

The live engine subscribes what discovery finds, plus the pinned channels, minus the unpinned ones.
Subscribing by hand pins a channel, and unsubscribing unpins it. So a channel turned off by hand
stays off after a reconnect or a restart.

A manual engine, or one that shows loaded files, never reads or writes `subscriptions`. Removing a
station there edits the loaded data only.

### History sources

The history picker lists enabled sources that have a usable archive: FDSN, Winston and Earthworm
sources as themselves, and a SeedLink source as its paired FDSN service. With nothing to list, it
offers EarthScope's FDSN.

The page names archives by id. The engine resolves endpoints, protocols, filters and the fallback
order from the configured sources (`service/history_config.rs`), so an edited URL reaches every
request. Removing a source also removes its entries from `stations.history_selection`, in the same
write.

## Startup

1. The shell peeks `general.hardware_acceleration` and sets the GPU flags.
2. It opens the store, builds `SharedState` (which starts the clock) and installs the response
   stores for lookups.
3. It starts the live engine. Before it accepts a command the engine reads the store and, in this
   order, adds the pins, connects the startup sources and records them as applied, and configures
   the monitor, which starts when `monitor.autostart` is set. This happens once per engine, and not
   in the check modes (`startup_steps` in `shell.rs`).
4. The hub starts and publishes the first `config` and `responses` notices, which are kept for pages
   that subscribe later.
5. The page draws its first frame from its [boot cache](#the-first-frame), subscribes, and gets the
   kept notices.

A manual window gets a new `Shell` with the same `SharedState`, then the current `config` and
`responses` and what the live engine owns.

## The shell hub

`ShellHub` (`apps/desktop/src-tauri/src/hub.rs`) knows the live shell, the manual shells and which
window belongs to which.

| Window | Label | Engine |
|---|---|---|
| Main | `main` | live |
| Manual | `manual-<n>` | its own, offline |
| Helicorder, analysis | `helicorder-<n>`, `analysis-<n>` | that of the window that opened it |
| Tsunami | `tsunami`, at most one | live |
| Log | `log` | none; it gets the live shell's notices, for theme and language |

Commands go to the engine of the calling window, except:

- `config_command`, `monitor_command` and the event command `refresh_catalog` go to the live
  engine or the shared store;
- `backup_command` works on the shared store;
- the `tsunami_*` commands go to the live engine.

Two kinds of thread in the shell follow the store. `qn-shared` publishes `config` and `responses`,
points the clock at a new server and sends `RefreshResponses`. The threads of `follow_general`
(`window.rs`) keep `run_in_background` and the tray's language current. To follow a section from
Rust, subscribe first and read afterwards, as these do, so that no change falls between.

## Commands

| Command | What it does |
|---|---|
| `config_command{get}` | the settings view; `include: ["workspace"]` adds the layout |
| `config_command{set}` | merges a patch into one section, at the top level of its document, then checks and stores it |
| `config_command{channel_prefs_set}` | sets or clears one channel's overrides |
| `config_command{source_upsert, source_remove, source_move}` | edits the source list |
| `config_command{sources_apply, source_connect, source_disconnect, sources_connect_all, sources_disconnect_all, source_refresh_fdsn}` | acts on the live engine's connections |
| `config_command{discord_test}` | posts a test message from the live engine |
| `config_command{clear_caches}` | empties the `cache_*` tables; no screen offers it |
| `monitor_command{monitor_configure}` | validates and stores the `monitor` section, then sends the stored form to the live engine; a refused value reaches neither |
| `backup_command` | see [Backup](#backup) |

`config_command` answers with the new view. The reply to `set` is read inside its own transaction,
so its revisions are those of that write and never of a later one.

`set` refuses sections that have a writer of their own and names that writer in the error.

`base_revision` makes a `set` conditional: it is refused with an error that starts with
`stale_revision` when the section has been written since the sender read it. `workspace` requires
it, because an import can replace the layout while the main window still has an unsaved one.

## Notices

A notice is a JSON object with a `type`, sent from the shell to a page over one channel per window
(`apps/desktop/src-tauri/src/notice.rs`).

- The shell keeps the latest notice of each kind in `RETAINED` and replays them, in that order, to a
  page that subscribes later. Subscribing and replaying happen under one lock, so a page never ends
  on an older notice than the kept one.
- `config` and `responses` carry a revision, and an older one is dropped. Two threads may publish
  them at the same time.
- `LIVE_OWNED` (`catalog`, `sources`, `status`) from the live engine, and `saved_events` from any
  engine, go to every shell. All other notices stay with the shell of their engine.
- `config` is sent after a change of any section except `workspace` and `window`, which the view
  leaves out.
- `monitor_alert`, `review` (an event handed to an open review desk), `tsunami_tab` (a new tab for the
  open tsunami window) and `close_requested` (the question before a desk with unsaved events, or the
  tsunami window with unfinished simulations, closes) are said once and never replayed.

`config` carries a `ConfigView`: every section except `workspace` and `window`, the revision of
each stored section, and what the engine derives (`needs_apply`, `history_sources`, `builtin_ids`,
`velocity_models`, `limits`).

## Tsunami simulations

A tab of the tsunami window holds a **request**. A **run** is a request that was started; it has an id.
How the engine works on it is in [ARCHITECTURE.md](ARCHITECTURE.md#tsunami-simulation).

| Command | What it does |
|---|---|
| `open_tsunami_window{prefill}` | opens the window or brings it to the front. `prefill` is `{kind: "open"}`, the open event of the calling window, or `{kind: "auto", id}`, one of the monitor; refused when the event has no location |
| `tsunami_catalog` | the models and the relations for the size of a fault |
| `tsunami_resolve{request}` | what the blanks will be, the recommended model, cells, steps, bytes to download, and seconds once the model has run; or the error with its key |
| `tsunami_start{request}` | puts a run in the queue and answers its id |
| `tsunami_request{id}` | the request a run was started with, for a page that loads again; null when it was closed |
| `tsunami_cancel{id}` | stops a run that goes on or waits |
| `tsunami_close{id}` | stops a run and drops its results |
| `tsunami_outcome{id}` | the numbers of a finished run |
| `tsunami_field{id, field, grid, frame}` | one field as bytes: eight 64-bit floats (west, east, south, north, width, height, time, 0), then 32-bit floats from the north-west, NaN where there is no value. While the run goes on only the newest `surface` of the outer grid |
| `render_tsunami_png`, `save_tsunami_png` | the report picture |

- **Notice.** `tsunami` has every run with its state, stage, progress and time left, and the state of
  the data. It is retained, and sent at each change, during a run at most every 100 ms.
- **Hand-off.** A new window finds its first request in its parameters. For an open one it comes as
  `tsunami_tab`; those that the page has not seen yet wait and all arrive. No request means a blank tab.
- **Closing.** Closing a tab closes its run. With a run that goes on or waits, closing the window or
  quitting asks first, as a review desk does. Closing the window ends all runs and drops their results:
  nothing of a simulation is stored. The PNG is what one keeps.

## Backup

Settings → Backup exports and imports a `quakeneko-settings` archive. The work is in
`crates/qn-engine/src/backup.rs` and `crates/qn-store/src/archive.rs`; the shell adds the file
dialogs.

A preview keeps the file it read under a token, for ten minutes and one at a time. `apply` imports
from that copy, so what is written is what was shown, and it writes all chosen sections in one
transaction. It notifies nobody: the windows learn of it from the store's change like of any other
write. One case is added by the hub: an import that wrote `workspace` also publishes `config`, whose
`section_revisions` tells the main window that its layout was replaced.

## The page

### The mirror

- `state/hub.ts` holds the only `subscribeEvents` call of a webview. A second one would replace the
  first in the shell, so everything that needs notices adds a listener to the `NoticeHub`.
- `state/config.ts` holds `ConfigMirror`, the page's copy of the settings view, the source statuses
  and the responses summary. It drops a view older than the one it has. A section whose revision did
  not change keeps its object, so its readers do not render again.
- Read with `useSection("display")`, `useGeneral()`, `useDisplayDensity()`, `useSourceRows()`,
  `useHistorySources()` or `useResponsesSummary()`.
- Write with `usePrefsActions()` (`state/prefs.ts`) or `configActions` (`state/config.ts`). They send
  only what changes. The new value is drawn when the engine's view comes back; nothing is assumed
  in advance.

Do not copy a section into a component's state or into `WorkspaceStore`. A copy misses changes from
other windows.

### The first frame

The webview has to draw before the engine's first notice arrives. `localStorage` therefore holds
one cache, `qn.boot.v1`: language, time zone, theme, density and the main window's layout. It is
rewritten from each engine view and loses against it. `state/storage.test.ts` fails when any other
file touches web storage or uses another key.

### The main window's layout

Only the main window keeps its layout (`state/layout.ts`). `LAYOUT_SLICES` in `state/workspace.ts`
lists the parts of `WorkspaceStore` that are kept. A change is saved 1 s after the last one, one
save at a time, with the revision it was made on. When the save is refused, or a view shows a newer
`workspace` revision, the window drops its waiting change and loads the stored layout.

Helicorder windows start from the main window's cached helicorder settings and keep nothing. Manual
windows start from fixed defaults.

### Local UI state

State that belongs to one window and may be lost stays in the page: hover, open menus, the text
being typed, the tab of a dialog, the scroll position, the zoom of a manual window. It lives in
component state or in `WorkspaceStore`.

A text field that edits a setting keeps the draft locally and follows the stored value while the
user is not editing (`lib/useFollowedDraft.ts`).

If a second window should show it, or it should survive a restart, it is not local: add a setting.

## Add a setting

### A field in an existing section

The example adds `grid_lines: bool` to `display`.

1. **Rust type.** `crates/qn-engine/src/config.rs`: add the field to `DisplaySettings` and its value
   to `Default`. Always serialize it (no `skip_serializing_if`), or a stale stored value survives. If
   the value has a range, check it in `rules()`; if it has several spellings, bring it to one in
   `normalize()`. A new field with a default needs no schema change. Raise `SCHEMA` and write
   `migrate` only when an existing field changes its meaning.
2. **Fixtures.** Add the default to `crates/qn-engine/tests/fixtures/settings/defaults-v1.json` and
   another value to `settings-v1-all.json.gz`. The README beside them says how to edit the gzip file.
3. **Rust tests** in `crates/qn-engine/tests/config.rs`. `defaults_fixture_equals_the_default_impls`
   and `the_settings_v1_all_fixture_round_trips` fail until step 2 is done. Add the rule's bad values
   to `every_section_rule_is_checked`.
4. **Format.** Add the field to its section in [SETTINGS_FORMAT.md](SETTINGS_FORMAT.md).
5. **Page type.** `apps/desktop/src/engine/client.ts`: add the field to the section's type and to
   `defaultConfigView()`. The test "MockEngine starts from the settings store's defaults" compares
   that function with `defaults-v1.json`.
6. **Converter.** `apps/desktop/src/state/sections.ts`: add the pair to `FIELDS` and to the page's
   type (`DisplayPrefs`). `sections.test.ts` checks the round trip.
7. **Writer.** `apps/desktop/src/state/prefs.ts`: `displayPatch` and `locatePatch` list their fields
   one by one, and a field that is missing there is dropped without an error. `generalPatch` and
   `mapPatch` take any field. Add a case to `prefs.test.ts`.
8. **Control.** Add it to the matching `apps/desktop/src/shell/*Settings.tsx`, with a text key in all
   five files of `src/i18n/locales/`. `parity.test.ts` and `literals.test.ts` check the keys.
9. **Use it.** In the page, read it with `useSection("display")`. In the engine or the shell, read
   it from `SharedState::config` when it is needed, or follow the store as `follow_general` does. If
   it changes how an engine draws, the page sends it with the viewport, as it does with the
   spectrogram window.

If the first frame depends on it, it also belongs in the boot cache (`BootCache` and `bootParts` in
`state/config.ts`). That is rare.

A field of `workspace` is different: add it to `WorkspaceDoc` in `config.rs`, to `WorkspaceLayout`
and the converter in `sections.ts`, and to `LAYOUT_SLICES` and `readLayout` in `workspace.ts`.
`readLayout` must accept a layout without the field.

### A new section

Do all of the above, and also:

1. Implement `JsonDocument` and `ConfigSection` for the struct. `backup_summary` needs a new variant
   of `SectionSummary` in `backup.rs`.
2. Add a codec to `codecs()`, after the sections it refers to, and the struct to
   `default_sections()`. A section with secrets stays out of `codecs()`, like `discord`.
3. Add it to `ConfigStore::set`, or give it a writer of its own and name that writer in
   `NotSettable`. Add it to `ConfigView` and `build_view`.
4. In `client.ts`, extend `SectionName`, `BackupSummary`, `SetSection`, `SET_SECTIONS` and
   `BACKUP_SECTIONS`, and `KEYED_SECTIONS` when an import can merge it. In `state/config.ts`, add it
   to `PART_SECTION`, so that its object is kept while its revision stays the same.
5. In `state/backup.ts`, add a case to `formatBackupSummary`, and to `COUNTED_SUMMARY_KINDS` when the
   summary has a count. Add `backup.section.<name>` and `backup.summary.<kind>` to the five locale files, and the
   section to the list in `parity.test.ts`, to `EVERY_SUMMARY` in `backup.test.ts` and to the mock's `backupSummary`
   in `client.ts`.
6. Describe it in SETTINGS_FORMAT.md, and give it a row in [Settings sections](#settings-sections).

A section is one JSON document. Data with many rows, or data that is looked up by key, gets its own
table and a migration instead, like `response_epochs`.

### A new command

1. Prefer a variant of an existing family (`ConfigCommand`, `EventCommand`, `MonitorCommand`).
2. Write one function that takes the shell or the hub, and call it from the `#[tauri::command]` and
   from the dispatch in `bridge.rs`. Register a new command in `generate_handler!` in `lib.rs`.
3. Decide which engine gets it: the caller's (`shell_for`) or the live one. The tests in `hub.rs`
   show how to check that from a manual window.
4. In the page, add it to `EngineClient` and to its three implementations: `TauriEngine` and
   `MockEngine` in `engine/client.ts`, `BridgeEngine` in `engine/bridge.ts`.

### A new notice

1. Add an `EngineEvent` and its JSON in `notice_json`. If only the shell knows the fact, build the
   notice in the shell.
2. If a page that opens later needs it, add its kind to `RETAINED` in `notice.rs` and at the same
   place in `RETAINED_NOTICES` in `state/hub.ts`. A test compares the two lists.
3. If every window shows the same, add it to `LIVE_OWNED`.
4. Add it to `EngineNotice` in `client.ts`.

## Files outside the store

| File | Why it is not in the store |
|---|---|
| Saved and automatic events | the user's documents, opened and copied outside the app |
| 3-D travel-time tables, W-phase Green's functions | large, and can be computed or fetched again |
| Global station catalogue | a downloaded file, replaced as a whole |
| Data of the tsunami simulation: `tsunami/` in the cache folder | downloaded files ([`data/tsunami/`](../data/tsunami/README.md)); a checkout copies them |
| Sea depths that were fetched for a run: `tsunami/cache/` there | can be fetched again. Over 1 GB those go that were not used for longest |
| Logs | needed when the store cannot be opened |
