# State audit: servers, sources and stations

Audience: the agents that implement the state cleanup, and their reviewers. This is the
read-only first phase: an inventory of every fact about servers/sources and stations, the
ways those facts disagree today, the target design, and a phased plan.

**Scope update (2026-12-15).** Settings files and databases are unified into **one SQLite
database behind one store abstraction**, `crates/qn-store` (section 3.3). It has export and
import of chosen sections in a standard gzip JSON format, specified in
docs/SETTINGS_FORMAT.md. This replaces the "engine-owned config file" of the first draft.
Section 1d lists everything persisted today.

**Status (2026-12-16).** P1–P21 are done. Deviations from the plan below:
- `general.theme` defaults to `dark`, the look of builds before the store.
- D27 leftovers are not deleted (user override in P21). At startup the shell moves
  `<app_cache_dir>/responses.db-wal`, `responses.db-shm` and `responses/` once into
  `<app_data_dir>/legacy-backup/<YYYYMMDD>/` (a `-1`, `-2`… suffix when that exists): copy,
  fsync, then remove the originals. If any copy fails, the originals stay and the partial
  copy is removed; an original that cannot be removed stays where it is. The move is
  skipped while `<app_cache_dir>/responses.db` exists, because the P15 migration reads
  those sidecars. `<app_cache_dir>/seedlink_streams/` is deleted (`tauri/legacy_cache.rs`).
  `*.migrated` files stay; `assets-<version>` is not pruned.
- `backup_command{discard}` is idempotent: an unknown or expired token replies `discarded`.
- C7 works per key, not per section: a key that several sections read (`qn.workspace.v2`
  has seven) is deleted only when the engine lists none of them as pending.
  `qn.subscribed.v1` also stays while the row inference is still owed, and the inference
  runs only from a stored `qn.workspace.v2`, never from the default rows. Nothing is
  deleted while `ConfigView.store_durable` is false: an in-memory store (the check modes,
  or a `quakeneko.db` that failed to open) still takes the import, but loses it at exit,
  so the keys stay for the next start.
- Only `EngineCommand::Connect` went; `ConnectSources`, `ReconnectSources`, `Disconnect`
  and `RefreshSourceFdsn` stay as Actor commands behind `config_command` and the tests.
  P21 also removed the Tauri commands `set_background_run` and `set_hardware_acceleration`
  (no callers: the toggles write `general`) and the old single-target fields of
  `FetchHistory`. `openResponsesDir`, `openFileWindow`, `openHistoryWindow` and the
  P13 Rust commands were already gone (commit 6aa399c).
- `fe/state/legacy/` stays for one more release. The guard test also allows
  `fe/harness.tsx`, whose `sessionStorage` keys (`qn.e2e.*`) exist only in the e2e harness.

Line numbers are from the working tree on 2026-12-15, taken while other files were being
edited. When a number is a few lines off, search for the identifier next to it.

Path prefixes used below:

| prefix | path |
|---|---|
| `fe/` | `apps/desktop/src/` |
| `tauri/` | `apps/desktop/src-tauri/src/` |
| `eng/` | `crates/qn-engine/src/` |
| `net/` | `crates/qn-net/src/` |

---

## 0. How state moves today

### Processes, engines, windows

```
one Rust process
 └─ ShellHub (tauri/lib.rs:2042), app.manage(Arc<ShellHub>)
     ├─ live: Shell, Mode::Normal ── Actor #0 (eng/service.rs:4352) ── NetClock (ExpTech NTP)
     │     windows: main, helicorder-N (owner main), analysis-N (owner main)
     ├─ files["manual-1"]: Shell, Mode::Manual (offline) ── Actor #1 ── system clock
     │     windows: manual-1, plus its helicorder-N and analysis-N
     └─ files["manual-2"]: ... Actor #2
 process-wide singletons that already exist:
   ResponseStore         eng/responses.rs:757        sqlite <app_data_dir>/responses.db
   GlobalStationCatalog  net/global_stations.rs:393  <app_cache_dir>/stations-global.tsv.gz
   window-state.json     tauri/window_state.rs:16    app-prefs.json  tauri/gpu.rs:10
```

- **Each window is its own webview and React tree**, with its own `new TauriEngine()`
  (`fe/main.tsx:86-151`). All webviews share one `localStorage` area, because they share an
  origin. Nothing re-reads it after a change, except theme, timezone and keybindings, which
  listen for `storage` events (`fe/components/theme-provider.tsx:155`,
  `fe/components/timezone-provider.tsx:94`, `fe/state/keybindings.ts:570`).
- **Commands are routed by the caller's window label.** `ShellHub::shell_for`
  (`tauri/lib.rs:2146-2163`) sends a command from `manual-1` to Actor #1, whatever the
  command is.
- **Notices.** Each Shell forwards its own Actor's events (`tauri/lib.rs:922-950`). It keeps
  the latest notice of each type (`tauri/lib.rs:390-439`) and replays them to a window that
  subscribes late (`tauri/lib.rs:882-891`, `3308-3328`). A Shell holds **one notice channel
  per window label** (`tauri/lib.rs:883`), so a second `subscribeEvents` from the same webview
  silently replaces the first.
- **Inside a webview**, `WorkspaceProvider` (`fe/state/provider.tsx:295`) calls
  `subscribeEvents` once. It folds the notices into a `SessionStore` (`PageSession`,
  `fe/state/page.ts:22-31`, reducer in `fe/engine/session.ts`). The analysis window
  (`fe/shell/AnalysisWindow.tsx`) and the log window subscribe to nothing.
- **"Once" guards are per webview.** They are JS `WeakSet`s keyed by the `TauriEngine`
  object (`fe/state/provider.tsx:253-254`, `fe/monitor/settings.ts:292`, `fe/engine/ntp.ts:3`).
  They reset on every webview reload, while the Rust engine keeps running.

### The pattern to remove

1. Configuration lives in `localStorage`.
2. Each component that needs it reads it, often into `useState` when it mounts.
3. It is then passed to the engine with each command, or once at startup.

The engine never knows the configured list. It only knows what it was last told. The keys
involved:

- `qn.sources.v1`;
- `qn.subscribed.v1`;
- `qn.history.selection.v1`;
- `qn.history.pickerMode.v2`;
- `qn.monitor.v4`, plus `v1`–`v3` (legacy);
- `ntp.server`;
- `qn.workspace.v2`, whose `prefs` other windows need.

---

## 1. Inventory

**45 facts in scope:** 25 about servers and sources, 20 about stations. Section 1c lists 5
more instances of the same pattern outside the scope.

How to read the **Propagation** column:

| notation | meaning |
|---|---|
| `N:x` | engine notice of type `x`, retained per Shell |
| `C:x` | Tauri command `x` |
| `LS` | `localStorage` |
| `mount` | read once into React state when the component mounts |

### 1a. Servers and sources

| # | Fact | Owner(s) today | Stored in | Writers | Readers | Propagation | Persists |
|---|---|---|---|---|---|---|---|
| S1 | **Configured source list** (id, name, protocol, endpoint, fdsn, filter, discover_taiwan, poll_secs, use_seedlink, use_fdsn, enabled, auto_connect, order) | frontend, in every window | LS `qn.sources.v1` (`fe/engine/sources.ts:69`). React copies: `SourcesSettings.sources` (`fe/shell/SourcesSettings.tsx:94`), `SourceControl.configured` (`fe/shell/TopBar.tsx:225`), `HistoryQueryBar.historySources` (`fe/shell/TopBar.tsx:1102`). Rust holds only the enabled subset it was last sent, as `ActiveSource.config` (`eng/service.rs:4281`, `5011-5013`) | `updateList` / `applyAndConnect` on every edit (`SourcesSettings.tsx:130-147`). `readSources` normalises and re-adds built-ins on every read (`sources.ts:404-443`) | provider startup (`provider.tsx:589`); SourceControl (`TopBar.tsx:225`, `271`, `298`, `474`); HistoryQueryBar (`TopBar.tsx:1103`, `1306`, `1430`, `1453`, `1556`) | LS → mount, or when a menu/popover opens → `C:connect_sources{sources,refresh}` (`tauri/lib.rs:3206`) to the **caller's** Shell. No notice carries the list | LS |
| S2 | **Built-in default sources** (EarthScope, ExpTech Studio) | TS **and** Rust | TS has both (`sources.ts:72-117`). Rust has EarthScope only: `DataSourceConfig::taiwan` (`eng/service.rs:186-200`) and `SourceConfig::taiwan` (`2291-2302`). `ensureBuiltinSources` (`sources.ts:380-402`) | — | `readSources`; built-ins cannot be deleted (`isBuiltinSource`, `sources.ts:111`); headless modes (`tauri/lib.rs:536-540`); `C:connect` (`tauri/lib.rs:595-597`) | none | code |
| S3 | Source presets | TS | `sources.ts:119-195` | — | `addPreset` (`SourcesSettings.tsx:149-165`) | copied into S1 | code |
| S4 | **Transport and endpoint rules** (when SeedLink or FDSN is on; effective host and FDSN URL) | TS **and** Rust | TS: `normalizeSource` (`sources.ts:217-281`), `toggleSourceTransport` (`283-315`), SourceControl protocol label (`TopBar.tsx:246-251`). Rust: `configured_fdsn` / `seedlink_enabled` / `fdsn_enabled` / `effective_*` (`eng/service.rs:202-270`); `status_view` FDSN-only check (`4315-4318`) | — | every use of sources | — | code |
| S5 | **Running source set** (what the live engine has connected) | Actor #0, and any Actor that is told to connect | `Actor.sources` (`eng/service.rs:4374`); `host_links` (`4376`) | `connect_sources` (`5010-5298`); `disconnect` (`5755`); `unsubscribe` marks a source Disconnected (`5945-5949`) | `emit_all_status` (`7783`); FDSN endpoints (`4710-4722`, `7128`, `7148`) | `N:sources` (see S8) | no |
| S6 | **"Needs Apply" signature** | the SourcesSettings component, in every window | React `appliedSig` (`SourcesSettings.tsx:97-99`, `114`), **initialised from LS, not from the engine**. The engine has its own "identical and healthy" test (`eng/service.rs:5061-5069`), using `same_stream_config` / `same_fdsn_config` (`3532-3553`) | `applyAndConnect` (`SourcesSettings.tsx:135-147`) | Apply button (`SourcesSettings.tsx:1042`) | none | no |
| S7 | Startup (auto-connect) set | main window | derived by `startupSourcesOf` (`sources.ts:369-373`) | — | `provider.tsx:585-596`, via `connectSourcesOnce` (`257-278`) | `C:connect_sources`, once per JS engine object | via S1 |
| S8 | **Per-source status and errors** (phase, detail, channels, streams, available_stations) | Actor | `ActiveSource.phase` / `detail` / `subscribed` (`eng/service.rs:4281-4293`) → `SourceStatusView` (`308-320`) | link and discovery handlers; `emit_all_status` (`7783`) | `PageSession.sources` (`fe/state/page.ts:87-89`); SourcesSettings (`93`, `127`); SourceControl (`TopBar.tsx:223`); ChannelsTab (`41`); migration trigger (`provider.tsx:557-562`) | `N:sources` (`tauri/lib.rs:233`, retained at `396`), only to windows of that Shell | no |
| S9 | Aggregate link status ("A +1", phase, "n/m sources connected") | Actor | `Actor.phase` (`eng/service.rs:4393`); `aggregate_*` (`7718-7761`) | `emit_all_status`, `emit_status` | `SessionState.phase/source/detail` (`fe/engine/session.ts:106-113`); SourceControl LED (`TopBar.tsx:220-222`) | `N:status` | no |
| S10 | Source test result | SourcesSettings (React) | `testResult` / `verifiedKey` / `originalKey` (`SourcesSettings.tsx:109-111`) | `probeSource` (`167-189`), via the stateless `C:test_source` (`tauri/lib.rs:3266`) | the edit dialog | command reply | no |
| S11 | **INFO STREAMS catalogue** (streams each SeedLink host advertises) | Actor (per engine), disk cache, React copies | `available_streams` and `host_available_streams` (`eng/service.rs:4388-4392`). Disk: `<app_cache_dir>/seedlink_streams/<host>.json`, TTL 6 h, or 5 min for hosts with ≤ 500 streams (`3566-3640`). React: ServerStationsModal `stations` (`ServerStationsModal.tsx:484`); ChannelsTab `serverStreams` (`ChannelsTab.tsx:44`) | discovery (`on_discover_seedlink_host`, `6174`); `write_seedlink_cache` (`3745`) | `C:search_available_streams` (`4739`); `C:list_available_stations` (`4797`); subscription routing (`5812-5826`); per-source counts (`7763`) | request/reply; a count in `N:sources` | disk (TTL) |
| S12 | **Effective subscribed channels** | Actor | `ActiveSource.subscribed`; `Actor.subscribed` (`eng/service.rs:4381`); `HostSeedLink.active_streams` (`4307`) | filter discovery in `connect_sources`; `subscribe` (`5796`); `unsubscribe` (`5885`); `rebuild_subscribed` (`7197`) | `N:sources.streams`; the `subscribed` flag of `list_available_stations`; monitor station set (`9488`); watchable stations (`7318`) | `N:sources`, `N:stations` | no |
| S13 | **User-pinned subscriptions** | **two owners**: Actor and LS | Actor `extra_subscribed` (`eng/service.rs:4385`, memory only). LS `qn.subscribed.v1` (`sources.ts:70`, `582-667`). One-time inference from `qn.workspace.v2.rows` (`provider.tsx:557-582`, `sources.ts:675-728`) | ChannelsTab (`134-147`); ServerStationsModal (`666-676`); StationMenu (`80-90`); provider migration (`573`); Actor (`5800`, `5889`) | `connectSourcesOnce` (`provider.tsx:268-271`); Actor re-applies pins after discovery (`eng/service.rs:6225-6250`) | LS → `C:subscribe_channels` once at startup. The engine never reports the pinned set | LS only |
| S14 | User un-subscriptions of discovered streams (filter or Taiwan discovery) | **nobody** | nowhere. `unsubscribe` edits only the running set (`eng/service.rs:5885-5966`); discovery re-adds the streams on the next connect (`5130-5160`, `6174`) | — | — | — | **no** |
| S15 | History source options (what the manual window lists) | each manual window | `historySourcesOf(readSources())` (`sources.ts:481-527`) into React `historySources` (`TopBar.tsx:1102-1104`). Refreshed only when the popover opens (`1450-1460`) or on refresh (`1556`). **Includes disabled and FDSN-off sources** | — | `buildHistoryTargets` (`TopBar.tsx:1025`); `C:probe_history_region` (`tauri/lib.rs:3006`); `C:list_history_stations` (`2995`); HistoryStationMap props | endpoints sent in every payload | derived from S1 |
| S16 | History-fetch fallback order | the page, per command | `historyFallbacksOf(readSources())` (`sources.ts:536-561`): enabled and `use_fdsn`, deduplicated by endpoint | — | `TopBar.tsx:1306`, `1430` → `C:fetch_history{fallbacks}` (`tauri/lib.rs:3067-3091`) → `FetchHistory.fallback_sources` | per command | no |
| S17 | Active FDSN endpoints (response fetch, archive backfill) | each Actor | derived from `Actor.sources` (`eng/service.rs:4710-4722`, `7128-7141`, `7148`) | — | `Shell::analyze_channel` (`tauri/lib.rs:709-727`) | request/reply | no |
| S18 | Catalogue URL and items | each Actor | `EngineConfig.catalog_url` (`eng/service.rs:2328`; `None` means USGS; set when the engine spawns, `tauri/lib.rs:522-529`). `CatalogState` (`eng/service.rs:4246`). Manual Actors never poll (`4528-4533`, `6529-6533`) | `poll_catalog` (`8337`) | `SessionState.catalog` (`EventsTab.tsx:473`, `MapStage.tsx:335`) | `N:catalog` | no |
| S19 | **NTP server (configured)** | **two owners**: LS and the live `NetClockHandle` | LS `ntp.server` (`fe/engine/ntp.ts:1`). Clock spawned with `EXPTECH_NTP` plus `FALLBACK_NTP` (`tauri/lib.rs:505-510`; `net/sntp.rs:44-47`) | Settings → Time: `C:set_ntp_server`, then `writeNtpHost` (`fe/shell/Modals.tsx:530-537`); `applySavedNtpHost` once (`provider.tsx:381-384`, `ntp.ts:46-58`) | `Shell::set_ntp_server` (`tauri/lib.rs:813-825`; does nothing on manual Shells, which have no clock) | LS → command; the server in use returns in `N:stats.ntp.server` (`tauri/lib.rs:201-218`) | LS |
| S20 | Engine clock ("now") and NTP status | per Shell | live: NetClock. Manual: `NetClock::system()` (`tauri/lib.rs:499-503`) | — | `SessionState.now/ntp` (`session.ts:114-136`); `now()` in the provider (`provider.tsx:609-625`) | `N:stats` | no |
| S21 | **History station selection** (keys `source id` + `NET.STA`) | LS, plus React in each manual window | LS `qn.history.selection.v1` (`TopBar.tsx:986-1009`); React `selectedKeys` (`1124-1126`) | `updateSelection` (`1333-1336`) | `buildHistoryTargets`; the count (`1405`); auto-fetch (`1290-1312`) | LS (no sync between windows) → `C:fetch_history{targets}` | LS |
| S22 | History picker mode (map or list) | LS + React | `qn.history.pickerMode.v2` (`TopBar.tsx:1111-1119`, `1391-1398`) | `switchPickerMode` | the picker | LS | LS |
| S23 | History probe results (stations with data in `[t0, t1]`) | React, per manual window | `availableCatalogs` (`TopBar.tsx:1105`); HistoryStationMap state (`HistoryStationMap.tsx:180-190`) | probe replies (stateless `eng/service.rs:585`, `885`) | the picker | request/reply | no |
| S24 | **Monitor settings** (step, window, threshold, sound, popup, autostart, exclude list) | **three owners** | LS `qn.monitor.v4`, with v1–v3 migration (`fe/monitor/settings.ts:13-16`, `193-251`). React `monitorSettings` / `monitorRef` in every window (`provider.tsx:356-359`, `707-727`). Each Actor's `MonitorRuntime.settings` (`eng/service.rs:9590-9617`) | MonitorSettings (`fe/shell/MonitorSettings.tsx:93-193`) → `setSettings`, which **writes LS, then** sends `C:monitor_command{monitor_configure}` (`provider.tsx:716-717`); `startMonitorOnce` (`provider.tsx:599`, `settings.ts:292-309`) | MonitorAlerts sound/popup (`MonitorAlerts.tsx:35`); the engine | LS → mount → command. **`N:monitor` does not echo the settings** (`fe/engine/client.ts:712-734`) | LS |
| S25 | Monitor station set | Actor (derived) | `monitor_instruments(subscribed, settings)` (`eng/monitor.rs:718`; `eng/service.rs:9475-9494`) | — | `N:monitor.stations_total` / `stations_live` | `N:monitor` | derived |

### 1b. Stations

| # | Fact | Owner(s) today | Stored in | Writers | Readers | Propagation | Persists |
|---|---|---|---|---|---|---|---|
| T1 | **Station metadata** (coordinates, name, channel epochs, sensitivity, PAZ) | each Actor | `ActiveSource.stations` (`eng/service.rs:4289`); `Actor.stations` (`4408`), merged by `rebuild_stations` (`7238-7340`) from sources, viewport fill, global catalogue, response DB | FDSN station jobs (`on_stations`, `6047`); discovery; `merge_subscribed_stations` (`10684`); `load_mseed` (`5343`); `fetch_history` (`5501`) | `SessionState.stations` (`session.ts:137`) → ChannelsTab (`40`), ChannelPresetMenu (`48`), HelicorderWindow (`58`), StationMenu (`48`), MapStage (`334`), WaveStage (`327-330`), HelicorderStage (`115`), ChannelDetailsModal (`128`). `stations_snapshot` (`tauri/lib.rs:803-809`) **copied** into manual engines (`2191`, `2208`) | `N:stations` (the watchable subset, `eng/service.rs:7336`), per Shell | no |
| T2 | Known-stations memory (coordinates that survive a source switch) | each Actor | `known_stations` (`eng/service.rs:4411`); `remember_known_stations` (`7207`) | connect, disconnect, `on_stations` (`6062`) | `station_meta_lookup` (`4728`); `ensure_viewport_stations` (`7215`); `subscribe` (`5852`) | — | no |
| T3 | Global station catalogue | process static | `GLOBAL_CATALOG` (`net/global_stations.rs:393`); loader (`451`, started at `tauri/lib.rs:3504-3522`); disk `<app_cache_dir>/stations-global.tsv.gz` | the loader, once | `rebuild_stations` fill; `list_available_stations` / search (`eng/service.rs:4746`, `4805`); `C:search_global_stations` and `C:query_global_stations_in_bounds` (`tauri/lib.rs:3033-3065`) | `ApplyGlobalCatalog` goes to the **live Shell only** (`tauri/lib.rs:3519-3521`) | disk cache |
| T4 | **Instrument responses DB** | process static | `ResponseStore` (`eng/responses.rs:757-851`); sqlite `<app_data_dir>/responses.db` (`tauri/lib.rs:3523-3544`) | import / delete / clear commands (`tauri/lib.rs:2825-2937`), then `refresh_responses_all` (`2091-2099`). The FDSN `level=response` cache (`eng/service.rs:1595-1708`) writes **without** that refresh | `enrich_stations_from_response_db` (`10557`); `analyze_channel`; `inspect_channel` | no notice | sqlite |
| T5 | FDSN response fetch (endpoints, trigger) | caller Shell | `Shell::analyze_channel` uses the caller's S17 (`tauri/lib.rs:709-727`); history fetch (`eng/service.rs:1595`) | — | — | — | results go to T4 |
| T6 | Responses summary shown in the UI | React copies | ResponsesSettings `summary` / `rows` (`ResponsesSettings.tsx:37-38`); AnalysisWindow `responseSummary` (`AnalysisWindow.tsx:158-159`) | their own command replies | their own view | request/reply only | no |
| T7 | Available server stations (INFO STREAMS by station, with coordinates and subscribed flag) | Actor, on demand; React cache | `eng/service.rs:4797-4842`; ServerStationsModal (`484-494`) | — | modal; legacy migration (`provider.tsx:565-577`) | request/reply | no |
| T8 | Per-channel liveness and latency | Actor | stats (`eng/service.rs:7034`) → `SessionState.liveChannels`, with a 180 s grace **duplicated** in TS (`session.ts:77`, `114-136`) | — | channel tree, map | `N:stats.latency` | no |
| T9 | Station and channel QC flags | Actor | `refresh_station_qc` (`eng/service.rs:6536`) → `stationQc` / `channelQc` | — | MapStage (`338`) | `N:station_qc` | no |
| T10 | Channel trees, instrument grouping, station → source grouping | TS (derived) | `fe/shell/channels.ts:26-489` (`sourcesOf`, `385`, from `sources[].streams`); open/closed state in ChannelsTab (`55-60`) | — | ChannelsTab, menus | — | no |
| T11 | Wave rows (displayed channels) | each window's WorkspaceStore | main: `rows`, persisted (`fe/state/workspace.ts:1654-1680`, `1744-1765`) in LS `qn.workspace.v2`. Manual: replaced on `N:history` / `N:mseed_loaded` (`provider.tsx:472-526`). Helicorder: `[]` (`provider.tsx:331`) | row actions | WavePane → `C:set_viewport`; the engine fetches and fills stations from viewports (`ensure_viewport_stations`) | per command | LS (main window only) |
| T12 | Loaded dataset stations (manual window) | manual Actor | `load_mseed`, `fetch_history` → `PageSession.mseed` / `history` (`page.ts:61-86`) | — | manual window | `N:mseed_loaded`, `N:history`, `N:stations` | no |
| T13 | **Locate prefs**: velocity model, station terms on/off, pick method | main WorkspaceStore | `prefs.model` / `stationTerms` / `method` (`workspace.ts:125-129`) in LS `qn.workspace.v2`. Manual window: **defaults** (`provider.tsx:310-322`). Helicorder: a copy taken at mount | LocateSection (`459-466`); WaveToolbar / PicksSection (method) | `useAutoLocate` (`72-121`) → `C:event_command{locate}`; `model_choice` (`eng/service.rs:10460`) | per command | LS (main only) |
| T14 | Model capabilities (models with station terms, the 3-D table model, the model list) | TS **and** Rust | `fe/event/panel.ts:60-66` (`TABLE_MODEL`, `TERM_MODELS`, `MODELS`) next to Rust `BundledModel` (`eng/service.rs:10460-10469`) | — | LocateSection | — | code |
| T15 | 3-D travel-time table requests and progress | **each Actor** | `tables: Option<ModelRegistry>` (`eng/service.rs:4418`, `9316-9328`), all sharing one disk cache `<app_cache_dir>/tt-cache` (`10413-10418`); `auto_queue_tables` in every engine (`9333-9356`; on for Normal and Manual, `tauri/lib.rs:519`) | `C:event_command{build_tables3d}` (`9358`) | `EventView.tables` | `N:event` | disk cache |
| T16 | Map station overlays | TS (derived) | `fe/map/overlay.ts` (`stationCollection`, `127`; `shownStations`, `43`), from session stations, rows and QC (`MapStage.tsx:333-349`) | — | map | — | no; the map toggles are in `qn.workspace.v2.map` |
| T17 | Station and channel filters, search | React, per component | ChannelsTab `query` (`43`); ChannelPresetMenu `spec` / `scope` (`51-53`); ServerStationsModal `query` / `filterMode` / `draftSelected` (`485-494`); HistoryQueryBar `search`. **No favourites exist** | — | — | — | no |
| T18 | **Spectrogram prefs, global and per channel** (palette, dB range, STFT window, `channelSpectroDb`, `channelSpectroWindowS`) | main WorkspaceStore | `workspace.ts:125-149`, LS `qn.workspace.v2`. Helicorder window: **copied at mount, store has no storage** (`provider.tsx:325-341`). Manual window: defaults (`310-322`) | SpectroDbControl (`fe/wave/SpectroDbControl.tsx:670-673`); Settings palette and dB editor (`Modals.tsx:454-497`) | WaveCanvas (`54-85`); HelicorderStage (`133-136`); WavePane (`67-104`), which sends `RowSpec.spectro_window_s` | per command | LS (main only) |
| T19 | Helicorder channel and view (nslc, line_s, span_h, filter, kind) | main WorkspaceStore, plus a copy in each helicorder window | `heli` (persisted except `end`); helicorder window copy (`provider.tsx:333-337`) | heli actions | HelicorderStage / HelicorderWindow → `C:set_helicorder` | per command | LS (main only) |
| T20 | Default rows and Taiwan fallback streams | TS **and** Rust | `taiwanBhzRows` (`fe/engine/client.ts:2971-2982`, used by `defaultRows`, `workspace.ts:246`) next to `taiwan_fallback_streams` / `taiwan_bhz` (`eng/service.rs:3215-3235`) | — | first start | — | code |

### 1c. The same pattern outside the scope

- **X1 `hardwareAcceleration`.** Owned by `app-prefs.json` (`tauri/gpu.rs:10`) and by
  `qn.workspace.v2.prefs`. The two are re-synced when Settings opens (`Modals.tsx:203-216`).
- **X2 `runInBackground`.** Stored in `qn.workspace.v2.prefs` and pushed to Rust on mount
  (`fe/App.tsx:85-89`). Until then Rust uses its own default (`tauri/lib.rs:3467`).
- **X3 `locale`.** Read once per webview (`fe/i18n/index.ts:38-50`,
  `fe/state/provider.tsx:351-353`), with no `storage` listener, so windows disagree after a
  change.
- **X4 theme, timezone, keybindings.** Stored in LS and synced through `storage` events. This
  is the correct pattern for local UI prefs.
- **X5 the layout slices of `qn.workspace.v2`.** One writer, the main window. Correct.

### 1d. Everything persisted today

Measured on the development Mac on 2026-12-15. The macOS paths are shown; Windows and Linux
use Tauri's equivalents of the same directories.

| Name | Directory on macOS |
|---|---|
| `<app_data_dir>`, `<app_config_dir>` and `<app_local_data_dir>` | all `~/Library/Application Support/tw.exptech.quakeneko.desktop` (identifier in `apps/desktop/src-tauri/tauri.conf.json:5`) |
| `<app_cache_dir>` | `~/Library/Caches/tw.exptech.quakeneko.desktop` |

The engine's `EngineConfig.data_dir` is `<app_cache_dir>` (`tauri/lib.rs:3496`).

Size classes:

| Class | Size |
|---|---|
| tiny | < 10 KB |
| small | < 1 MB |
| medium | 1–100 MB |
| large | > 100 MB |

| # | What | Where | Writer | Size today | Can be regenerated | Proposed home |
|---|---|---|---|---|---|---|
| PS1 | Instrument responses | `<app_data_dir>/responses.db` (+ `-wal`, `-shm`) | `eng/responses.rs:628-655` (schema), opened at `tauri/lib.rs:3523-3544` | medium: 24 MB + 24 MB WAL | rows from user imports: **no**. Rows labelled `FDSN (<url>)` (`eng/service.rs:1632`): yes | `quakeneko.db` table `response_epochs`, plus a new `origin` column; section `responses` |
| PS2 | Stray `responses.db-wal` and `-shm` | `<app_cache_dir>/` | left behind by the one-time move at `tauri/lib.rs:3526-3537` (D27) | tiny: 48 KB | — | delete (P21) |
| PS3 | Empty `responses/` directory | `<app_cache_dir>/responses/` | no writer in the current code | 0 | — | delete (P21) |
| PS4 | Window geometry | `<app_config_dir>/window-state.json` | `tauri/window_state.rs:335`, `348-360` | tiny: 105 B | no | section `window` |
| PS5 | Hardware acceleration | `<app_config_dir>/app-prefs.json`, written only after a toggle (absent here) | `tauri/gpu.rs:10`, `93-120` (read **before** Tauri's `App` exists) | tiny | no | `general.hardware_acceleration`, read before launch through a read-only peek (`qn_store::peek`) |
| PS6 | "Restart hidden" marker | `<app_local_data_dir>/restart-hidden` | `tauri/updater.rs:40`, `326-330` | 0 B, short-lived | — | **stays a file** |
| PS7 | Update staging | `<app_cache_dir>/update/` | `tauri/updater.rs:66-70` | one installer package, short-lived | yes | **stays a file** |
| PS8 | Global station catalogue | `<app_cache_dir>/stations-global.tsv.gz` | `net/global_stations.rs:451` | medium: 2.1 MB | yes: a download, with a seed copy in `data/` | **stays a file** |
| PS9 | INFO STREAMS cache | `<app_cache_dir>/seedlink_streams/<host>_<port>.json` | `eng/service.rs:3566-3640`, `3745` | medium: 6.5 MB for 3 hosts | yes (TTL 6 h, or 5 min) | table `cache_seedlink_streams`, never exported |
| PS10 | 3-D travel-time tables | `<app_cache_dir>/tt-cache/*.tt3d` | `eng/service.rs:10413-10418`; written as tmp + rename by `crates/qn-velocity/src/tt3d/io.rs:202-203` | **large: 665 MB**, 85 files of about 8 MB | yes, but takes minutes per station | **stays files** |
| PS11 | Extracted assets | `<app_cache_dir>/assets-<version>/` (stations, velocity) | `eng/assets.rs:186-197` | small: 1 MB per version; old versions are never pruned | yes, from the binary | **stays files** |
| PS12 | Green's-function store | the resource dir, or `<app_cache_dir>/gf/gf_taiwan_reg.bin.zst` (absent here) | `eng/assets.rs:25-55` | large | yes, bundled | **stays a file** |
| PS13 | Saved events | `~/Documents/QuakeNeko/events/*.json`, plus exports (`.hypo71`, QuakeML …) | `eng/service.rs:8186-8260`, `eng/saved.rs:184-263` | small: 88 KB, about 10 KB per event | **no**: the user's work | **stays files** |
| PS14 | Automatic events | `~/Documents/QuakeNeko/events/auto/*.xml` (QuakeML) | `eng/service.rs:9420-9431`; `eng/monitor.rs:618`, `1858` (the last 7 days are restored at start) | about 50 KB per event | **no** | **stays files** |
| PS15 | Logs | `~/Library/Logs/tw.exptech.quakeneko.desktop/quakeneko-YYYY-MM-DD.log[.gz]` | `tauri/logging.rs` (keeps 7 days); directory chosen at `tauri/lib.rs:3386-3400` | small: 256 KB | — | **stays files** |
| PS16 | localStorage | WebKit, **one store per origin**: `~/Library/WebKit/<bundle or executable>/WebsiteData/Default/<hash>/<hash>/LocalStorage/localstorage.sqlite3`. The dev build here has two origins: `http://localhost` (vite) and `tauri://localhost` (D28) | `fe/`, keys in the table below | small: < 100 KB | no | the DB sections below. Only `qn.boot.v1`, a first-paint cache, remains |
| PS17 | Old egui app settings | `~/Library/Application Support/tw.ExpTech.QuakeNeko/{config.toml,layout.json}` | the old egui binary (`crates/quakeneko`). Its crates are being removed by another change | tiny: 20 KB, last written 2026-11-09 | — | **Out of scope** (C12). The desktop app never reads it; not migrated; left alone |
| PS18 | WebKit caches and preferences | `~/Library/Caches/<executable>/WebKit/` (network cache), `~/Library/Preferences/<executable>.plist` | WebKit and the OS | medium: 75 MB | yes | not ours; left alone |
| PS19 | Environment variables | `QN_LOG_DIR`, `QN_EVENTS_DIR`, `QN_GF_STORE`, `QN_RECORD_DIR`, `QN_CATALOG_URL` (bridge), and the mode flags `QN_SMOKE`, `QN_REALCHECK`, `QN_RECORD`, `QN_EVENTCHECK`, `QN_BRIDGE` | `tauri/lib.rs`, `tauri/bridge.rs`, `eng/assets.rs` | — | — | stay environment variables (dev and test hooks). **The engine reads no config file today** |

**localStorage keys and their sections.** All 14 keys, with their owners:

| Key | Owner | Section in the DB |
|---|---|---|
| `qn.sources.v1` | `fe/engine/sources.ts:69` | `sources` |
| `qn.subscribed.v1` | `fe/engine/sources.ts:70` | `subscriptions` |
| `qn.history.selection.v1` | `fe/shell/TopBar.tsx:986` | `stations.history_selection` |
| `qn.history.pickerMode.v2` | `fe/shell/TopBar.tsx:1113`, `1394` | `stations.picker_mode` |
| `qn.monitor.v4`, plus legacy `v3`, `v2`, `v1` | `fe/monitor/settings.ts:13-16` | `monitor` |
| `ntp.server` | `fe/engine/ntp.ts:1` | `time.ntp_server` |
| `qn.workspace.v2` → `prefs.method`, `model`, `stationTerms` | `fe/state/workspace.ts:200` | `locate` |
| `qn.workspace.v2` → `prefs.pickDisplay`, `spectroPalette`, `spectroDb`, `spectroWindowS`, `rowHeightPx`, `startupSpanS` | same | `display` |
| `qn.workspace.v2` → `prefs.channelSpectroDb`, `channelSpectroWindowS` | same | `channel_prefs` |
| `qn.workspace.v2` → `prefs.runInBackground`, `hardwareAcceleration` | same | `general` |
| `qn.workspace.v2` → `map` | same | `map` |
| `qn.workspace.v2` → `rows`, `liveSpan`, `filter`, `lastFilter`, `left`, `eventPanel`, `heli`, `autoSeen` | same | `workspace`. `top` is dead once TopPane is deleted (frontend audit, section 4.1) and is dropped |
| `theme` | `fe/components/theme-provider.tsx:78` | `general.theme` |
| `locale` | `fe/i18n/index.ts:38` | `general.locale` |
| `timezone` | `fe/components/timezone-provider.tsx:5` | `general.timezone` |
| `qn.keybindings.v1` | `fe/state/keybindings.ts:68` | `keybindings` |

**Why some things stay files.** Everything else moves into the DB.

- **PS10, the tt3d tables.**
  - 665 MB of binary blobs of about 8 MB each.
  - Written atomically by `qn-velocity`, which has no DB dependency and is used by the
    command-line tools too.
  - Read whole, one station at a time, and can be regenerated.
  - Inside the DB they would make every backup, VACUUM and WAL checkpoint heavy, and
    clearing them would need SQL instead of deleting a directory.
  - They are not memory-mapped today, but the size argument alone settles it.
- **PS13 and PS14, the events.**
  - User documents in `Documents`, in formats other tools open (JSON, HYPO71, QuakeML).
  - Users copy and share them by hand.
  - Listing scans the folder, and the monitor restores 7 days from it.
  - A DB would hide them. If listing ever gets slow, add a non-exportable
    `cache_event_index` (path, mtime, summary) rebuilt by scanning. That is not needed now.
- **PS15, the logs.**
  - Append-only on a hot path from every thread; rotated and gzipped.
  - Read by people and attached to bug reports.
  - Must keep working when the DB is broken.
- **PS8, the global station catalogue.** A verbatim download of a published file, in the
  same format as the bundled seed in `data/`. It is parsed by `qn-net`, which must stay free
  of storage dependencies, and it can be downloaded again.
- **PS11 and PS12, the assets and the GF store.** Their consumers need file paths (the ONNX
  model, the velocity files, the zstd store). They are re-extracted from the binary or the
  resources.
- **PS6 and PS7, the updater files.** Artefacts of the update process, not settings. They must
  survive a crash in the middle of an update and be readable before anything else starts.

---

## 2. Desync bugs

**Status:**
- **Verified**: the failing path was followed through the code end to end.
- **Suspected**: the code path exists, but the impact depends on timing or on code not traced.

### Summary

| ID | Sev | Title | Status |
|---|---|---|---|
| D1 | High | Settings → Sources in a manual window reconfigures that window's offline engine | Verified |
| D2 | High | Monitor settings changed in a manual window reach the wrong engine; the main window keeps a stale copy | Verified |
| D3 | Med | Setting NTP in a manual window does nothing but is saved | Verified |
| D4 | High | Unapplied source edits leak into connect/startup and hide "needs Apply" | Verified |
| D5 | Med | "Applied" is assumed to equal "all enabled sources" | Verified |
| D6 | Med | Two windows editing sources: lost update; stale SourceControl list | Verified |
| D7 | High | A webview reload re-runs startup on the engine that is still running | Verified |
| D8 | Med | Unsubscribing a discovered stream does not persist | Verified |
| D9 | Med | Removing a station in a manual window deletes the live window's saved subscription | Verified |
| D10 | Low | Pinned subscriptions have two owners; orphans are never shown | Verified (two owners); impact suspected |
| D11 | Med | History lists disabled and FDSN-off sources; fallbacks do not | Verified |
| D12 | Med | History selection is shared through LS between manual windows; orphan keys still counted | Verified |
| D13 | Low | History targets and fallbacks come from different config snapshots | Verified |
| D14 | Med | Manual windows run on the system clock, not the NTP clock | Verified |
| D15 | Low | Every launch first syncs NTP with the default host | Verified |
| D16 | Med | Monitor settings saved before validation; TS and Rust ranges differ | Verified |
| D17 | Med | Analysing manual-window data never fetches FDSN responses | Verified |
| D18 | Med | Responses changes are not broadcast | UI part verified; engine part suspected |
| D19 | Low | Global catalogue readiness reaches only the live engine | Path verified; impact suspected |
| D20 | Med | Manual engines get a one-time copy of station metadata | Verified |
| D21 | Low | The catalogue is duplicated per engine; manual windows never load it | Verified |
| D22 | Med | Helicorder windows use a snapshot of prefs; their edits are lost | Verified |
| D23 | Med | Manual windows use default prefs (station terms, model, per-channel dB) | Verified |
| D24 | Low | Two engines may build the same tt3d table at once | Suspected |
| D25 | Low | Duplicated definitions that can drift (defaults, monitor ranges, model lists, rows) | Verified as duplication |
| D26 | Latent | One notice channel per window label | Verified constraint |
| D27 | Med | The old move of `responses.db` left its WAL behind | Verified (code and files on disk) |
| D28 | Med | Dev and bundled builds keep different localStorage, but share the DB and window state | Verified (files on disk) |

### Details

**D1. Settings → Sources in a manual window reconfigures the manual engine.**
- *Scenario:* open a manual window, open Settings (button at `fe/shell/TopBar.tsx:207`, in
  every mode), Sources, Apply.
- *What happens:*
  - `applyAndConnect` (`fe/shell/SourcesSettings.tsx:135-147`) calls `engine.connectSources`.
  - `connect_sources` (`tauri/lib.rs:3206-3214`) routes by window label to the manual Shell
    (Mode::Manual).
  - `Actor::connect_sources` (`eng/service.rs:5010`) has no offline guard, so the manual
    engine opens SeedLink sockets and starts discovery.
  - The live engine is unchanged.
  - The edits are in LS, so the main window's Settings and SourceControl now disagree with
    what the live engine runs.
- *Also affected:* Disconnect (`TopBar.tsx` is live-only, but `SourcesSettings.tsx:142`
  calls `disconnect` when nothing is enabled) and `refresh_source_fdsn`
  (`SourcesSettings.tsx:241`).
- *Status:* Verified.

**D2. Monitor settings changed in a manual window.**
- *Scenario:* Settings → Monitor in a manual window (`fe/shell/Modals.tsx:502`, not gated by
  mode).
- *What happens:*
  - `setSettings` (`fe/state/provider.tsx:710-718`) writes `qn.monitor.v4`.
  - It then sends `monitor_configure` to the manual engine, which never runs the monitor
    (offline, `eng/service.rs:4532`).
  - The live monitor keeps the old settings.
  - The main window's React copy (`provider.tsx:356`) is stale. Its next change overwrites
    the manual window's edit with stale values.
  - After a restart the live monitor picks up the manual edit.
- *Status:* Verified.

**D3. Setting NTP in a manual window.**
- *What happens:* `Modals.tsx:530-537` calls `set_ntp_server` on the manual Shell, which
  has no clock (`tauri/lib.rs:499-503`, `821-823`), so it does nothing and returns Ok.
  `writeNtpHost` still saves the host.
- *Result:* the live clock keeps the old server until the next start. The manual window
  shows an empty server, because its `ntp_json` has no clock (`tauri/lib.rs:212-216`).
- *Status:* Verified.

**D4. Unapplied source edits leak.**
- *The cause:* every edit, toggle, reorder or delete in Settings writes `qn.sources.v1` at
  once (`updateList`, `SourcesSettings.tsx:130-133`). Apply is a separate step (`135-147`).
- *Consequences:*
  1. SourceControl's per-source Connect and "Connect all" read LS (`TopBar.tsx:270-285`,
     `474-481`). They connect edits the user never applied.
  2. Reopening Settings recomputes `appliedSig` from the edited list (`97-99`). The
     "needs Apply" highlight disappears although the engine still runs the old config.
  3. The next launch silently applies the edits (`provider.tsx:589-596`).
- *Status:* Verified.

**D5. "Applied" is assumed to equal "all enabled sources".**
- *The facts:*
  - Startup connects only enabled sources that also have `auto_connect`
    (`provider.tsx:589-596`; `sources.ts:369-373`).
  - A per-source Disconnect removes the source from the running set (`TopBar.tsx:270-288`).
- *The bug:* Settings still computes `appliedSig` from all enabled sources (`97-99`), so it
  shows "applied" while the engine runs a different set. Apply then sends every enabled
  source, whatever `auto_connect` says (`143`).
- *Status:* Verified.

**D6. Two windows editing sources.**
- *What happens:*
  - SourcesSettings seeds its state at mount (`SourcesSettings.tsx:94-96`).
  - SourceControl's `configured` is refreshed only when its menu opens (`TopBar.tsx:225`,
    `298`).
  - No `storage` listener exists for these keys. The only ones are for keybindings, theme
    and timezone.
- *Result:* main and manual Settings open at once means the last writer wins, and the other
  window's edits are lost.
- *Status:* Verified.

**D7. A webview reload re-runs startup on the running engine.**
- *What happens:* `connectSourcesOnce`, `migratedLegacySubs`, `startMonitorOnce` and
  `applySavedNtpHost` are guarded per JS object (`provider.tsx:253-278`,
  `monitor/settings.ts:292-309`, `ntp.ts:3`). After a reload of the main webview (the error
  boundary's button, `fe/main.tsx:49`; devtools; a full HMR reload) the Rust engine,
  still running, receives three things again:
  1. `connect_sources(startup set)`. `connect_sources` **replaces** the running set
     (`eng/service.rs:5010-5104`), so sources the user connected by hand, with
     `auto_connect` off, are dropped.
  2. `monitor_configure` and `monitor_start`. This restarts a monitor the user had stopped.
  3. `set_ntp_server`.
- *Status:* Verified.

**D8. Unsubscribing a discovered stream does not persist.**
- *What happens:*
  - StationMenu (`fe/shell/StationMenu.tsx:80-90`) and ServerStationsModal (`666-669`)
    remove the channel from `qn.subscribed.v1`. A filter-discovered channel was never in it.
  - They also remove it from the running set (`eng/service.rs:5885-5966`).
  - On the next Apply, reconnect or launch, discovery with the source's `filter` re-adds it
    (`5130-5160`, `6174`).
- *Status:* Verified.

**D9. Removing a station in a manual window removes the live subscription.**
- *What happens:* StationMenu is used in ChannelsTab (`524`) and MapStage (`1131`) in every
  mode. "Remove" in a manual window calls `unsubscribe_channels` on the manual engine
  (correct). It then calls `removeSavedSubscriptions` on the **shared** `qn.subscribed.v1`
  (`StationMenu.tsx:84`). The live window loses that pinned channel at its next launch.
- *Status:* Verified.

**D10. Pinned subscriptions have two owners.**
- *Two owners:* the engine `extra_subscribed` (memory, `eng/service.rs:4385`) and LS
  (written only after the engine acknowledges, `ChannelsTab.tsx:141-147`).
- *Orphans:* pins for a deleted source stay in LS forever. They are routed only if a host
  advertises them (`eng/service.rs:6225-6250`), and no UI lists them.
- *Status:* two owners verified; impact suspected.

**D11. History lists disabled and FDSN-off sources; fallbacks do not.**
- *What happens:* `historySourcesOf` (`sources.ts:481-527`) checks neither `enabled` nor
  `use_fdsn`. `historyFallbacksOf` (`536-561`) checks both.
- *Result:* a source the user disabled is still probed and fetched in the manual window,
  but never used as a fallback.
- *Status:* Verified.

**D12. History selection shared through LS between manual windows.**
- *Two windows:* both read `qn.history.selection.v1` at mount (`TopBar.tsx:1124-1126`) and
  write the whole set on each change (`1333-1336`). The last writer wins, and the other
  window shows a selection that is not saved.
- *Orphan keys:*
  - Keys of deleted or renamed sources stay. `readSources` also renames duplicate ids
    (`sources.ts:433-435`).
  - The trigger counts `selectedKeys.size` (`TopBar.tsx:1405`): it says "N stations" while
    `buildHistoryTargets` resolves none, so Fetch only re-opens the picker.
- *Status:* Verified.

**D13. Targets and fallbacks from different snapshots.**
- *What happens:* targets use the `historySources` snapshot taken at mount (`TopBar.tsx:1103`).
  Fallbacks re-read LS at fetch time (`1306`, `1430`). After a Settings edit in another
  window, one fetch mixes two versions of the configuration.
- *Status:* Verified.

**D14. Manual windows run on the system clock.**
- *The cause:* `Shell::start` gives Mode::Manual `NetClock::system()`
  (`tauri/lib.rs:499-503`). docs/ARCHITECTURE.md requires one NetClock as the only source
  of "now".
- *Result:* "now", the history time picker's limit and any "until now" clamp differ from the
  main window by the NTP offset.
- *Status:* Verified.

**D15. Every launch first syncs NTP with the default host.**
- *What happens:* the clock is spawned with `EXPTECH_NTP` (`tauri/lib.rs:505-510`) before the
  page applies the saved host (`provider.tsx:382-384`, `ntp.ts:46-58`).
- *Status:* Verified.

**D16. Monitor settings saved before validation; ranges differ.**
- *What happens:*
  - `provider.tsx:716-717` writes LS, then sends `monitor_configure`.
  - `monitor_to_engine` (`tauri/lib.rs:2401-2407`) or `Actor::monitor_configure`
    (`eng/service.rs:9590-9594`) can refuse it.
  - The page swallows the error (`.catch(() => undefined)`).
- *The two range sets:*
  - TS: step 5–300, window 60–3600, threshold 0–9 (`fe/monitor/settings.ts:21-23`).
  - Rust: step 1–600, window 30–3600, magnitude −5–10 (`eng/monitor.rs:121-123`).
- *Status:* Verified.

**D17. Analysing manual-window data never fetches FDSN responses.**
- *What happens:* `Shell::analyze_channel` (`tauri/lib.rs:709-727`) asks the **caller's**
  engine for its active FDSN endpoints (`eng/service.rs:4710-4722`). A manual engine has no
  sources, so the list is empty and responses that are missing are never fetched.
- *Status:* Verified.

**D18. Responses changes are not broadcast.**
- *UI part:* after an import in the analysis window, the Settings → Responses summary in
  the main window stays stale (`ResponsesSettings.tsx:37`, `AnalysisWindow.tsx:158`). There
  is no notice.
- *Engine part:* FDSN-cached responses (`eng/service.rs:1595-1708`, `1708-1738`) do not call
  `refresh_responses_all`, so other engines keep stations without the new sensitivity.
- *Status:* UI part verified; engine part suspected.

**D19. Global catalogue readiness reaches only the live engine.**
- *What happens:* only the live engine gets `ApplyGlobalCatalog` (`tauri/lib.rs:3519-3521`).
  A manual engine whose stations were built before the catalogue loaded keeps stations
  without coordinates until something else rebuilds them.
- *Status:* path verified; impact suspected.

**D20. Manual engines get a one-time copy of station metadata.**
- *What happens:* `import_mseed_paths` and `fetch_history` pass `live.stations_snapshot()`
  (`tauri/lib.rs:2191`, `2208`, `803-809`). Coordinates or sensitivities the live engine
  learns later never reach that window, and the manual engine's FDSN results never reach
  the live one.
- *Status:* Verified.

**D21. The catalogue is duplicated per engine.**
- *What happens:* manual engines skip polling (`eng/service.rs:4528-4533`, `6529-6533`).
  Their Events tab shows "loading" until the user presses refresh, then holds a second copy
  with another `fetched_at`.
- *Status:* Verified.

**D22. Helicorder windows use a snapshot of prefs.**
- *What happens:* the window copies `prefs` and `heli` from LS at mount, into a store with
  no storage (`provider.tsx:325-341`).
- *Result:* palette or per-channel dB changes made in the main window do not reach an open
  helicorder window. Changes made in it (SpectroDbControl, `HelicorderStage.tsx:133-136`)
  are lost when it closes.
- *Status:* Verified.

**D23. Manual windows use default prefs.**
- *What happens:* `provider.tsx:310-322` builds the manual store from `defaultWorkspace()`.
- *Result:* a user who turned station terms off, picked another model or method, or tuned
  per-channel dB gets the defaults in manual windows. `useAutoLocate` (`72-121`) then
  locates with station terms on.
- *Status:* Verified.

**D24. Two engines may build the same tt3d table at once.**
- *What happens:* the live and manual engines each open their own table registry on the same
  `tt-cache` directory (`eng/service.rs:9316-9356`, `10413-10418`). Each auto-queues every
  station it knows (`tauri/lib.rs:519`). The same station's table can be built twice at once.
- *Writes:* each write goes to a fixed `<name>.tt3d.tmp` and is then renamed
  (`crates/qn-velocity/src/tt3d/io.rs:199-203`). Two builders of the same station can write the
  same `.tmp` at once, and one rename can then pick up a file the other is still writing.
  The minimum cost is doubled CPU work, which takes minutes per station.
- *Status:* suspected. The tmp-name collision is verified by reading; whether it happens in
  practice depends on timing.

**D25. Duplicated definitions that can drift.**
- Built-in sources: ExpTech exists only in TS (`sources.ts:87-101`).
- Rust `DataSourceConfig` has no `auto_connect` field (`eng/service.rs:150-182`), so serde
  silently drops it.
- TS has no `streams` field.
- Monitor ranges (D16).
- `TERM_MODELS` / `MODELS` (`fe/event/panel.ts:60-66`) duplicate the Rust model list.
- Taiwan rows (T20).
- The 180 s live grace (T8).
- *Status:* verified as duplication. Values already differ only for the monitor ranges and
  the `auto_connect` field.

**D26. One notice channel per window label.**
- *What happens:* `subscribe_events` replaces the window's channel (`tauri/lib.rs:883`). Any
  second subscriber in the same webview, for example a future hook in the analysis window,
  silently steals all notices from the first.
- *Why it matters:* the frontend store must own the only subscription.
- *Status:* verified constraint.

**D27. The old move of `responses.db` left its WAL behind.**
- *What happens:* the one-time move from the cache dir to the app data dir renames only the
  main file (`tauri/lib.rs:3526-3537`).
- *On this machine:* `<app_cache_dir>` still holds a 45 KB `responses.db-wal` and its `-shm`,
  with no database next to them.
- *Result:* whatever was not checkpointed at the time of the move never reached the moved
  database.
- *Lesson for every migration in this plan:* open the old database with SQLite (`ATTACH`,
  which replays its WAL) and copy the rows. Never rename a WAL-mode file on its own.
- *Status:* verified, from the code and the files on disk.

**D28. Dev and bundled builds keep different localStorage.**
- *What happens:* WebKit keys localStorage by origin. Under `~/Library/WebKit/quakeneko-desktop/`
  there are two `localstorage.sqlite3` files: one for `http://localhost` (`bun run tauri dev`)
  and one for `tauri://localhost` (the bundled build).
- *Shared parts:* `responses.db` and `window-state.json` live in the identifier's data
  directory, which both builds share.
- *Result:* on one machine, sources, subscriptions, monitor settings, NTP and prefs depend on
  how the app was started, while responses and window geometry do not.
- *Fix:* moving every setting into the engine's DB.
- *Status:* verified, from the files on disk.

---

## 3. Target design

### 3.1 One owner per fact

"DB" below means `quakeneko.db`, the store of 3.3. A section name in backticks is a DB
section (docs/SETTINGS_FORMAT.md, section 4).

| Fact(s) | Single owner | Persisted in | Reaches windows via |
|---|---|---|---|
| S1 configured sources, S2 built-ins, S4 rules, S6 needs-Apply, S7 startup set | `ConfigStore` (Rust singleton) + `eng/sources.rs` rules | DB `sources` | `N:config` to **every** window |
| S3 presets | TS constant (a UI pick list; the engine normalises what is added) | code | — |
| S5 running set, S8 per-source status, S9 aggregate | the live Actor | — | `N:sources`, `N:status`, mirrored to every Shell |
| S10 test result | component draft state | — | command reply |
| S11 INFO STREAMS, S12 effective subscriptions, S25 monitor station set | the live Actor | S11 only: DB table `cache_seedlink_streams` | `N:sources`; `C:list_available_stations` / `C:search_available_streams` routed to live |
| S13 pins, S14 unpins | `ConfigStore` (`subscriptions.pinned` / `unpinned`); written only by the live Actor | DB `subscriptions` | `N:config` |
| S15 history sources, S16 fallbacks, S17 FDSN endpoints | derived in Rust from `ConfigStore` `sources` (`eng/sources.rs`) | — | `N:config.history_sources`; endpoints resolved inside the engine |
| S18 catalogue | the live Actor; mirrored to file Shells | — | `N:catalog` in every Shell |
| S19 NTP server | `ConfigStore` `time.ntp_server` | DB `time` | `N:config`; status in `N:stats.ntp` |
| S20 clock | **one** `NetClock` in `SharedState` | — | `N:stats` in every Shell |
| S21 history selection, S22 picker mode | `ConfigStore` `stations` | DB `stations` | `N:config` |
| S23 probe results | component state (per time window, can be recomputed) | — | reply |
| S24 monitor settings | `ConfigStore` `monitor` (validated by the engine before it is stored) | DB `monitor` | `N:config` |
| T1 metadata, T2 known stations | `StationRegistry` (Rust singleton) | — (optional later: a non-exportable `cache_station_meta`) | `N:stations` per Shell (each engine's watchable subset), built from the registry |
| T3 global catalogue | `GlobalStationCatalog` (existing static) | file PS8 | registry rebuild in **every** engine |
| T4 responses DB, T5 response fetch | `ResponseStore`; from P15 a typed view over `qn-store` with a change hook | DB table `response_epochs` (+ `origin`); section `responses` | `N:responses` to every window |
| T6 responses summary | same | — | `N:responses` |
| T7, T8, T9 | the live Actor | — | as today |
| T10, T16, T17 | derived in TS, or component state | — | — |
| T11 rows, T19 helicorder view | each window's WorkspaceStore (view state). Only the main window persists | DB `workspace` (main window) | `config_command{get, include: workspace}` to the main window only |
| T12 loaded dataset | the manual Actor | — | as today |
| T13 locate prefs, T18 spectrogram prefs | `ConfigStore` `locate`, `display`, `channel_prefs` | DB | `N:config` |
| T14 model capabilities | Rust `BundledModel` | code | `N:config.models` (late phase, optional) |
| T15 tt3d tables | **one** table registry in `SharedState` | files PS10 | `N:event.tables` |
| T20 default rows | Rust `taiwan_bhz` | code | `N:config.default_rows` (optional; or keep TS pinned by a test) |
| X1 hardware acceleration, X2 run in background, X3 locale, X4 theme, timezone, keybindings | `ConfigStore` `general`, `keybindings` | DB | `N:config`. Before launch, `hardware_acceleration` is read with `qn_store::peek` |
| X5 layout, map toggles | `ConfigStore` `workspace` (main window), `map` | DB | as T11; `map` in `N:config` |
| PS4 window geometry | `tauri/window_state.rs`, through the store | DB `window` | Rust only |

### 3.2 Rust: the shared singletons

A new `SharedState` is created once in the desktop shell's `run()` setup and stored in
`ShellHub`. Its `Arc` goes into each `Shell::start` and each `Actor`, through a new field
`EngineConfig.shared: Option<Arc<SharedState>>`.

```rust
// eng/shared.rs (new)
pub struct SharedState {
    pub store: Arc<qn_store::Store>,  // quakeneko.db: settings sections, responses, caches (3.3)
    pub config: ConfigStore,          // eng/config.rs: typed, validated sections over `store`
    pub stations: StationRegistry,    // eng/stations.rs: merged station metadata
    pub clock: Arc<dyn EngineClock>,  // the one NetClock; ShellHub keeps the handle
    pub tables: TableRegistry,        // one tt3d registry over the tt-cache directory
}
```

`GlobalStationCatalog` stays a process static, as today, and gains a change hook.
`ResponseStore` stays a static until P15. Then it becomes a typed view over `store`: the
static keeps only an `Arc` to it, so `lookup_response` and the other free functions keep
working.

**Why an injected `Arc` rather than a bare `static`:**
- The qn-engine test binaries spawn many engines at once in one process. A `static` would
  leak configuration between tests.
- In the app it is still a singleton: the shell creates exactly one, and keeps it in a
  `OnceLock<Arc<SharedState>>` in `tauri/lib.rs` for code without a `ShellHub` handle.
- With `shared: None`, an engine builds a private `SharedState` over `Store::in_memory()`.
  Engine tests that do not care keep today's behaviour.

**Write paths: one per fact.**
- `ConfigStore::apply(ConfigCommand) -> Result<ConfigView>` is the only general writer of
  settings. It validates, normalises (with `eng/sources.rs`), writes through the store,
  bumps `revision` and notifies.
- Two narrow writers belong to the live Actor:
  - `ConfigStore::record_applied(signature)` when it connects at startup or on Apply;
  - `ConfigStore::pin(nslcs)` / `unpin(nslcs)` from its `subscribe` / `unsubscribe`.
- Manual Actors only read: history sources, fallbacks, FDSN endpoints, prefs.
- Only the live Actor streams. It reads `sources` at startup and on its new commands
  `ApplySources`, `ConnectSource{id}` and `DisconnectSource{id}`.
- The backup importer (3.5) never writes tables itself. It calls each section codec's
  `import(tx, …)` inside one transaction; each codec is implemented by the section's owner.

**Routing in ShellHub (`ShellHub::live()`):**
- **Always the hub or the live Shell:**
  - `config_command`, `backup_command`;
  - `monitor_command` (`monitor_replay` stays bridge-only);
  - `set_ntp_server`, `connect_sources`, `connect`, `disconnect`, `refresh_source_fdsn`
    (until they are removed);
  - `search_available_streams`, `list_available_stations`;
  - the response commands (already hub-level).
- **Window-scoped:**
  - `event_command`, `set_viewport`, `set_helicorder`, `remove_viewport`;
  - `subscribe_frames`, `subscribe_events`;
  - `fetch_history`, `import_mseed_paths`, `pick_mseed_files`;
  - `analyze_channel`, `inspect_channel`;
  - `subscribe_channels` / `unsubscribe_channels`. On the live engine these persist pins; on
    a manual engine they only edit the loaded dataset.

**Fan-out.** One `qn-shared` forwarder thread in ShellHub listens to the store's
`StoreChange` events. It calls `publish_notice` on **every** Shell: live, plus each file
Shell as it is created.
- A change to `settings` → `config`.
- A change to `response_epochs` → `responses`, plus `RefreshResponses` to every engine.
- A change to a `cache_*` table → nothing.

Each Shell retains the latest `config` and `responses` notices for late subscribers. The
same thread also:
- mirrors the live Shell's `sources`, `status` and `catalog` notices into file Shells;
- sends `ApplyGlobalCatalog` to every Shell when the catalogue loads;
- applies a `time.ntp_server` change to the shared clock.

Since the clock is shared, `ntp_json` reads it in every Shell.

### 3.3 The store: one SQLite database (`crates/qn-store`)

**One file, one owner.**
- **Location:** `<app_data_dir>/quakeneko.db`, which on macOS is
  `~/Library/Application Support/tw.exptech.quakeneko.desktop/quakeneko.db`. Both the dev and
  the bundled build use it, which fixes D28.
- **Who opens it:** the desktop shell, once, in `setup`, before the main window is created.
  It is held in `SharedState`.
- **Check modes and the bridge** use `Store::in_memory()`. Its sources are `[EarthScope]`
  only, matching today's headless `Connect(SourceConfig::taiwan())`, and every legacy section
  is marked imported, so startup never waits.
- **Engine tests** use `Store::in_memory()` or a temporary file.

**Crate boundaries.**
- `qn-store` depends only on `rusqlite` (workspace, `bundled`), `serde`, `serde_json`, `flate2`
  and `thiserror`.
- It knows nothing about sources or monitors. It does five things:
  1. stores section documents, tables and caches;
  2. runs migrations;
  3. broadcasts changes;
  4. reads and writes the archive format (docs/SETTINGS_FORMAT.md);
  5. computes generic previews.
- The typed sections live in `eng/config.rs`. Each implements `qn_store::SectionCodec`:

  ```rust
  pub trait SectionCodec: Send + Sync {
      const NAME: &'static str;          // stable section name
      const SCHEMA: u32;                 // newest data schema
      const DEFAULT_EXPORT: bool;
      fn modes(&self) -> &'static [ImportMode];        // overwrite / merge / skip
      fn migrate(&self, from: u32, data: Value) -> Result<Value, SectionError>;
      fn validate(&self, data: &Value) -> Result<(), Vec<Problem>>;
      fn export(&self, conn: &Connection, opts: &ExportOptions) -> Result<Value, StoreError>;
      fn preview(&self, conn: &Connection, incoming: &Value, mode: ImportMode) -> Result<SectionPreview, StoreError>;
      fn import(&self, tx: &Transaction, incoming: Value, mode: ImportMode) -> Result<ImportCounts, StoreError>;
      fn summary(&self, data: &Value) -> String;
  }
  ```

  Helpers in `qn-store` implement `export` / `preview` / `import` for the common case of a
  JSON document in `settings`, plus keyed merges (`merge_by_key`) for list and map sections.
  `responses` implements them over its table.
- `qn-net` and `qn-velocity` do not depend on `qn-store`.

**Schema at `user_version` 1:**

```sql
PRAGMA journal_mode = WAL;  PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = ON;   PRAGMA busy_timeout = 5000;

CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
  -- revision, created_by, last_opened_by, legacy_imported.<section>, migrated.<file>

CREATE TABLE settings (          -- one JSON document per section
  section    TEXT PRIMARY KEY,   -- stable name (docs/SETTINGS_FORMAT.md, section 4)
  schema     INTEGER NOT NULL,   -- that section's data schema
  data       TEXT NOT NULL,      -- JSON object; unknown fields preserved
  revision   INTEGER NOT NULL,   -- meta.revision at the last write
  updated_at INTEGER NOT NULL    -- unix ms
);

CREATE TABLE response_epochs (   -- the columns of eng/responses.rs:634-650, plus:
  …,
  origin TEXT NOT NULL DEFAULT 'user'   -- 'user' (imported file) | 'fdsn' (downloaded)
);                                -- + the two existing indexes

CREATE TABLE cache_seedlink_streams (
  host TEXT PRIMARY KEY, fetched_at INTEGER NOT NULL,
  stream_count INTEGER NOT NULL, data TEXT NOT NULL
);
```

**`cache_*` tables:**
- they hold data that can be regenerated, and are never exported;
- `Store::clear_caches()` empties them (`config_command{clear_caches}`). A Settings button for
  it is optional and is not part of any phase;
- a schema migration may drop and recreate a cache table instead of migrating it.

**Sections.** The stable names, with full shapes in docs/SETTINGS_FORMAT.md:

| Section | Holds | Kind | Exported by default |
|---|---|---|---|
| `general` | locale, timezone, theme, run_in_background, hardware_acceleration | engine-validated | yes |
| `time` | ntp_server | engine | yes |
| `sources` | the configured data sources | engine | yes |
| `subscriptions` | pinned, unpinned | engine | yes |
| `stations` | history_selection, picker_mode, favourites (reserved) | engine | yes |
| `monitor` | monitor settings | engine | yes |
| `locate` | picker method, velocity model, station terms | engine | yes |
| `display` | pick display, row height, startup span, spectrogram palette, dB, window | engine | yes |
| `channel_prefs` | per-NSLC spectrogram dB and window | engine | yes |
| `map` | base map, layer toggles | engine | yes |
| `keybindings` | shortcut overrides | app-validated | yes |
| `workspace` | main-window rows, panes, live span, filters, helicorder view, unread markers | app-validated | yes |
| `window` | window geometry per label | engine | no (specific to one machine's screens) |
| `responses` | instrument response epochs (the table) | engine | no (size; shown in the UI) |

**App-validated sections** (`keybindings`, `workspace`) are UI state that only the
frontend reads.
- The engine stores them as opaque objects of at most 1 MiB.
- The app validates them field by field when it loads them, with the existing readers
  (`loadWorkspace`, `readKeybindingOverrides`).
- This keeps the "frontend only displays" rule for data, while UI layout stays UI.

**One writer, many readers.**
- **Writes.** There is one writer connection, behind a mutex, and every write goes through
  `Store::write(|tx| …)`. That is one transaction; then `meta.revision += 1`; then, after
  the commit, a `StoreChange { revision, sections, tables }` goes to the subscribers
  (crossbeam channel).
- **Reads.** A small pool of read-only connections (4) serves response lookups from several
  engines. WAL readers never block the writer.
- **Owners:**
  - `ConfigStore` is the only writer of `settings`;
  - `ResponseStore` (from P15) is the only writer of `response_epochs`;
  - the INFO STREAMS code is the only writer of `cache_seedlink_streams`.
- **Another process on the same file**, for example a dev build next to the installed app:
  the writer checks `PRAGMA data_version` every 2 s and before each write. A change made by
  another process reloads the sections and is broadcast as if it were local.

**Schema versions and migrations.**
- **Table layout** is versioned by `PRAGMA user_version`.
  - `qn-store` holds an ordered list of migrations (`crates/qn-store/migrations/0001_init.sql` …).
  - They are applied in one transaction when the DB opens.
  - Before migrating, the store runs `VACUUM INTO 'quakeneko.db.bak-v<old>'` and keeps one
    backup.
- **Section data** is versioned by `settings.schema`, one per section.
  - The section's `migrate(from, data)` migrates it forward when it is read.
  - The same function migrates archive files.
- **A DB from a newer build** (its `user_version` is newer than this build knows):
  - open it read-only and use defaults in memory;
  - show a problem message ("settings were written by a newer QuakeNeko");
  - never write.
- **A section with a newer schema:**
  - keep the stored JSON untouched and use defaults in memory;
  - list the section in `ConfigView.read_only_sections`, which disables its controls.
- **A corrupt file** (`SQLITE_CORRUPT`, `SQLITE_NOTADB`):
  - rename it to `quakeneko.db.corrupt-<unix>` and start fresh;
  - import the legacy sources again (they exist until P21);
  - show a problem message;
  - never retry in a loop.

**Pre-launch peek.** `qn_store::peek(path, section) -> Option<Value>` opens the DB read-only
with no migrations, for `tauri/gpu.rs` before Tauri's `App` exists. A missing or locked DB
gives `None`, and the built-in default applies.

**Size.**
- `settings`: under 100 KB.
- `response_epochs`: tens of MB (24 MB here).
- Caches: a few MB.
- The large items stay outside the DB (1d).

### 3.4 One-time migration into the store

**From files, in Rust.** `qn-store` has a framework that records `meta.migrated.<name>`;
each step lands in its owner's phase.

| From | To | Phase | How |
|---|---|---|---|
| `<app_data_dir>/responses.db` | `response_epochs` | P15 | `ATTACH` the old file (SQLite replays its WAL, see D27), then `INSERT … SELECT` with `origin = CASE WHEN source_file LIKE 'FDSN (%' THEN 'fdsn' ELSE 'user' END`, then `DETACH`. Rename the old file **with its `-wal` and `-shm`** to `responses.db.migrated`, which is deleted one release later |
| `<app_config_dir>/window-state.json` | `window` | P17 | read, write, rename to `.migrated` |
| `<app_config_dir>/app-prefs.json` | `general.hardware_acceleration` | P17 | same |
| `seedlink_streams/*.json` | — | — | not migrated (a cache). The directory is deleted in P21 |
| `<app_cache_dir>/responses.db-wal`, `-shm`, `responses/` | — | P21 | deleted (D27 leftovers) |
| egui `config.toml` / `layout.json` | — | — | out of scope (PS17, C12) |

**From localStorage, sent by the page.** The engine cannot read a webview's
`localStorage`, so the page sends its legacy data once. The legacy sections use the store's
section names:

| Section | Legacy keys |
|---|---|
| `sources` | `qn.sources.v1` |
| `subscriptions` | `qn.subscribed.v1`, plus the inference from `qn.workspace.v2.rows` |
| `monitor` | `qn.monitor.v4`, and `v3` / `v2` / `v1` through the existing TS reader |
| `time` | `ntp.server` |
| `stations` | `qn.history.selection.v1`, `qn.history.pickerMode.v2` |
| `locate`, `display`, `channel_prefs` | the matching fields of `qn.workspace.v2.prefs` |
| `general` | `theme`, `locale`, `timezone`, `qn.workspace.v2.prefs.runInBackground` / `hardwareAcceleration`. `hardware_acceleration` comes from `app-prefs.json` when that file exists |
| `map`, `workspace` | the matching parts of `qn.workspace.v2` |
| `keybindings` | `qn.keybindings.v1` |

**Steps:**
1. When the DB opens, `ConfigStore` reads the `settings` table. A missing section is not
   imported yet and holds its defaults.
2. `ConfigView.legacy_pending` lists the sections not imported yet.
3. The page's legacy module (`fe/state/legacy/`) has one file per section that the current
   build owns.
   - It reads those keys **with the existing, tested TS readers**: `readSources`,
     `readSavedSubscriptions` plus `inferSubscriptionsFromRows`, `readMonitorSettings`,
     `readNtpHost`, `readHistorySelection`, `loadWorkspace()`, `readKeybindingOverrides`,
     `readLocale`, `readTimeZone`.
   - It converts the values to the section shapes (snake_case).
   - It sends them in `config_command{import_legacy{sections}}`.
4. **The first import of each section wins.**
   - Any window may send it.
   - The engine accepts the **first** import of each section, under the writer mutex, and
     ignores later ones.
   - A section with no legacy data is imported as its defaults.
   - With D28 this means the first origin to start (dev or bundled) provides the values.
     The user can carry the other build's settings over by exporting them from it before
     upgrading it.
5. The engine validates and normalises again, writes the sections, records
   `meta.legacy_imported.<section>`, and broadcasts `config`.
6. **Live startup steps** (NTP host, sources, pins, monitor):
   - each waits until its section is imported, **or 15 s after the live Shell starts**;
   - each then runs once per engine lifetime. That is not once per webview, which fixes D7.
7. Legacy keys and files are **left in place** until P21, so a downgrade still works. After
   P21 the page deletes each key once its section is imported.

Each later phase adds one file under `fe/state/legacy/` and moves one section. A section
is therefore imported exactly when the code that reads it switches to the store. Edits made
between releases are not lost.

### 3.5 Notices and commands

The existing conventions, which every addition follows:
- Command families are one Tauri command with a tagged `cmd`: `event_command{cmd}` →
  `EngineClient.event(cmd)`, and `monitor_command{cmd}` → `monitor(cmd)`.
- Rust enums use `#[serde(tag = "type", rename_all = "snake_case")]`.
- A notice's `type` is snake_case, in `EngineNotice` (`fe/engine/client.ts:627`) and
  `notice_json` (`tauri/lib.rs:220`).
- Every command exists in five places:
  1. `TauriEngine`;
  2. `MockEngine` (`fe/engine/client.ts:1513`);
  3. `BridgeEngine` (`fe/engine/bridge.ts`);
  4. the bridge dispatch (`tauri/bridge.rs:216-540`);
  5. the `invoke_handler` list (`tauri/lib.rs:3655`).

#### New notice `config`

It is retained per Shell and sent to every window. The field shapes are those of
docs/SETTINGS_FORMAT.md, section 4.

```ts
| { type: "config"; config: ConfigView }

type SectionName =
  | "general" | "time" | "sources" | "subscriptions" | "stations" | "monitor" | "locate"
  | "display" | "channel_prefs" | "map" | "keybindings" | "workspace" | "window" | "responses"

interface ConfigView {
  revision: number                                         // meta.revision; mirrors drop older views
  section_revisions: Partial<Record<SectionName, number>>  // mirrors replace only the sections that changed
  legacy_pending: SectionName[]                            // not imported from localStorage yet (3.4)
  store_durable: boolean                                   // the store is a file; false in memory (C7)
  read_only_sections: SectionName[]                        // written by a newer build (3.3)
  general: GeneralSettings                                 // locale, timezone, theme, run_in_background, hardware_acceleration
  time: { ntp_server: string | null }
  sources: DataSourceConfig[]                              // configured list, priority order, normalised
  builtin_ids: string[]                                    // cannot be deleted
  needs_apply: boolean                                     // enabled-source signature != last applied one
  history_sources: HistorySourceOption[]                   // derived in Rust, decision C1
  subscriptions: { pinned: string[]; unpinned: string[] }
  stations: { history_selection: string[]; picker_mode: "map" | "list"; favourites: string[] }
  monitor: MonitorSettings                                 // what the engine accepted
  locate: { method: string; model: string; station_terms: boolean }
  display: DisplaySettings
  channel_prefs: Record<string, ChannelPrefs>
  map: MapSettings
  keybindings: { overrides: Record<string, KeyCombo> }
  workspace?: WorkspaceDoc                                 // only in the reply to `get` with include: ["workspace"]
  limits: { monitor: { step_s: [number, number]; window_s: [number, number]; notify_magnitude: [number, number] } }
}
```

**What is left out of the view:**
- `window` and `responses`: one is read only by Rust, the other is a table.
- `workspace`: it is fetched only by the main window.

**When a `config` notice is sent:** a commit that changes only `workspace` or `window` bumps
`revision` without sending one. Mirrors accept gaps in revisions.

#### New notice `responses`

Retained, sent to every window:
`{ type: "responses"; summary: ResponseInventorySummary; revision: number }`.

#### Changed notices

- `sources`, `status` and `catalog` are mirrored from the live Shell into file Shells.
- `stats.ntp` comes from the shared clock in every Shell.
- The live engine keeps one `SourceStatusView` per enabled configured source, with phase
  `disconnected` after a per-source Disconnect. Today the entry disappears. Keeping it lets
  the page join the configured list and the statuses by id.

#### New command `config_command{cmd: ConfigCommand}`

`EngineClient.config(cmd): Promise<ConfigView>`. It resolves with the new view. Every window,
the caller included, also receives it as `N:config`.

```ts
type ConfigCommand =
  | { type: "get"; include?: "workspace"[] }
  | { type: "import_legacy"; sections: { section: SectionName; data: object }[] }   // 3.4
  | { type: "set"; section: SetSection; patch: object }
  | { type: "channel_prefs_set"; nslc: string; spectro_db?: SpectroDbRange | null; spectro_window_s?: number | null }
  | { type: "source_upsert"; source: DataSourceConfig }               // add or replace by id
  | { type: "source_remove"; id: string }                             // refuses built-ins; prunes history keys
  | { type: "source_move"; id: string; before: string | null }        // reorder (null = last)
  | { type: "sources_apply" }                                         // the old "Apply & Connect" (refresh)
  | { type: "source_connect"; id: string }                            // runtime only, config unchanged
  | { type: "source_disconnect"; id: string }                         // runtime only
  | { type: "sources_connect_all" } | { type: "sources_disconnect_all" }
  | { type: "source_refresh_fdsn"; id: string }
  | { type: "clear_caches" }                                          // empties the cache_* tables
type SetSection = "general" | "time" | "stations" | "locate" | "display" | "map" | "keybindings" | "workspace"
```

**Rules for `set`:**
- **How it applies:** `patch` is merged shallowly into the section, then the section's
  validation runs. An invalid patch is refused with its problems, and nothing changes.
- **Sections it refuses:** `sources`, `subscriptions`, `monitor`, `channel_prefs`, `window`
  and `responses` have their own writers.
- **`workspace`** is accepted only from the main window. The hub checks the label, so there
  is one writer.
- **Side effects:**
  - `time` also re-targets the shared clock;
  - `general.run_in_background` updates `BackgroundState` at once;
  - `general.hardware_acceleration` takes effect at the next launch.

#### Kept, with persistence moved into the engine

- `monitor_command{monitor_configure}`. The hub validates it, stores it in `monitor`, then
  forwards it to the live Actor. `ConfigView.monitor` is the echo.
- `subscribe_channels` / `unsubscribe_channels`. The live Actor pins and unpins.

#### Changed commands (P13)

- `fetch_history{t0, t1, targets: {source_id, channels}[]}`. The engine resolves the
  endpoints, protocol, filter and fallbacks from the config. `fdsn_url`, `protocol`, `filter`
  and `fallbacks` are dropped.
- `probe_history_region{source_ids, bounds…, t0, t1}`.
- `listHistoryStations` and `queryGlobalStationsInBounds` are **removed** from
  `EngineClient`. The frontend never calls them (frontend audit, section 4.1).

#### New command `backup_command{cmd: BackupCommand}`

`EngineClient.backup(cmd): Promise<BackupReply>`. It runs at hub level, on a blocking task
(`spawn_blocking`), as `pick_and_import_response_files` does (`tauri/lib.rs:2840-2850`).

```ts
type ImportMode = "overwrite" | "merge" | "skip"
type BackupCommand =
  | { type: "inventory" }
  | { type: "export"; sections: SectionName[]; include_downloaded_responses?: boolean; path: string | null }
  | { type: "preview"; path: string | null }
  | { type: "apply"; token: string; plan: Partial<Record<SectionName, ImportMode>> }
  | { type: "discard"; token: string }

type BackupReply =
  | { type: "inventory"; sections: SectionInfo[] }
  | { type: "exported"; path: string; bytes: number; sections: SectionName[]; redacted: string[] } // source ids whose URL userinfo was removed
  | { type: "preview"; token: string; file: { name: string; version: number; app_version: string; created: string };
      problems: Problem[]; sections: SectionPreview[] }
  | { type: "applied"; sections: { section: SectionName; mode: ImportMode; added: number; changed: number; removed: number }[];
      restart_needed: boolean }
  | { type: "cancelled" } | { type: "discarded" }

interface SectionInfo { section: SectionName; summary: string; bytes: number; items: number | null;
                        default_export: boolean; read_only: boolean }
interface SectionPreview { section: SectionName; known: boolean; summary: string; bytes: number;
                           modes: ImportMode[]; default_mode: ImportMode; problems: Problem[];
                           diff: { added: number; changed: number; removed: number; unchanged: number } | { fields: string[] } }
interface Problem { code: string; severity: "error" | "warning"; section?: SectionName; path?: string; message: string }
```

**Dialogs.**
- `path: null` makes the shell show the native dialog (`rfd`).
- The default file name is `quakeneko-YYYYMMDD-HHMM.json.gz`, from the engine clock in
  `general.timezone`.
- Tests, the bridge and the mock pass a path.

**The preview token.**
- The parsed file stays in the hub under a token.
- There is one at a time. It is dropped after `apply`, after `discard`, or after 10 minutes.
- `apply` validates again inside its transaction.

**No new notice.**
- The reply is enough.
- After `apply`, the store's change produces `config` and `responses` notices for every
  window.
- An `apply` that wrote `workspace` also makes the hub send the view, even when nothing else
  changed (P20). The view leaves the layout out, but its `section_revisions.workspace` tells
  the main window to drop its pending save and load the layout again. When the import runs in
  the main window itself, the page also holds its layout saves until the reply
  (`holdLayoutForImport`, `fe/state/layout.ts`).
- Progress: the UI shows a busy state until the reply. No timer-driven motion. If exporting
  responses ever takes more than a few seconds, add a `backup_progress{done, total}` notice
  driven by real row counts.

**MockEngine** keeps exported archives in memory under `mock://…` paths. It also accepts
`preview` of an archive that a test seeds.

#### Removed (P21)

- From `EngineClient`, its three implementations, the Tauri handlers and the bridge:
  `connectSources`, `connect`, `disconnect`, `refreshSourceFdsn`, `setNtpServer`.
- `EngineCommand::Connect(SourceConfig)` and `SourceConfig`. Headless modes send
  `ConnectSources(vec![earthscope_source()])`, the first of `builtin_sources()`.
- The other client methods the frontend audit found unused (FA-C1, see 4.3).

### 3.6 Frontend: one store per webview

**`fe/state/hub.ts` (new): the notice hub.**
- A module-level singleton: `let hub: NoticeHub | null`.
- `noticeHub(engine)` makes the **only** `engine.subscribeEvents` call in the webview
  (this respects D26) and fans each notice out to listeners.
- The `SessionStore` in `WorkspaceProvider` (`provider.tsx:460`) listens through it, and so
  does the analysis window.

**`fe/state/config.ts` (new): the config mirror.**
- **The singleton.** `ConfigMirror` has `getState()` and `subscribe()` for
  `useSyncExternalStore`. It holds the `ConfigView`, the latest `SourceStatusView[]`, the
  aggregate status and the responses summary.
- **Revisions.** It drops any view with a lower `revision` than the one it holds. It replaces
  only the sections whose `section_revisions` changed, so the other sections keep their
  object identity and selectors do not re-render.
- **Hooks:**
  - `useConfig(selector)` and `useSection(name)`;
  - `useSourceRows()`: the configured list joined with the statuses by id, plus the
    aggregate. It replaces the join in SourceControl (`TopBar.tsx:229-263`) and
    `statusById` (`SourcesSettings.tsx:127`);
  - `useHistorySources()`;
  - `useResponsesSummary()`.
- **Actions.** `configActions(engine)` and `backupActions(engine)`: thin wrappers around the
  commands.

**The first-paint cache `qn.boot.v1`**, the only localStorage key after P21.
- **What it holds:** `{revision, general: {locale, timezone, theme}, from_store?, workspace?}`.
  `from_store: true` marks a `general` copied from the store's own section (P18 on); a
  cache without it predates the import of `general`, so its look is read from the old
  `theme`, `locale` and `timezone` keys instead, which the import is about to store.
- **Who writes it:** the mirror, on every `config`, and the main window, on its workspace
  replies.
- **Who reads it:** each webview, once at startup, before the first notice arrives. It
  supplies the theme class, the i18n locale, the timezone and the main WorkspaceStore's
  first state.
- **It is a cache, never an owner.** When the engine's view arrives, it wins. If its
  revision differs from the cached one, the engine's values replace the cached ones. Losing
  the cache costs at most one frame drawn with the default theme.

**`fe/state/legacy/index.ts` (new).**
- Gathers `fe/state/legacy/*.section.ts` with `import.meta.glob(..., { eager: true })`, so
  each phase adds a file and never edits a shared list.
- On the first `config` whose `legacy_pending` is not empty, it sends one `import_legacy`
  with the sections it knows.

**`fe/state/frames.ts` (new, P8a).** `FrameStore` moves out of `provider.tsx`
(`100-199`) unchanged. Frame-path work from the frontend audit (FA-A3: the helicorder frame
merge at `provider.tsx:189`, and deferring notices while a window is hidden) then no longer
touches the state phases' file.

**`fe/state/page.ts`.** It gets structural sharing of the event view and a `jobProgress`
slice in P8b (FA R5-A, 4.3).

**Rules:**
- No component copies a config fact into `useState`. A draft is allowed: the source edit
  form, the ServerStationsModal selection before Apply, the history time picker.
- A test enforces the `localStorage` allowlist (P21): only `qn.boot.v1`, plus the legacy
  folder until it is deleted.
- `WorkspaceStore` keeps view state. The main window persists `workspace` through
  `set{workspace}`, debounced by 1 s. Other windows never persist.

### 3.7 Shared helpers to extract

**Rust:**

**R1 `eng/sources.rs` (new).**
- *Moves out of `eng/service.rs`:* `SourceProtocol`, `DataSourceConfig` with its methods
  (`130-270`), `SourceStatusView` (`308`), `HistorySourceQuery` (`348`).
- *Ports of the TS rules:*
  - `normalize_source` (from `fe/engine/sources.ts:217-281`);
  - `normalize_sources`, covering id de-duplication and built-in adoption (`404-443`,
    `380-402`);
  - `toggle_transport` (`294-315`);
  - `active_signature` (`348-366`), which replaces the "identical" check built on
    `same_stream_config` / `same_fdsn_config` (`eng/service.rs:3532-3553`, `5061-5069`);
  - `startup_sources` (`369-373`).
- *New functions:*
  - `builtin_sources()` (EarthScope and ExpTech). It replaces `DataSourceConfig::taiwan`,
    `SourceConfig::taiwan` and `From<SourceConfig>` (`eng/service.rs:186-300`, `2278-2302`)
    and the TS `DEFAULT_*` (`sources.ts:72-117`).
  - `history_sources()` and `history_fallbacks()` (from `sources.ts:481-561`), with one
    shared eligibility rule.
  - `fdsn_endpoints_in_priority()`, which replaces the bodies at `eng/service.rs:4710-4722`
    and `7128-7141` and the endpoint walk in `clients_for_nslcs` (`7148`).

**R2 `eng/config.rs` (new).**
- `ConfigStore`, `ConfigView`, `ConfigCommand`, and the typed structs of every section.
- The `SectionCodec` implementations for every section except `responses`.
- `config::codecs()`, the registry the backup uses.
- It is the only writer of `settings`.

**R3 `eng/stations.rs` (new).** `StationRegistry` takes over:
- `known_stations` (`4411`), `remember_known_stations` (`7207`), `station_meta_lookup`
  (`4728`);
- the global-catalogue fill inside `rebuild_stations` (`7305-7325`);
- `enrich_stations_from_response_db` (`10557`), `build_offline_stations` (`10608`),
  `merge_subscribed_stations` (`10684`);
- `stations_snapshot` in the shell (`tauri/lib.rs:803-809`) and the `fallback_stations`
  parameters (`eng/service.rs` `LoadMseed` / `FetchHistory`).

**R4 `tauri/commands.rs` (new).**
- One plain function per command family: `config_command(hub, cmd)`, `backup_command`,
  `history_*`, `monitor_command`.
- Both the `#[tauri::command]` wrappers in `tauri/lib.rs` and the `match` in
  `tauri/bridge.rs:216-540` call them.
- Today every command is implemented twice (see `fetch_history`: `tauri/lib.rs:3067` and
  `tauri/bridge.rs:424`).

**R5 ShellHub.**
- `ShellHub::live()`, `ShellHub::publish_all(notice)`, and the routing table in 3.2.
- `refresh_responses_all` (`tauri/lib.rs:2091-2099`) becomes
  `ShellHub::responses_changed(clear_missing)`, driven by `StoreChange` on
  `response_epochs`.

**R6 Monitor limits.**
- The engine is the only source of the ranges (`eng/monitor.rs:123`).
- `ConfigView.limits.monitor` carries them.
- The TS `check*` validators (`fe/monitor/settings.ts:69-139`) take the limits as a
  parameter instead of `STEP_RANGE` / `WINDOW_RANGE` / `THRESHOLD_RANGE` (`21-23`).

**R7 `crates/qn-store` (new).** The store, the section trait, migrations, the archive, and
`peek`. It replaces five pieces of separate persistence code:
- the response DB's own connection and schema (`eng/responses.rs:150-180`, `628-655`);
- the ad-hoc move of the DB (`tauri/lib.rs:3523-3544`, D27);
- the window-state file I/O (`tauri/window_state.rs:325-360`);
- the hardware-acceleration file (`tauri/gpu.rs:10-120`);
- the INFO STREAMS disk cache (`eng/service.rs:3566-3640`, `3745`).

**R8 The `responses` codec** in `eng/responses.rs`. It does the table-backed export, preview
and import, with the `origin` rule of docs/SETTINGS_FORMAT.md 4.14.

**TypeScript:**

**F1 `fe/engine/nslc.ts` (new).** It merges:
- `nslcKey` / `toNslc` / `stationOf` (`fe/state/workspace.ts:223-244`);
- `normalizeSubscriptionKey` (`fe/engine/sources.ts:563-574`);
- `normChannelLoc` / `liveChannelKey` (`fe/engine/session.ts:79-86`);
- `stationOf` (`fe/engine/client.ts:2632`), which equals `stationKey`
  (`fe/event/format.ts:127`, FA H12);
- `stationCodeOf` / `stationChannelNslcs` (`fe/shell/TopBar.tsx:1011-1023`);
- `stationId` / `channelsOf` (`fe/shell/channels.ts:26`, `82`);
- `stationClickChannels` (`fe/map/overlay.ts:185`).

Other moves:
- `parseNslc` (`fe/event/format.ts:55`) is used only by tests (FA section 4.1), so it is
  deleted rather than merged.
- `preferredChannelsForStation` / `verticalChannelsOf`
  (`fe/shell/ServerStationsModal.tsx:58-77`) move to `channels.ts`.

**F2 `fe/state/hub.ts` and `fe/state/config.ts`** replace every config read and write in:
- `fe/engine/sources.ts:404-457`, `582-667`;
- `fe/engine/ntp.ts`;
- `fe/monitor/settings.ts:193-251`;
- `fe/shell/TopBar.tsx:986-1009`, `1111-1119`, `1391-1398`;
- `provider.tsx:253-278`, `356-359`, `381-384`, `557-600`, `707-727`;
- the theme, timezone, i18n and keybindings storage code;
- `WorkspaceStore.persist` (`fe/state/workspace.ts:1744`).

**F3 `fe/state/legacy/`.** The legacy readers move here from their current files. The
whole folder is deleted in the release after P21.

**F4 `useSourceRows()`.** One join of configured sources and statuses, used by
SourceControl, SourcesSettings and ChannelsTab (`sourcesOf`, `fe/shell/channels.ts:385`).

**F5 `fe/state/sections.ts` (new).** The only place that converts the section documents
between camelCase and snake_case: `workspace`, `display`, `locate`, `channel_prefs`, `map`,
`general` and `keybindings`. The legacy collectors and the WorkspaceStore persistence use
it.

`useSystemDark` from the first draft is now the frontend audit's H1
(`useResolvedTheme`, batch FA-X1). It is not part of this plan.

### 3.8 What stays local UI state

Everything persistent moves into the DB. The first draft kept theme, timezone, locale,
keybindings and the layout in localStorage. That changed for two reasons: export and import
must carry them (the user's requirement), and D28.

| State | Where | Why it stays local |
|---|---|---|
| `qn.boot.v1` | LS | A first-paint cache (3.6), never an owner |
| `selection`, `anchor`, `window`, `history` (zoom stack), `armed`, `activePane`, `cursor`, `selectedPick`, `modal`, `mapFocus`, `savedRows` / `savedWindow` | memory | Interaction state, per window, short-lived |
| `rows` and `heli` of manual and helicorder windows | memory | Each window's own view. A new helicorder window seeds from `workspace.heli`; the seed is not a shared fact |
| Drafts and query results: SourcesSettings `editing` / `isNew` / `testResult` / `verifiedKey` / `originalKey` / `draggingId`; ServerStationsModal `draftSelected` / `initialSelected` / `query` / `filterMode` / `mode` / `openNets` / `stations`; ChannelsTab `query` / `expanded` / `closedSources` / `closedNets` / `serverStreams`; ChannelPresetMenu `open` / `scope` / `spec`; HistoryQueryBar `search` / `pickerOpen` / `startEpoch` / `spanS` / `availableCatalogs`; HistoryStationMap probe and box state; AnalysisWindow `calibration` / `useViewportSpan` / tabs; the backup preview | memory | Uncommitted input, or results for the current view and time window. They can be recomputed, and no other window needs them. A draft becomes a fact only when a command commits it |
| `ConfigMirror`, `SessionStore`, `FrameStore` | memory | Mirrors of engine state |

### 3.9 Decisions to confirm with the user before the phase that needs them

| ID | Decision | Before |
|---|---|---|
| C1 | History sources become "enabled sources with a usable archive": FDSN sources; SeedLink sources with `use_fdsn` and a paired URL; Winston and Earthworm sources. Disabled sources disappear from the manual window (D11). Today they are listed | P13 |
| C2 | The history selection becomes app-wide and stays in sync live across manual windows (D12). Today it is per window, with the last writer winning | P13 |
| C3 | Explicit Apply stays. Edits are saved immediately in the engine; connections change only on Apply. `needs_apply` is computed by the engine | P9 |
| C4 | A per-source Disconnect stays temporary: the next launch reconnects `auto_connect` sources, as today | P9 |
| C5 | Manual windows move to the shared NTP clock (D14) | P7 |
| C6 | Spectrogram palette, dB range, window, per-channel overrides and the locate prefs become app-wide: every window uses the same values (D22, D23) | P12 |
| C7 | Legacy keys and files stay until P21. Then each is deleted once its section is imported | P21 |
| C8 | Theme, locale, timezone, keybindings, map toggles, the main window's layout, window geometry, hardware acceleration and run-in-background also move into the DB, so they are exported and are the same in dev and bundled builds (D28) | P17, P18 |
| C9 | Instrument responses move into `quakeneko.db`. `responses.db.migrated` is kept for one release, then deleted | P15 |
| C10 | Export defaults: every section except `window` and `responses`. Downloaded (`fdsn`) responses are included only when the user asks | P19 |
| C11 | Importing `sources` defaults to merge by id. Connections change only on Apply, as after any edit | P19 |
| C12 | The old egui app (`~/Library/Application Support/tw.ExpTech.QuakeNeko`) is out of scope. Its crates are being removed by another change. Its data is neither read nor migrated | — |

---

## 4. Phased plan

### Commands

Rust, from the repo root:

```bash
cargo fmt --check
cargo clippy --workspace --all-targets
cargo test -p qn-store                              # from P4
cargo test -p qn-engine
cargo test -p quakeneko-desktop
cargo test -p quakeneko-desktop --features bridge   # when tauri/bridge.rs changes
```

Frontend, from `apps/desktop`:

```bash
bun run lint && bun run typecheck && bun run test
QN_BROWSER=webkit bunx playwright test e2e/<spec>.ts   # mock engine, offline
```

### Rules for every phase

- Every phase leaves the app fully working, and can ship alone.
- Tests run offline: use the mock SeedLink and FDSN servers in `crates/qn-engine/tests/common`.
- Fixtures go under `crates/<crate>/tests/fixtures/`, with a README saying how they were made.
- Migration code is tested against copies of real files, including a WAL-mode SQLite file
  whose WAL is not checkpointed (D27).
- Do not commit or push. Do not contact ExpTech or any production host. Never touch the
  user's real `~/Library` files in tests: use temporary directories.

### 4.1 Order and parallelism

```
 P1 ───────────────────────────┐
 P2 ──────────────┐            │
 P3 ──────────────┼────────────┤
 P4 ─┬────────────┴─► P6 ──────┴─► P7 ─► P8a ─┬─► P9 ─► P10 ─► P11 ─┬─► P12 ─────────────────────────────┐
     │                                        └─► P8b (before P18)  └─► P13 ─► P14 ─► P15 ─► P16 ─► P17 ─┴─► P18 ─► P19 ─► P20 ─► P21
     └─► P5 (done before P19) ─────────────────────────────────────────────────────────────────────────────────────────┘
```

**Phases that may run in parallel.** These touch disjoint files:

| Set | Why it is safe |
|---|---|
| P1 ∥ P2 ∥ P3 ∥ P4 | |
| P5 ∥ P6, and P5 ∥ any of P7–P18 | P5 touches only `crates/qn-store/src/archive.rs`, its tests and its fixtures |
| P8b ∥ P9 ∥ P10 ∥ P11, in order on the right | P8b touches only `page.ts`, `page.test.ts`, `App.tsx`, `JobBar.tsx` and one line of `WaveStage.tsx` |
| P12 ∥ the chain P13 → P14 → P15 → P16 → P17 | P12 is frontend only; the chain is mostly Rust |

**Phases that must run one after another:**
- P9, P10 and P11 all touch `provider.tsx`, `eng/service.rs` and the startup code.
- P13 to P17 all touch `tauri/lib.rs` and/or `eng/service.rs`.
- P18 needs both branches.

For the frontend audit's batches, see 4.3.

### 4.2 Phases

#### P1. Route global commands to the live engine (hotfix)

| | |
|---|---|
| **Goal** | Fix the engine side of D1–D3 now. `connect_sources`, `connect`, `disconnect`, `refresh_source_fdsn`, `set_ntp_server` and `monitor_command` (except replay) go to `hub.live`, whichever window sends them. Add `ShellHub::live()`. `subscribe_channels` / `unsubscribe_channels` stay window-scoped |
| **Files** | `tauri/lib.rs` only (the handlers at `3200-3286`, `2450-2457`, and ShellHub) |
| **Tests** | In `tauri/lib.rs` tests, next to `shell_hub_isolates_live_and_file_windows` (`4691`): `file_windows_send_source_monitor_and_ntp_commands_to_the_live_shell`. Build a hub with one manual shell; send each command with a `manual-1` label; check through `Inspect` / notices that the live engine changed and the manual engine did not |
| **Verify** | `cargo test -p quakeneko-desktop shell_hub`; clippy |
| **Parallel** | P2, P3, P4 |

#### P2. Rust `sources` module

| | |
|---|---|
| **Goal** | R1: a pure refactor, plus Rust ports of the TS rules. `DataSourceConfig` gains `auto_connect` (`#[serde(default = "default_true")]`). `SourceConfig` stays as a deprecated wrapper until P21, so `tauri/` does not change |
| **Files** | `eng/sources.rs` (new); `eng/service.rs` (remove the moved items, call the helpers); `eng/lib.rs` (re-exports) |
| **Tests** | Unit tests in `eng/sources.rs`, ported case by case from `fe/engine/sources.test.ts`: normalisation, the transport toggle, built-in adoption, id de-duplication, `history_sources`, `history_fallbacks`, `active_signature`, `fdsn_endpoints_in_priority`. A golden fixture `crates/qn-engine/tests/fixtures/sources/qn.sources.v1.json` (a real localStorage value) must deserialise and round-trip without losing `auto_connect` |
| **Verify** | `cargo test -p qn-engine`; clippy; fmt |
| **Parallel** | P1, P3, P4 |

#### P3. TS NSLC helpers

| | |
|---|---|
| **Goal** | F1. A pure refactor with identical behaviour. It absorbs FA H12 (`stationOf` = `stationKey`), and deletes `parseNslc`, which only tests use (FA section 4.1) |
| **Files** | `fe/engine/nslc.ts` (new) and `nslc.test.ts`. Call sites: `fe/state/workspace.ts`, `fe/engine/sources.ts`, `fe/engine/session.ts`, `fe/engine/client.ts`, `fe/event/format.ts`, `fe/shell/TopBar.tsx` (helpers only), `fe/shell/channels.ts`, `fe/map/overlay.ts`, `fe/shell/ServerStationsModal.tsx` |
| **Tests** | `nslc.test.ts`: round trips, a `--` location, upper-casing and `??` exactly as `liveChannelKey` does today. Existing tests must still pass |
| **Verify** | `bun run lint && bun run typecheck && bun run test` |
| **Parallel** | P1, P2, P4 |

#### P4. `qn-store` core (not used yet)

| | |
|---|---|
| **Goal** | R7, the store part of 3.3. **Opening:** `Store::open(path)` / `in_memory()`; the WAL pragmas; `user_version` migrations from `migrations/*.sql` (0001: `meta`, `settings`, `cache_seedlink_streams`), with `VACUUM INTO` before migrating. **Connections:** one writer behind a mutex, plus a pool of 4 readers; `write(\|tx\|)` / `read(\|conn\|)`. **Changes:** `subscribe() -> Receiver<StoreChange>`, sent only after a commit; a `PRAGMA data_version` watcher. **Failure modes:** read-only mode for a newer `user_version`; renaming a corrupt file. **Other:** `peek(path, section)`; the `SectionCodec` trait, a `JsonSection<T>` helper and `merge_by_key` |
| **Files** | `crates/qn-store/{Cargo.toml, src/lib.rs, src/store.rs, src/section.rs, src/migrate.rs, src/error.rs, migrations/0001_init.sql, tests/store.rs}` (new). The workspace picks it up through `members = ["crates/*", …]` (`Cargo.toml:3`) |
| **Tests** | Reopening keeps the data. `journal_mode` is `wal`. A migration runs once and leaves one `.bak`. A newer `user_version` opens read-only and refuses writes. A corrupt file is renamed and a fresh DB opens. `revision` grows by one per write. A rolled-back write sends no `StoreChange`. A write through a second connection is seen through `data_version`. Unknown JSON fields survive a write. `peek` on a missing file gives `None`. `merge_by_key` keeps local-only keys and lets the incoming side win |
| **Verify** | `cargo test -p qn-store`; clippy; fmt |
| **Parallel** | P1, P2, P3 |

#### P5. `qn-store` archive container

| | |
|---|---|
| **Goal** | The container of docs/SETTINGS_FORMAT.md, generic over codecs: `export(store, codecs, sections, opts) -> Vec<u8>`; `read_archive(bytes) -> Result<Archive, Vec<Problem>>` (gzip or plain JSON, limits, `format`, `version`); `preview(store, codecs, &Archive)`; `apply(store, codecs, &Archive, plan)` in one transaction; `redact_userinfo(url)`; `archive_file_name(epoch, tz)` |
| **Files** | `crates/qn-store/src/archive.rs`, `tests/archive.rs`, `tests/fixtures/{README.md, sources-only-v1.json.gz, broken-*}` (new) |
| **Tests** | One case per file-level error code (format, section 8). Plain JSON is accepted. `too_large` stops reading. An unknown section gives a warning. A `newer_schema` section is disabled while the others stay importable. A failing codec rolls back the whole apply. Export, then import with overwrite, leaves the store unchanged (with test codecs). Userinfo redaction. The file name |
| **Verify** | `cargo test -p qn-store archive` |
| **Depends** | P4 (the trait) |
| **Parallel** | P2, P3, P6–P18 |

#### P6. `ConfigStore` sections (Rust, not wired yet)

| | |
|---|---|
| **Goal** | R2. `eng/config.rs` holds typed structs and codecs for every section of docs/SETTINGS_FORMAT.md section 4 except `responses`. `ConfigStore` over the store: `view()`, `apply(ConfigCommand)`, `import_legacy`, `record_applied`, `pin` / `unpin`, `subscribe()`. Also `config::codecs()` |
| **Files** | `crates/qn-engine/Cargo.toml` (adds `qn-store`); `eng/config.rs` (new); `eng/lib.rs`; `crates/qn-engine/tests/config.rs` (new); `crates/qn-engine/tests/fixtures/settings/{README.md, defaults-v1.json, settings-v1-all.json.gz, legacy/*.json}` (new). The legacy fixtures are real localStorage values for every legacy key, including `qn.monitor.v1`–`v4` |
| **Tests** | Every rule of format section 4 as a table-driven case. The merge rules for `sources`, `subscriptions`, `channel_prefs` and `keybindings`. Built-ins survive an overwrite. `source_remove` refuses built-ins and prunes `stations.history_selection`. `needs_apply` flips on an edit and clears after `record_applied`. The first `import_legacy` of a section wins. `set` refuses the sections that have their own writers. `defaults-v1.json` equals the `Default` impls. `limits.monitor` equals `MonitorSettings::validate`. The `settings-v1-all` fixture round-trips |
| **Verify** | `cargo test -p qn-engine config` |
| **Depends** | P2, P4 |
| **Parallel** | P3, P5 |

#### P7. Wire the shared singletons: store, `config` notice, `config_command`, shared clock

| | |
|---|---|
| **Goal** | **Shared state.** `SharedState` (`eng/shared.rs`) is built once in setup. It holds the store at `<app_data_dir>/quakeneko.db` (in memory in the check modes and the bridge), `ConfigStore`, and **one NetClock**, spawned with `time.ntp_server` or the default. Manual Shells use the shared clock (fixes D14 and the display part of D3). Add `EngineConfig.shared`. **Notice.** The `qn-shared` forwarder publishes `config` into every Shell, retained. **Command.** `config_command` with `get`, `import_legacy`, `set`, `channel_prefs_set` and `clear_caches`; the source commands come in P9. It is implemented once in `tauri/commands.rs` (R4). **TS.** `SectionName`, `ConfigView`, `ConfigCommand`, the `config` notice, and `EngineClient.config()` in Tauri, Mock (in memory, echoes notices) and Bridge. **No UI reads it yet** |
| **Files** | `eng/shared.rs` (new); `eng/service.rs` (the `EngineConfig` field only); `eng/lib.rs`; `tauri/lib.rs`; `tauri/commands.rs` (new); `tauri/bridge.rs`; `fe/engine/client.ts`; `fe/engine/bridge.ts` |
| **Tests** | lib.rs: `store_opens_in_app_data_dir_and_check_modes_use_memory`, `config_notice_reaches_live_and_file_windows`, `late_subscriber_gets_the_config`, `manual_shell_reports_the_shared_ntp_server` (use the local `NtpProbe`, `tauri/lib.rs:3755`), `set_workspace_only_from_main`. Bridge (`--features bridge`): a `config_command` round trip. `fe/engine/client.test.ts`: MockEngine `config()` echo and revision |
| **Verify** | `cargo test -p quakeneko-desktop`, also with `--features bridge`; `bun run test` |
| **Depends** | P1, P3, P6 |

#### P8a. Frontend notice hub, config mirror, import machinery, frame store split

| | |
|---|---|
| **Goal** | `fe/state/hub.ts` makes the single `subscribeEvents` call and feeds `SessionStore` through it. Also: `fe/state/config.ts` (the mirror with per-section sharing, hooks and actions); `fe/state/legacy/index.ts` (the glob loader; no section files yet, so nothing is imported); `fe/state/sections.ts` (F5). The mirror writes the boot cache `qn.boot.v1`, but nothing reads it yet. `FrameStore` moves verbatim from `provider.tsx:100-199` to `fe/state/frames.ts`. The analysis window attaches to the hub |
| **Files** | `fe/state/hub.ts`, `config.ts`, `legacy/index.ts`, `sections.ts`, `frames.ts` (new, with tests); `fe/state/provider.tsx`; `fe/shell/AnalysisWindow.tsx` |
| **Tests** | `hub.test.ts`: one subscription per webview, fan-out, a late listener gets the latest retained values. `config.test.ts`: a lower revision is ignored, unchanged sections keep their identity, `useSourceRows` joins by id, the boot cache is written. `legacy.test.ts`: the loader with fake section modules. `sections.test.ts`: round trips of the case conversion. The existing provider and frame tests pass unchanged |
| **Verify** | bun lint, typecheck, test; `QN_BROWSER=webkit bunx playwright test e2e/shell.spec.ts e2e/workspace.spec.ts e2e/real-frames.spec.ts` |
| **Depends** | P7 |

#### P8b. Notice-to-React efficiency (absorbs the frontend audit's R5-A and R4)

| | |
|---|---|
| **Goal** | The output stays identical; only the work changes. **FA R5-A:** `state/page.ts:54-56` builds a whole new event view on every notice. Add `shareEqual` structural sharing, and a `jobProgress` slice read by `JobBar.tsx:36` and `WaveStage.tsx:1176`. **FA R4:** `App.tsx:29-30` and `38` subscribe to the whole event. Move `useEventLoad` / `useAutoLocate` and the manual effects into an `EventEffects` component, use a boolean selector, and memo the top-level children |
| **Files** | `fe/state/page.ts`, `fe/state/page.test.ts`, `fe/App.tsx`, `fe/shell/JobBar.tsx`, one line of `fe/wave/WaveStage.tsx` (after FA-WS1) |
| **Tests** | `page.test.ts`: the event's identity is kept when only `progress` changes, and changes when any field that is read changes. e2e: `event`, `catalog`, `workspace`, `picks`, `monitor`, `job`, and `map`, including the audit's case "a progress-only view calls `setData` 0 times" |
| **Verify** | bun all; the e2e specs above |
| **Depends** | P8a |
| **Parallel** | P9, P10, P11. Must land before P18 |

#### P9. Sources owned by the engine

| | |
|---|---|
| **Goal** | The `sources` legacy section, and source startup run by the engine: after the section is imported or the 15 s timeout, connect `startup_sources`, then `record_applied`. Live Actor commands `ApplySources`, `ConnectSource{id}`, `DisconnectSource{id}` (which keeps a `disconnected` status entry). The source commands in `config_command`. SourcesSettings and SourceControl read `useSourceRows()` and send commands; the edit dialog stays a draft. Remove `connectSourcesOnce` and the source part of the startup block from `provider.tsx`. Delete `readSources`, `writeSources`, `startupSourcesOf`, `activeSourcesSignature`, `ensureBuiltinSources`, `isDefaultSingleTaiwan` and the `DEFAULT_*` constants from `sources.ts`; keep the types, presets, `protocolLabel` and the draft helpers. Delete the unreachable built-in checks in SourcesSettings (`~851`, `~939`; FA section 4.1). **Fixes** D1 (UI), D4, D5, D6, and D7 for sources |
| **Files** | `eng/config.rs`; `eng/service.rs`; `tauri/lib.rs` (startup trigger, timeout); `tauri/commands.rs`; `fe/shell/SourcesSettings.tsx`; `fe/shell/TopBar.tsx` (SourceControl only); `fe/engine/sources.ts`; `fe/state/provider.tsx`; `fe/state/legacy/sources.section.ts` (new); `fe/engine/client.ts` (MockEngine) |
| **Tests** | `crates/qn-engine/tests/engine.rs`: `startup_connects_auto_connect_sources_from_config`, `startup_runs_once_per_engine` (a second page subscribe sends nothing), `disconnect_one_keeps_config_and_status_entry`, `apply_connects_enabled_and_clears_needs_apply`. Frontend: the SourcesSettings draft logic. e2e: `shell.spec.ts` (source control), `settings.spec.ts` (sources section), `history.spec.ts` (still seeds `qn.sources.v1`, which is now imported) |
| **Verify** | `cargo test -p qn-engine engine`, `cargo test -p quakeneko-desktop`; bun all; `QN_BROWSER=webkit bunx playwright test e2e/shell.spec.ts e2e/settings.spec.ts e2e/history.spec.ts` |
| **Depends** | P8a; FA-T1 first (4.3) |

#### P10. Subscriptions owned by the engine

| | |
|---|---|
| **Goal** | The `subscriptions` section; the legacy inference from rows moves into its section file. The live Actor starts `extra_subscribed` from `pinned`. `subscribe` pins the channel and removes it from `unpinned`; `unsubscribe` unpins it and adds it to `unpinned`. Discovery and `connect_sources` skip `unpinned` streams. Manual Actors never touch the config. Remove `add/removeSavedSubscriptions` and `inferSubscriptionsFromRows` from the UI. In manual windows, hide the server subscribe UI and keep "remove" as a dataset edit. **Fixes** D8, D9, D10, and D7 for subscriptions |
| **Files** | `eng/service.rs` (`subscribe`, `unsubscribe`, `on_discover_seedlink_host`, the startup step); `eng/config.rs`; `fe/shell/ChannelsTab.tsx`; `fe/shell/StationMenu.tsx`; `fe/shell/ServerStationsModal.tsx`; `fe/engine/sources.ts`; `fe/state/provider.tsx`; `fe/state/legacy/subscriptions.section.ts` (new) |
| **Tests** | `engine.rs` with the mock SeedLink: `unsubscribed_discovered_stream_stays_off_after_reconnect`, `pins_survive_restart`, `manual_engine_unsubscribe_leaves_config`. e2e: `channels.spec.ts` |
| **Verify** | `cargo test -p qn-engine`; bun all; `QN_BROWSER=webkit bunx playwright test e2e/channels.spec.ts e2e/map.spec.ts` |
| **Depends** | P9. Not at the same time as FA-L1 or the FA selector-map batch (4.3) |

#### P11. Monitor settings and time owned by the engine

| | |
|---|---|
| **Goal** | The `monitor` and `time` sections. The hub validates `monitor_configure` (R6), stores it, then forwards it. The engine runs monitor startup itself (configure, plus start when `autostart` is set), after the import or the timeout. The clock host comes from `time` at spawn; `set{time}` changes it. `MonitorState` in the provider reads `useSection("monitor")`; `setSettings` only sends the command. The NtpServer form shows `time.ntp_server` (configured) and `stats.ntp` (in use). Delete `fe/engine/ntp.ts`, `startMonitorOnce`, `startupCommands`, and the storage functions in `monitor/settings.ts`, which keeps its validators, now fed by `config.limits`. **Fixes** D2, D3, D15, D16, and D7 for the monitor and NTP |
| **Files** | `tauri/lib.rs`; `tauri/commands.rs`; `eng/service.rs` (the monitor startup step); `fe/state/provider.tsx`; `fe/monitor/settings.ts`; `fe/shell/MonitorSettings.tsx`; `fe/shell/MonitorAlerts.tsx`; `fe/shell/Modals.tsx` (NtpServer); `fe/engine/ntp.ts` (deleted); `fe/state/legacy/monitor.section.ts`, `time.section.ts` (new) |
| **Tests** | lib.rs: `monitor_configure_from_any_window_persists_only_valid_settings`, `set_time_from_a_file_window_changes_the_shared_clock`. `tests/monitor.rs`: `autostart_from_config`. `fe/monitor/settings.test.ts` with injected limits. e2e: `monitor.spec.ts` (the startup command expectations move from the page to the engine; it still seeds `qn.monitor.v4`), `settings.spec.ts` (NTP) |
| **Verify** | `cargo test -p qn-engine monitor`, `cargo test -p quakeneko-desktop`; bun all; `QN_BROWSER=webkit bunx playwright test e2e/monitor.spec.ts e2e/settings.spec.ts` |
| **Depends** | P10 |

#### P12. Locate, display and per-channel prefs owned by the engine (frontend only)

| | |
|---|---|
| **Goal** | The `locate`, `display` and `channel_prefs` sections. Remove `method`, `model`, `stationTerms`, `pickDisplay`, `spectroPalette`, `spectroDb`, `spectroWindowS`, `rowHeightPx`, `startupSpanS`, `channelSpectroDb` and `channelSpectroWindowS` from `Prefs` / `Persisted` (`fe/state/workspace.ts:125-149`, `1324-1336`). Readers use `useSection`; writers send `set` / `channel_prefs_set`. Helicorder and manual windows now see the real prefs. LocateSection's whole-`prefs` selector (FA R16, `LocateSection.tsx:356`) becomes `useSection("locate")`. **Fixes** D22, D23 (needs C6) |
| **Files** | `fe/state/workspace.ts`; `fe/state/provider.tsx` (stop copying prefs into the helicorder and manual stores); `fe/wave/SpectroDbControl.tsx`; `fe/wave/HelicorderStage.tsx`; `fe/panes/WavePane.tsx`; `fe/wave/WaveCanvas.tsx` (only if its props change); `fe/event/LocateSection.tsx`; `fe/event/useAutoLocate.ts`; `fe/event/PicksSection.tsx`; `fe/wave/WaveToolbar.tsx`; `fe/shell/Modals.tsx` (palette, LiveSpectroDbEditor); `fe/state/legacy/{locate,display,channel_prefs}.section.ts` (new). No Rust change |
| **Tests** | `workspace.test.ts` (the fields are gone, and old payloads still load); a hooks test; e2e `spectro.spec.ts`, `helicorder.spec.ts`, `event.spec.ts` (locate prefs), `workspace.spec.ts`, `wave-rows.spec.ts` (row height) |
| **Verify** | bun all; `QN_BROWSER=webkit bunx playwright test e2e/spectro.spec.ts e2e/helicorder.spec.ts e2e/event.spec.ts e2e/workspace.spec.ts e2e/wave-rows.spec.ts` |
| **Depends** | P11 |
| **Parallel** | P13–P17 |

#### P13. History owned by the engine (the `stations` section)

| | |
|---|---|
| **Goal** | The `stations` section. HistoryQueryBar reads `history_sources` and `useSection("stations")`, and sends `set{stations}`. `fetch_history` and `probe_history_region` take source ids; the engine resolves endpoints, filters and fallbacks with `sources::history_*`. Remove the unused `listHistoryStations` and `queryGlobalStationsInBounds` from `EngineClient` (FA section 4.1); their Rust commands go in P21. **Fixes** D11, D12, D13 (needs C1, C2) |
| **Files** | `fe/shell/TopBar.tsx` (HistoryQueryBar); `fe/shell/HistoryStationMap.tsx`; `fe/engine/client.ts`, `fe/engine/bridge.ts`; `tauri/lib.rs`, `tauri/commands.rs`, `tauri/bridge.rs`; `eng/service.rs`; `fe/state/legacy/stations.section.ts` (new) |
| **Tests** | Rust: `history_targets_resolve_from_config`, `fallbacks_skip_the_target_source`, `removed_source_prunes_selection`. e2e: `history.spec.ts` (keep seeding the legacy keys: the manual-mode harness imports them), including FA-T1's "at most 2 probes per second" case |
| **Verify** | `cargo test -p qn-engine`, `cargo test -p quakeneko-desktop --features bridge`; bun all; `QN_BROWSER=webkit bunx playwright test e2e/history.spec.ts` |
| **Depends** | P11; FA-T1 first |
| **Parallel** | P12 |

#### P14. Station registry singleton

| | |
|---|---|
| **Goal** | R3. Every engine reads and writes `SharedState.stations`. `ApplyGlobalCatalog` goes to every Shell. The `fallback_stations` parameters and `stations_snapshot` go away. `analyze_channel` takes its endpoints from the config (`fdsn_endpoints_in_priority`) for any window. The live `catalog` notice is mirrored to file Shells. **Fixes** D17, D19, D20, D21 |
| **Files** | `eng/stations.rs` (new); `eng/service.rs`; `eng/shared.rs`; `tauri/lib.rs` |
| **Tests** | `engine.rs`: `manual_engine_sees_coordinates_learned_by_live_engine`, `global_catalog_ready_rebuilds_every_engine`. lib.rs: `analyze_from_manual_window_uses_configured_fdsn` (mock FDSN) |
| **Verify** | `cargo test -p qn-engine`, `cargo test -p quakeneko-desktop`; `QN_BROWSER=webkit bunx playwright test e2e/history.spec.ts e2e/map.spec.ts` |
| **Depends** | P13 |
| **Parallel** | P12 |

#### P15. Responses move into the store; `responses` notice

| | |
|---|---|
| **Goal** | **Schema.** Migration `0002_responses.sql` adds `response_epochs` with `origin`. **Store.** `ResponseStore` becomes a typed view over `qn-store`: writes go through `Store::write`, lookups through the reader pool. It keeps the existing free functions. **Migration.** A one-time migration from `<app_data_dir>/responses.db` through `ATTACH` (3.4), which replaces `tauri/lib.rs:3523-3544`. **FDSN.** The FDSN cache path writes `origin = 'fdsn'`. **Codec.** The `responses` codec (R8). **Fan-out.** `StoreChange` on the table → `ShellHub::responses_changed` → `RefreshResponses` to every engine, plus `N:responses`. **UI.** ResponsesSettings and AnalysisWindow read `useResponsesSummary()`. **Fixes** D18; ends D27 for good |
| **Files** | `crates/qn-store/migrations/0002_responses.sql` (new); `eng/responses.rs`; `eng/service.rs` (FDSN path, `origin`); `tauri/lib.rs`; `tauri/bridge.rs`; `fe/engine/client.ts` (notice type, MockEngine); `fe/state/config.ts`; `fe/shell/ResponsesSettings.tsx`; `fe/shell/AnalysisWindow.tsx` |
| **Tests** | **Migration.** Make a `responses.db` in a temp dir, insert rows with `wal_autocheckpoint = 0`, copy the db, `-wal` and `-shm` while the connection is open, then migrate: every row is present, `origin` is classified, and the old files are renamed together. **Store.** The existing `responses.rs` tests pass against the store. The revision grows on import, delete and clear. **Codec.** Merge and overwrite follow the `origin` rule. **Fan-out.** lib.rs `responses_notice_reaches_every_window`. **e2e.** `settings.spec.ts` (responses) |
| **Verify** | `cargo test -p qn-store`, `cargo test -p qn-engine responses`, `cargo test -p quakeneko-desktop`; bun all; `QN_BROWSER=webkit bunx playwright test e2e/settings.spec.ts` |
| **Depends** | P14 |
| **Parallel** | P12 |

#### P16. One tt3d table registry

| | |
|---|---|
| **Goal** | `SharedState.tables`. `ensure_tables_registry` / `auto_queue_tables` / `build_tables` use the shared registry; a station is queued once per process. **Fixes** D24 |
| **Files** | `eng/service.rs`; `eng/shared.rs` |
| **Tests** | `engine.rs`: `two_engines_queue_a_station_table_once` (`auto_build_tables3d` on, a tiny grid) |
| **Verify** | `cargo test -p qn-engine` |
| **Depends** | P15 |
| **Parallel** | P12 |

#### P17. Shell files and the INFO STREAMS cache move into the store

| | |
|---|---|
| **Goal** | **Window geometry.** `tauri/window_state.rs` reads and writes section `window` through the store, with a one-time migration from `window-state.json`. **Hardware acceleration.** `tauri/gpu.rs` reads `general.hardware_acceleration` with `qn_store::peek` before launch, and the toggle writes through `ConfigStore`; one-time migration from `app-prefs.json`. **Run in background.** `BackgroundState` (`tauri/lib.rs:3467`) starts from `general.run_in_background` and follows `set{general}`. **INFO STREAMS.** The cache moves to `cache_seedlink_streams` (`eng/service.rs:3566-3640`, `3745`) |
| **Files** | `tauri/window_state.rs`; `tauri/gpu.rs`; `tauri/lib.rs` (setup); `eng/service.rs` (the seedlink cache functions); `eng/config.rs` (only if the `window` / `general` codecs need hooks) |
| **Tests** | A `window_state` round trip through an in-memory store; migration from a `window-state.json` fixture; `gpu` peek from a temp DB, where a missing DB gives the default; migration from an `app-prefs.json` fixture; the existing seedlink cache tests (TTL, the ≤ 500-stream rule, stale fallback) ported to the table |
| **Verify** | `cargo test -p quakeneko-desktop`, `cargo test -p qn-engine` |
| **Depends** | P16 |
| **Parallel** | P12 |

#### P18. General, keybindings, map and workspace owned by the store (frontend)

| | |
|---|---|
| **Goal** | The `general`, `keybindings`, `map` and `workspace` sections. **Providers.** The theme, timezone and i18n providers and `keybindings.ts` read `useSection` and write with `set`; their `storage` listeners go. **Main window.** It loads `workspace` with `get{include: ["workspace"]}`, starts from `qn.boot.v1` for the first paint, and persists with `set{workspace}`, debounced by 1 s. **Settings.** The hardware-acceleration and run-in-background toggles write `general`. **App.** `App.tsx` stops pushing `runInBackground` to Rust (`fe/App.tsx:85-89`). **Cleanup.** Drop the dead `top` slice (`workspace.ts:31`, `210`, `211`, dead once FA-D1 deletes TopPane) and the dead `theme-provider.tsx:75` props (FA sections 4.1 and 4.5). **Fixes** X1–X3 and the rest of D28 |
| **Files** | `fe/components/theme-provider.tsx`; `fe/components/timezone-provider.tsx`; `fe/i18n/index.ts`; `fe/state/keybindings.ts`; `fe/state/workspace.ts`; `fe/state/provider.tsx`; `fe/map/MapStage.tsx` (map toggles, hardware acceleration); `fe/shell/Modals.tsx` (general toggles); `fe/App.tsx`; `fe/state/legacy/{general,keybindings,map,workspace}.section.ts` (new) |
| **Tests** | Two mirrors in one test: a `set{general}` from one changes the theme and locale seen by the other. The boot cache is used for the first paint and replaced by the engine's view. The workspace debounce. Old `qn.workspace.v2` payloads import. e2e: `workspace.spec.ts`, `settings.spec.ts`, `shell.spec.ts` (keybindings, side widths), `map.spec.ts` |
| **Verify** | bun all; `QN_BROWSER=webkit bunx playwright test e2e/workspace.spec.ts e2e/settings.spec.ts e2e/shell.spec.ts e2e/map.spec.ts` |
| **Depends** | P8b, P12, P17. Not at the same time as FA-M1, FA-X1 or FA-X2 |

#### P19. `backup_command`

| | |
|---|---|
| **Goal** | The engine and shell side of 3.5: `inventory`, `export`, `preview`, `apply` and `discard` over `config::codecs()` plus the `responses` codec, using the P5 container. `rfd` dialogs when `path` is null. The preview token cache in the hub. TS types in TauriEngine, MockEngine (in-memory archives) and BridgeEngine |
| **Files** | `tauri/commands.rs`; `tauri/lib.rs` (registration, dialogs, `spawn_blocking`); `tauri/bridge.rs` (`path` required); `eng/config.rs` (the codec registry including `responses`); `fe/engine/client.ts`; `fe/engine/bridge.ts` |
| **Tests** | lib.rs: `backup_export_preview_apply_round_trip` (temp dir, in-memory store, every section, with the fixture `settings-v1-all.json.gz`); `apply_from_a_file_window_updates_every_window`; `apply_is_atomic_when_one_section_fails`; `export_redacts_url_userinfo`. Bridge (`--features bridge`): the same round trip. `client.test.ts`: the MockEngine backup flow |
| **Verify** | `cargo test -p quakeneko-desktop`, also with `--features bridge`; `bun run test` |
| **Depends** | P5, P18 |

#### P20. Backup UI (Settings → Backup)

| | |
|---|---|
| **Goal** | A new Settings tab, "Backup". **Export:** a list from `inventory`, with a checkbox, a name, a summary and the size per section. The default ticks follow `default_export`. A sub-option under `responses` reads "include downloaded responses". "Export…" opens the save dialog; a toast shows the path and any redactions. **Import:** "Import…" opens the file dialog, then a preview: the file header (`app_version`, `created`), and per section a checkbox, the summary, diff chips (+added, ~changed, −removed, or the changed fields) and a mode selector (only the allowed modes). Problems are shown inline, and disabled rows say why. "Apply (n)" runs `apply`; "Cancel" runs `discard`. A toast shows the counts, and says when a restart is needed. No timer-driven progress |
| **Files** | `fe/shell/BackupSettings.tsx` (new); `fe/shell/Modals.tsx` (`SETTINGS_TABS` and the section); `fe/i18n/locales/{en,ja,zh-CN,zh-TW}.json`; `e2e/backup.spec.ts` (new, MockEngine) |
| **Tests** | e2e: an export with the default ticks sends the expected sections. A preview with a seeded archive shows the diff counts. Unticking a section leaves it out of `plan`. A `newer_schema` row is disabled. After apply, a second window's settings change (two pages on one mock) |
| **Verify** | bun all; `QN_BROWSER=webkit bunx playwright test e2e/backup.spec.ts e2e/settings.spec.ts` |
| **Depends** | P19. Not at the same time as FA-S1 |

#### P21. Cleanup, guards, docs

| | |
|---|---|
| **Goal** | **Old APIs.** Remove `connectSources`, `connect`, `disconnect`, `refreshSourceFdsn` and `setNtpServer` from `EngineClient`, its three implementations, the Tauri handlers and the bridge. Remove `EngineCommand::Connect` and `SourceConfig`; headless modes use `builtin_sources()`. **Frontend audit.** Remove the rest of FA-C1: `openResponsesDir`, `openFileWindow`, `openHistoryWindow`, `progressView`, `DrawReport`, the client part of H6, and the Rust commands of the methods P13 removed. **Legacy data.** The page deletes each legacy key once its section is imported (C7). Delete the leftovers: `<app_cache_dir>/seedlink_streams/`, `<app_cache_dir>/responses.db-wal` / `-shm` / `responses/` (D27), and, one release later, `*.migrated`. Optionally prune old `assets-<version>` directories. **Guard and docs.** Add the guard test. Update docs/DESIGN.md ("Frontend state", the "Auto monitor" contract) and docs/ARCHITECTURE.md. Delete `fe/state/legacy/` in the release after this one |
| **Files** | `fe/engine/client.ts`, `fe/engine/bridge.ts`, `fe/engine/sources.ts`; `tauri/lib.rs`, `tauri/bridge.rs`; `eng/service.rs`, `eng/sources.rs`; `fe/state/legacy/index.ts`; `fe/state/storage.test.ts` (new); docs |
| **Tests** | `fe/state/storage.test.ts`, modelled on `fe/engine/clock.test.ts`: every `localStorage` use must be on the allowlist (`qn.boot.v1`, plus `fe/state/legacy/` until it is deleted). The file-deletion steps are tested in a temp dir |
| **Verify** | everything: `cargo fmt --check && cargo clippy --workspace --all-targets && cargo test --workspace`; bun all; `QN_BROWSER=webkit bunx playwright test` (full run, about a minute) |
| **Depends** | all |

### 4.3 Overlap with the frontend audit

The frontend audit (`/private/tmp/claude-501/s/850717851222/scratchpad/cleanup/frontend.md`)
plans batches in files that these phases also own. Its batch names are prefixed `FA-` here,
because the audit also has a batch called "P1".

**Items absorbed by this plan:**

| Audit item | What | Absorbed by |
|---|---|---|
| R5-A (FA-A2) | `state/page.ts:54-56` rebuilds the whole event view on every notice | **P8b** (`shareEqual`, the `jobProgress` slice). The `WaveStage.tsx:1176` line waits for FA-WS1 |
| R4 (FA-A1) | `App.tsx:29-30`, `38` subscribe to the whole event | **P8b** (`EventEffects`, a boolean selector, memo children) |
| §1.3 + R3 (FA-A3) | The helicorder frame merge (`provider.tsx:189`); deferring frame notices while hidden | Enabled by **P8a**, which moves `FrameStore` to `fe/state/frames.ts`. FA-A3 then edits only `frames.ts` and its test, and may run in parallel with any phase after P8a |
| H12 (part of FA-C1) | `stationOf` (`client.ts:2632`) = `stationKey` (`event/format.ts:127`) | **P3** |
| `parseNslc`, used only by tests | `event/format.ts:55` | **P3** deletes it with its test |
| Unused `listHistoryStations`, `queryGlobalStationsInBounds` | `client.ts` and its three implementations | **P13** (TS); their Rust commands in **P21** |
| The rest of FA-C1 | `openResponsesDir`, `openFileWindow`, `openHistoryWindow`, `progressView`, `DrawReport`, the client part of H6 | **P21** |
| Unreachable built-in checks | `SourcesSettings.tsx:~851`, `~939` | **P9** |
| The dead `top` slice | `workspace.ts:31`, `210`, `211`, after FA-D1 deletes TopPane | **P18**. It is not in the `workspace` section of docs/SETTINGS_FORMAT.md |
| Dead `ThemeProvider` props | `theme-provider.tsx:75` | **P18** |
| LocateSection's whole-`prefs` selector (R16) | `LocateSection.tsx:356` | **P12**. FA-SEL1 skips that file |

**File conflicts.** These pairs must not run at the same time:

| Audit batch | Shared files | Rule |
|---|---|---|
| FA-T1 (the history probe loop, a correctness bug) | `TopBar.tsx` | **FA-T1 first.** P9 (SourceControl) and P13 (HistoryQueryBar) come after it and keep its e2e |
| FA-L1 | `ChannelsTab.tsx` | not at the same time as P10 |
| FA-M1 | `MapStage.tsx` | not at the same time as P18 |
| FA "P1" (selector maps) | `HistoryStationMap.tsx`, `ServerStationsModal.tsx` | not at the same time as P10 or P13 |
| FA-S1 | `Modals.tsx` | not at the same time as P11, P12, P18 or P20 |
| FA-X1 (H1 `useResolvedTheme`) | `theme-provider.tsx`, `AnalysisWindow.tsx` | not at the same time as P8a, P15 or P18 |
| FA-X2 (H3 zone label) | `timezone-provider.tsx` | not at the same time as P18 |
| FA-AN1, FA-X3, FA-X4 | `AnalysisWindow.tsx`, `ResponsesSettings.tsx` | not at the same time as P8a or P15 |
| FA-F1 (one line in `workspace.ts:453`) | `workspace.ts` | not at the same time as P3, P12 or P18 |
| Splitting `TopBar.tsx` and `Modals.tsx` (FA section 4.4) | | Before P9, or after P13 (TopBar) and P20 (Modals). Never interleaved |
