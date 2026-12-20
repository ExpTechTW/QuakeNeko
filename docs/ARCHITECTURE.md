# QuakeNeko desktop: Tauri + Rust core + React

Audience: anyone implementing or reviewing QuakeNeko. This replaced the egui app
(`crates/quakeneko`, `crates/qn-waveview`, `crates/qn-map`), which has been removed.

## The rule

**The frontend only displays.** All data, time, signal processing, picking inference,
location and magnitude logic lives in Rust. React sends intents and viewport geometry;
Rust returns render-ready data. TypeScript never decides what data exists, what is
missing, or what time it is.

## Layout

```
crates/qn-core, qn-mseed, qn-net, qn-dsp, qn-magnitude,
       qn-velocity, qn-locate, qn-picker, qn-pipeline     existing, tested; reuse as they are
crates/qn-store/         the settings store: one SQLite database, sections, archives
crates/qn-engine/        NEW: the app core. No GUI or Tauri dependency.
apps/desktop/            Vite + React + TypeScript + Tailwind + shadcn, built with Bun
apps/desktop/src-tauri/  thin Tauri 2 shell: commands and event forwarding, no logic
```

## Data: one store per channel

The egui app kept separate live and archive buffers. "What is missing" looked at both,
while drawing used one, so data could be held but never drawn, and nothing would fetch
it. `qn-engine` makes that impossible by construction:

- **One `ChannelStore` per NSLC.** Live packets, backfill and archive fetches all go into
  the same `TraceBuffer`. There is no second buffer.
- **A coverage ledger per channel** records intervals the buffer does not hold:
  `Requested { id }`, `Empty { checked_at }`, `Failed { retry_at }`.
  Held is derived from the buffer and never stored separately. It runs on across a clock
  tear (a seam under one sample interval, `qn_core::STITCH_TOLERANCE_SAMPLES`): only
  missing samples split it.
- **One invariant, tested directly:** an interval reported as held is exactly what the
  envelope query draws.
- **`Empty` expires.** The archive lags real time, so an empty answer for the last few
  minutes is rechecked soon. Older empties last for the session.
- **Eviction never touches a visible interval.** Non-visible data is evicted oldest-first
  against a global byte budget.
- **One fetch scheduler** is the only code that issues FDSN requests. Each tick it reads
  every visible `(channel, window)`, from all viewports and the helicorder, subtracts
  held and ledger intervals, and issues requests for the holes in 10-minute chunks with
  bounded concurrency. Failures back off and retry. Nothing is requested past now.
- The scheduler reports per-channel state for the visible window, and the frontend
  draws exactly that: held, loading, no data, failed.

## State: one owner per fact

Every setting has one owner, in Rust; windows only mirror it (docs/STATE.md section 3).

- **The store** (`crates/qn-store`): one SQLite database, `<app_data_dir>/quakeneko.db`,
  in WAL mode. Settings are one JSON document per section (docs/SETTINGS_FORMAT.md
  section 4); the instrument responses and the `INFO STREAMS` cache are tables in the same
  file. One writer, a pool of readers, and a change feed after every commit.
- **No backward compatibility**: builds before the store are not imported; settings start
  from defaults (decision of 2026-12-16).
- **`SharedState`** (`qn_engine::shared`): built once at startup and handed to every
  engine, live and manual. It holds the store, `ConfigStore` (typed, validated sections:
  the only settings writer), the response store, the station registry, the 3-D table
  registry, the live catalogue and the one NTP clock, which follows `time.ntp_server`.
- **The shell hub** (`src-tauri/src/hub.rs`): one live engine and one engine per file
  window. Settings, source, subscription and monitor commands from any window go to the
  live engine or to `ConfigStore`; event and viewport commands stay with the window's own
  engine. Each store change becomes a `config` (or `responses`) notice for every window.
- **The page** (`apps/desktop/src/state`): one notice hub per webview (the only
  `subscribeEvents` call), a config mirror read with `useSection`, and writes as
  `config_command`. `localStorage` keeps only the `qn.boot.v1` first-paint cache; a guard
  test enforces it.
- **Startup.** The live engine runs its startup steps from the store's values before it
  takes any command: it joins the `subscriptions` pins, connects `sources` and starts the
  `monitor`.
- **Backup** (`backup_command`, Settings → 備份): `inventory` lists the sections; `export`
  writes the chosen ones to a gzip JSON archive (docs/SETTINGS_FORMAT.md); `preview` reads
  an archive and returns per-section diffs under a token held in the hub (one at a time,
  10 min); `apply` imports the chosen sections in one transaction, validated again, and
  the change notices update every window; `discard` drops the token (a repeat is not an
  error). With no `path` the shell shows the native file dialog.

## Time

One `NetClock` (`qn_net::sntp`, server `time.exptech.com.tw`) is the only source of "now".
Every frame carries the engine's `now`. The live window ends exactly at `now`, each trace
stops where its data ends, and no window, tick or cursor readout goes past `now`. The
frontend may extrapolate from the last frame's `now` with `performance.now()` for smooth
scrolling only. A test fails on any other wall-clock use in `apps/desktop/src`.

## Rendering contract

Waveforms draw with WebGL2 from columns Rust computes:

- Envelope columns are binned on an **absolute time grid** (`k · dt`, with `dt` snapped to
  a fixed ladder), so scrolling shifts columns instead of rebinning them. This is what
  prevents flicker.
- Auto-scale holds: it grows at once and shrinks only after 5 s, eased.
- Frames are binary (`tauri::ipc::Channel` raw bytes): a versioned little-endian header
  plus column arrays. The format is documented in `qn-engine` and pinned by golden bytes
  on both the Rust and the TypeScript side.
- Rust pushes a frame for a viewport only when something changed. Between frames the
  frontend only changes a time-offset uniform.
- Time-axis ticks and labels are computed in Rust.
- Spectrogram: Rust sends a power grid; the frontend uploads it as a texture and applies
  the colormap in the shader. Spectra and particle motion are polylines from Rust.
- Picks and theoretical arrivals are drawn from data in the frame.

## Product requirements

These come from the user's review of the egui app. Each one needs a test.

- **Data:** real IRIS/EarthScope data only, no demo or synthetic source in the product.
  First launch auto-connects `rtserve.earthscope.org:18000`, discovers `TW.*..BH?` and
  `IU.TATO.00.BH?` via `INFO STREAMS`, with the known station list as fallback. Stations
  come from `service.earthscope.org`, the catalogue from USGS (Taiwan region, 7 days, M ≥ 3).
- **No modes (v2).** One current event, always; the wave pane is live or a fixed window
  and every event action works in both. Navigating never discards work; new event, open
  and catalogue load confirm when there are unsaved edits. Events save to and open from
  the event folder. See `docs/DESIGN.md`.
- **Zoom** is box zoom (left-drag, as in Swarm), the `−`/`+` buttons and keys, and the span
  presets, with a back history. The wheel never zooms, because it was too hard to
  control. A pan or zoom never ends past now.
- **Channel view types**, as in Swarm: wave / spectra / spectrogram / particle motion,
  per row, from the wave toolbar's `W S G O` control for the selected rows, the row menu,
  or the keys `W` `.` `G` `O` (also `,` `/` `;`). `S` stays pick-S. The spectrogram
  replaces the trace in its row, capped at each channel's Nyquist, auto dB range,
  frequency ticks, edge to edge.
- **Picking:** `P` and `S` keys at the pointer, one-shot `P`/`S` toolbar buttons, drag to
  move, polarity / weight / delete keys on the highlighted pick, undo/redo that also
  restores the origin. A pick edit keeps the location and marks it stale.
- **Event panel** is always available on the right, with numbered sections (pick and
  auto-pick, locate with model picker, magnitude) that only the user folds. Disabled
  buttons say what is missing.
- **Auto-pick** runs PhaseNet (ETHZ), then associates. Nothing associated means no
  picks and 「此時段未偵測到地震」. Unreliable locations are flagged. On an event with an
  origin, stations at least 1000 km away get the guided AIC onset picker round their AK135
  P (`qn_picker::guided`), as 加入全球測站's stations do, and the event is relocated;
  the stations still without a P are then picked once more round the new origin, and the
  event relocated once more when one reads a P.
- **Location:** 1-D and TW-PS-H14 3-D with background table builds and 1-D fallback.
- **Helicorder** in the top pane with channel picker, time scroll, filter and whole-span
  archive fetch. A click moves the wave pane there and the wave window is drawn on it.
- **Map:** one ExpTech map (MapLibre) in the top pane with Standard / Terrain / Streets
  as a single exclusive choice, following TREM-Lite and DPIP. Clicking a station toggles
  its rows; clicking a catalogue earthquake loads it.
- **UI rules:** a control lives in exactly one visible place, Settings has one entry
  point, exclusive states are one control backed by one enum, and only one modal is open
  at a time. A context menu may repeat a toolbar action for the thing under the pointer.
  Nothing clips or overlaps at 1280 px or wider. Undetermined values show 「—」.
- **Languages:** zh-TW, zh-CN, en, ja with identical key sets.

## Testing

- **Rust:** `qn-engine` is tested without a GUI, against the in-process mock SeedLink and
  FDSN servers and the recorded Taiwan fixtures. It must include the
  live-plus-older-history scenario that broke the egui app, and the real event of
  2026-11-08 13:50 UTC.
- **Frontend:** unit tests for frame decoding and stores. Playwright renders the UI
  against recorded frames, in both themes and at 1280 px and 1920 px, and asserts that
  nothing overlaps or clips. `QN_BROWSER=webkit` runs it in WebKit, the engine the
  desktop app uses, with hardware WebGL. Chromium is the default and is much slower.
- **Real data:** the desktop binary has three check modes. `QN_REALCHECK=<s>` reports
  the frames drawn from the live feed. `QN_EVENTCHECK=1` runs auto-pick, location and
  magnitudes on the 2026-11-08 event with the embedded model. `QN_RECORD=1` writes any
  missing frame fixture in `apps/desktop/e2e/fixtures/`.
