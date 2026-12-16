# QuakeNeko desktop: design (v2, Swarm-style workbench)

Audience: anyone implementing or reviewing the desktop UI in `apps/desktop/src`.
`docs/ARCHITECTURE.md` still applies: the frontend only displays and sends intents.

v1 split the app into a Monitor mode and an Analyze mode. That split caused most of the
problems found in review: work was discarded when leaving Analyze, zoom in Analyze only
stretched a frozen frame, the helicorder replaced the whole screen, and a pick edit wiped
the location. v2 has **no modes**. It follows USGS Swarm's model (data chooser,
helicorder, wave clipboard, map, event), docked into one window, and keeps Swarm's keys
wherever they do not clash.

## Principles

1. **No modes.** The wave pane is either following now (live) or showing a fixed window.
   Picking, auto-picking, locating and magnitudes work in either. Navigating never
   destroys work.
2. **One current event, many in the workspace.** The workspace holds every pick and any
   number of events (see *Workspace*). Exactly one event is current (possibly empty);
   the event panel edits it. Adding, opening or loading never discards anything; only
   removing an event or clearing the workspace does, and the page asks first when that
   loses unsaved edits.
3. **Links are visible.** When one pane drives another (helicorder click → wave window,
   map click → rows), the driven state is drawn in the driving pane (the wave window as
   a band on the helicorder, the rows as filled station dots on the map).
4. **Every action has a visible control.** Keys and context menus are accelerators. A
   context menu may repeat a toolbar action for the thing under the pointer; otherwise a
   control lives in one place.
5. **Nothing reorganises itself.** Sections, panes and selections change only when the
   user changes them. No auto-collapsing steps, no view switching after an action.
6. **Dense and quiet.** 12 px text, monospaced numbers, 1 px lines, no shadows except
   modals and menus, colour carries meaning only.
7. **State is always visible, and only true state.** A long task shows its stage and
   real progress and can be cancelled; no animation pretends to show progress it does
   not measure. A disabled control says why. Errors are shown where they happen, in
   `--danger`, not only in a tooltip or the Log.

## Tokens

CSS variables in `src/index.css` (unchanged from v1). Dark is the default.

| token | dark | light | use |
|---|---|---|---|
| `--background` | `#0a0c0e` | `#f6f7f8` | plot and app background |
| `--panel` | `#0f1215` | `#edeff1` | bars, panels |
| `--raised` | `#171b20` | `#e2e5e8` | hover, selected rows, menus |
| `--border` | `#252b31` | `#c9ced3` | every line, 1 px |
| `--foreground` | `#d6dde4` | `#1b2025` | primary text |
| `--muted-foreground` | `#7c8792` | `#5f6973` | labels |
| `--dim` | `#525c66` | `#8a939c` | ticks, disabled text |
| `--accent` | `#e5a23a` | `#b4730f` | active state, selection, the one primary action |
| `--accent-foreground` | `#0a0c0e` | `#ffffff` | text on accent |
| `--live` | `#3ecf7e` | `#1f9d57` | LED: connected, live, synced |
| `--danger` | `#f0564a` | `#cf3a2e` | failure, unsaved-and-about-to-be-lost |
| `--phase-p` | `#ff5b50` | `#d3362b` | P picks |
| `--phase-s` | `#35c9a1` | `#0f8f6d` | S picks |
| `--trace` | `#cfe2f3` | `#1b2a38` | waveform ink |

Type: UI `-apple-system, "PingFang TC", "Noto Sans TC", sans-serif` 12 px; numbers, times
and codes `ui-monospace, "SF Mono", Menlo, monospace` with tabular figures. Radius 3 px.
Sizes: top bar 36 px, pane toolbars 30 px, status bar 22 px, controls 22 px tall, list
rows 24 px, left panel 248 px, event panel 320 px. Motion 120 ms, none under
`prefers-reduced-motion`.

## Layout

```
┌──────────────────────────────────────────────────────────────────────────────┐
│ QuakeNeko │ ● EarthScope 已連線 ▾ │        │ ⌕ 跳到時間 (⌘G) │ ⌨ │ ⚙          │ top bar
├──────────────┬──────────────────────────────────────────────┬────────────────┤
│ 頻道 事件 紀錄²│ [連續記錄圖|地圖] pane toolbar            ⌃  │ 事件  ● 未儲存 ⋯│
│ ┌search────┐ │                                              │ 目錄參考 M4.6… │
│ ▾ TW  8 站   │   helicorder  or  map           (top pane)   │ ▾ 1 挑選  14   │
│  ▸ KMNB 金門 │                                              │   table        │
│  ▾ NACB 南澳 ├══════════════ splitter ══════════════════════┤   [自動挑選]    │
│    BH ZNE   │ ◀ ▶ − 2 分鐘 + ⟲ │● 即時│ W S G O │濾波│ P S │ │ ▾ 2 定位       │
│    HH ZNE   │ job bar (only while a job runs)              │   model, terms │
│              │ wave rows                     (wave pane)    │   [定位]        │
│              │                                              │ ▾ 3 規模       │
├──────────────┴──────────────────────────────────────────────┴────────────────┤
│ 03:43:28.120 NACB BHZ 1,234 · S−P 4.1 s ≈ 33 km │ M4.6 23.95N 121.60E 14.6 km B │ ⚠2 42/s 1.2 s 本地 UTC ●│
└──────────────────────────────────────────────────────────────────────────────┘
```

- The **left panel** and **event panel** collapse independently (chevron in their header;
  a collapsed panel is a 28 px strip with its icon). The **top pane** collapses with `⌃`
  in its toolbar; the splitter between top and wave pane is draggable (default: top 40%),
  and a double-click on the splitter toggles the top pane. All persisted.
- The **active pane** (wave or top) is the one last clicked or hovered with the pointer;
  pane-scoped keys go to it. Its toolbar's left edge shows a 2 px accent bar.

### Top bar

Wordmark; the **source control**: LED, source name and state text (`已連線`, `重新連線中…`,
`錯誤：<detail>` in `--danger`), click opens a menu with Connect/Disconnect and the link
detail. Then the **time field** (`⌘G`): type `2026-11-10 03:43`, `03:43:20`, `-10m`, or
`now`, Enter jumps the wave pane there (zone = display zone). Then the **monitor
control** (see *Auto monitor*). Then `⌨` (shortcut sheet,
also `?`) and `⚙` (Settings, also `⌘,`). No Monitor/Analyze, no view switch.

### Left panel: 頻道 · 事件 · 紀錄

- **頻道 (Channels).** Search field (matches `NET.STA`, station name, channel code). Tree:
  network (code, station count) → station row (mono code, muted name, a filled accent dot
  when any of its channels is a wave row) → one line per instrument: location+band label
  (`00 BH`, `HH`) followed by one toggle chip per component (`Z` `N` `E` `1` `2`), each
  chip's tooltip the full NSLC. A chip toggles that channel as a wave row. Station row:
  double-click adds the vertical channels (`Z`) of its first instrument; right-click
  menu: 加入垂直分量, 加入三分量, 全部移除, 在連續記錄圖顯示, 在地圖上顯示. Rows 24 px.
- **事件 (Events).** *自動* (the auto monitor's events, see *Auto monitor*), then two
  sections, each with a header line:
  - *目錄* — the catalogue (as v1: magnitude badge, local time, depth, place), Refresh in
    the header, fetched-at time, failure text with Retry. The loaded event's catalogue
    row is marked with the accent bar. Click a row → `load_catalog_event`, which adds it to
    the workspace as the current event (or selects it when it is already there).
  - *已儲存* — `saved_events` items: name, time, magnitude, pick count. Click → `open_event`
    (added to the workspace as the current event, or selected when already open). Header shows the event folder path (muted, truncated, tooltip).
- **紀錄 (Log).** Engine problems, newest first. The tab shows an unread count badge
  (`--danger`) until the tab is opened.

### Top pane: 連續記錄圖 | 地圖

A segmented control at the toolbar's left picks the tab; the rest of the toolbar belongs
to that tab.

**Helicorder.** Toolbar: channel select (`NET.STA LOC CHA`), `跟隨選取列` checkbox (when on,
the channel follows the first selected wave row), line length (5/10/15/30/60 min, default
15), total span (2/6/12/24/48 h, default 12), `◀` `▶` (scroll back/forward by a quarter of
the span, sending `end`), `現在` (back to `end: null`, shown only when not following now),
filter (same choices as the wave pane, independent). Plot:
- **Click** a line at time `t` → the wave pane jumps to a fixed window of its current span
  with `t` at 25% from the left edge (pushed to history). The top pane stays.
- **Drag** along the lines moves that window continuously (Swarm's inset drag).
- The wave pane's current window is drawn on the helicorder as a translucent accent band
  (across line breaks), so it is always clear what the wave pane shows.
- Current event: the reference time and the origin time are drawn as short accent ticks.
- Hover shows the time in the status bar readout.
- Keys when active: `←` `→` scroll back/forward a quarter span, `End` back to now.
- Wheel does nothing in the helicorder (v1 review: wheel motion was hard to control).

**Map.** Toolbar: base (標準 地形 街道, one segmented control), `全部測站` (fit), `事件`
(fit to origin or reference; disabled with reason when there is none), toggles
`目錄地震`, `測站代碼`. Map:
- Station dots: filled accent when the station has a wave row, otherwise muted outline.
  **Click** toggles the station's vertical channel(s) as wave rows. Right-click: the same
  menu as the station row in the Channels tab. Hover tooltip: code, name, channels.
- Catalogue circles (radius by magnitude, as v1). **Click** → same as clicking the row
  in 目錄. The loaded one has an accent ring.
- Current origin: accent star with an ERH circle; reference hypocentre: hollow circle.
  When an origin first appears, or a catalogue event is loaded, the map fits it once.

### Wave pane (the clipboard)

**Toolbar, left to right:**

| group | controls |
|---|---|
| time | `◀` `▶` (pan 20%), `−` span select `+` (presets 10 s, 30 s, 1, 2, 5, 10, 30 min, 1, 2, 6 h; `−`/`+` step ×2), `⟲` back (disabled when history is empty) |
| live | `● 即時` when following now (LED `--live`); otherwise a button `回到即時` (`End`) |
| view | segmented `W` `S` `G` `O` = wave, spectra, spectrogram, particle motion, for the **selected rows**; shows the common kind of the selection, mixed = none pressed. Disabled with reason `先點選波形列` when nothing is selected |
| filter | menu with check marks: 不濾波, 高通 1 Hz, 高通 2 Hz, 帶通 1–10 Hz, 帶通 2–8 Hz, 帶通 0.5–5 Hz, 低通 5 Hz, 自訂… (low/high Hz inputs). The button label shows the active filter (`帶通 1–10 Hz`). `F` toggles between none and the last non-none filter |
| pick | `P` `S` buttons: arm a **one-shot** placement (next click on a row places that phase there, then the tool returns to normal). Armed state: pressed button, crosshair cursor with the phase letter, `Esc` disarms |
| sort | menu: 測站代碼, 震央距離 (needs an origin or reference; disabled with reason), P 到時 |

**Rows.** 112 px label column: station in mono and channel dim on line one; on hover or
selection a second line `rate Hz · ±scale`. Hover also shows a `✕` (remove row) at the
label's right. Selected rows: 2 px accent bar on the left edge and `--raised` label
background. Rows share the height; below 48 px per row the pane scrolls vertically
(rows keep 48 px) and the wheel scrolls rows.

**Mouse on the plot:**

| input | action |
|---|---|
| hover | crosshair line across **all** rows at the pointer time (synced cursor); readout in the status bar: time, row, value with unit (`counts`), or `Hz dB` on spectrograms, `x y` on spectra/particle rows. The pick marker within 8 px is highlighted (thicker line, filled label): that is the pick the pick keys act on |
| click (no drag) | selects that row (`⌘` toggles, `⇧` extends a range). With `P`/`S` armed: places the pick there instead |
| left-drag on empty plot | **box zoom** (Swarm): a translucent band follows; release zooms to it if ≥ 0.5 s and ≥ 4 px; `Esc` cancels. Pushes history |
| left-drag starting on a pick marker (≤ 8 px) | moves that pick (live preview, `ew-resize` cursor on hover), release sends `move_pick` |
| `⌥`-drag or middle-drag | pans time freely |
| horizontal wheel / trackpad swipe | pans time (no zoom from any wheel) |
| vertical wheel | scrolls rows when they overflow, else nothing |
| right-click on a row | row menu: 檢視 ▸ (W S G O, radio), 在此標 P, 在此標 S, 上移, 下移, 在連續記錄圖顯示, 在地圖上顯示, 移除此列. Right-click on a pick marker: P/S label, 極性 ▸ 上 下 不明, 權重 ▸ 0–4, 刪除挑選 |
| double-click on a label | shows that channel in the helicorder (switches the top pane to 連續記錄圖, expands it if collapsed) |

Time actions (pan, zoom, box zoom, back, go to, helicorder click) apply to the whole pane:
all rows share one time axis. A fixed window may end past now only while it is being
dragged; release clamps it so it never ends in the future. Spectra and particle-motion
rows have no time axis: drag, box zoom and pick placement do nothing on them (the
pointer shows `not-allowed` while `P`/`S` is armed over them).

**Live.** Live follows now with the chosen span. Any time navigation to the past (pan,
box zoom, back, go to, helicorder click, catalogue load, pick-table click) switches to a
fixed window and the live control becomes `回到即時`. Placing a pick while live first
freezes the window at what is on screen (so the pick does not scroll away). Nothing else
leaves live.

**History.** Every window change made by navigation pushes the previous window (max 50).
`⟲` / `Backspace` pops it. `回到即時` also pushes, so Backspace returns to the fixed window.

**Picks on rows.** P/S lines with a label box at the top (`P▲`, `S`, weight as a suffix
when > 0, e.g. `P▲2`). Picks belong to a station: they show on every row of that
station; on the channel the pick was made on the label is filled, on the other
components it is outlined. Theoretical arrivals from the origin are dashed; when
`origin_stale` they are drawn at 40% opacity.

**Job bar.** 24 px: spinner, stage, count, Cancel, and a 2 px progress line that shows
the engine's real fraction (a moving segment only when the total is unknown). The final
message stays in the event panel; the bar itself collapses after 3 s.

**Read heads (true scan).** While a job runs, the plot shows what the engine is really
reading, never a decorative sweep. The engine reports one entry per station in
`progress.rows` (`waiting`, `running`, `done`, `failed`, and for running PhaseNet picking
`t`, the end of the last window the picker has finished). On every row of that station:
- `waiting`: the row is dimmed to 70%.
- `running` with `t`: the part up to `t` is at full brightness, the rest stays dimmed,
  and a 1 px accent line marks `t`. Stations are picked in parallel, so several heads
  move at once, each at its own real position, in steps of the windows actually done.
- `running` without `t` (STA/LTA, or a row without a time axis: spectra, particle
  motion): full brightness, a spinner in the label.
- `done`: full brightness, no line. `failed`: the row stays dimmed (nothing was read),
  the label turns `--danger`, tooltip = error.
Rows of stations the job does not touch stay dimmed. Stages without a station or time
position (association, location, magnitudes: `qn-magnitude` measures every station in
one call) show no heads; loading shows its truth through the coverage hatching. Nothing
moves that the engine did not report: a head slides 120 ms to a new notice's position
in a fixed window, never while live or while the view pans or zooms, and not at all
under `prefers-reduced-motion`.

### Event panel (right)

Header: `事件` + state chip: `空白` (no picks), `未儲存 ●` (`dirty`, dot in `--accent`), or
`已儲存` with the file name; `⋯` menu: 新事件 `⌘N`, 儲存 `⌘S`, 匯出 ▸ HYPO71 / QuakeML /
JSON, 開啟已儲存… (switches the left panel to 事件). Under it, when `reference` is set, a
muted block: `目錄參考 M4.6 · 03:43:24 · 13 km SSE of Hualien · 深 14 km`.

Three numbered sections, **always present**, each with a header the user can fold
(persisted). They never open or close by themselves. At most one button in the panel is
solid accent: the suggested next action (Auto-pick when there are no picks; Locate when
the prerequisites hold and there is no origin or it is stale; Compute magnitude when
there is an origin and no magnitudes or they are stale).

1. **挑選** (header shows `14 筆 · 8 站`). Table: 站 (code + component letter it was made
   on), 相, 時間 (display zone, ms), 極性, 權重, 殘差 (after location). Click a row → the
   wave pane centres that pick in a fixed window (keeping the span), selects its row and
   highlights the marker. Polarity and weight cells are small controls (click cycles
   polarity ▲ ▼ ?, weight 0–4). Hover shows `✕`. Undo `⟲` and redo `⟳` buttons in the
   section header. Below the table: method select (PhaseNet / STA/LTA, persisted) and
   `自動挑選` which sends `auto_pick` with the **current wave rows and window**; its
   tooltip says so. Empty state: `在波形上把游標移到到時處按 P 或 S，或用自動挑選。`
2. **定位.** Velocity model select (persisted), station terms checkbox (shown for models
   that have terms), 3-D table status line with its build button inline (3-D model
   only), `定位`. Disabled reason on a muted line under the button. Result grid (origin
   time, lat/lon, depth, RMS, ERH, ERZ, GAP, DMIN, phases, stations, quality, model), the
   arrivals table (station, phase, distance, azimuth, residual, weight; all times in the
   display zone). When `origin_stale`: a banner `挑選已變更，結果可能過時` with `重新定位`.
   `unreliable`: `--danger` warning line.
3. **規模.** `計算規模`, results (type, value, ±, stations). `magnitudes_stale` banner.

The engine's `message` for the last action stays under the section it concerns until the
next action (not only 3 s).

### Status bar

Left: the cursor readout (time in display zone with ms, row, value), then `S−P x s ≈ y km`
when the hovered row's station has both picks (Vp 6.0, Vp/Vs 1.73), then the event
summary (ML/Mw, lat/lon, depth, quality; `—` when none). Right: problems badge (`⚠ n`,
click opens 紀錄), packets/s, median latency, local clock (hidden when zone is UTC), UTC
clock, NTP LED.

### Modals (one at a time)

- **Settings** (`⚙`, `⌘,`): theme, language, time zone, NTP server, event folder (read
  only), 自動監測 (see *Auto monitor*), About with version and Quit.
- **Shortcut sheet** (`⌨`, `?`): every binding below, grouped by pane.
- **Confirm discard**: `事件 #n 有未儲存的變更。` with `儲存後繼續` (accent), `捨棄`, `取消`. Used
  by `remove_event` on a `dirty` event and by `clear_workspace` when any event is `dirty`.

## Workspace: many picks, many events (SeisComP-style)

v2 held one event and keyed picks by channel and phase, so a station could carry only
one P. Auto-pick kept only the best association and rejected every other pick, so a
long window with several earthquakes lost all but one. The workbench now follows
SeisComP's data model:
- picks are independent objects;
- events reference picks;
- auto-pick runs pick → associate → locate → magnitudes, as scautopick → scanloc/scautoloc
  → scamp/scmag do;
- the event panel is a scolv-style editor for one event at a time.

**Model.**
- *Pick*:
  - `id`: engine-assigned, unique in the workspace, never reused;
  - channel, phase, time, uncertainty, weight, polarity, onset;
  - `source` (manual / automatic), `method` (`PhaseNet`, `STA/LTA`, `manual`),
    `probability`;
  - `event_id` (null = unassociated).
- *Event*:
  - `id`, plus a display number `#n` in origin-time order (first pick time when it has no
    origin);
  - its picks, origin, arrivals and magnitudes;
  - `origin_stale` / `magnitudes_stale`, `reference` (catalogue), `auto_id`, `path`,
    `dirty`;
  - `edited`: true once the user changed it, saved it, or it came from a file, the
    catalogue or the auto monitor.
- **Rules.**
  - A pick belongs to at most one event.
  - Within one event, a station has at most one P and one S.
  - A channel can carry any number of picks: one per event, plus any number of
    unassociated ones.
- There is always a **current event** (possibly empty). The event panel shows it,
  manual picks go to it, and Locate, magnitudes, Save and Export act on it.
- Undo and redo snapshot the whole workspace: picks, events, current event.

**Auto-pick** (`auto_pick{method, channels, t0, t1}`; the engine adds every component of
each instrument). Stages: `loading`, `model`, `picking` (read heads), `associating`,
`locating`, `magnitudes`.
1. *Pick*: every pick the picker reports, any number per channel.
2. *Replace*: delete earlier automatic picks inside `[t0, t1]` on those channels that are
   unassociated or belong to an event with `edited` false. Delete such events once they
   are left empty. Edited events and all their picks stay.
3. *Absorb*: each event with an origin in or near the window takes free picks that match
   its predicted P/S arrivals, one per station and phase. The match uses the rescan rule
   of `associate_and_locate`: tolerance + fraction × travel time. An event that gains
   picks is relocated: an edited event gets `origin_stale`; an unedited one is relocated
   now. A catalogue event without an origin predicts from its reference hypocentre; when
   it takes picks it is located at once from the reference (a first location, not
   stale) and gets magnitudes in step 5, and when it takes none it stays as it is.
4. *Associate*: `associate_and_locate` runs over the remaining free picks in the window.
   Every accepted solution becomes a new event (not edited) with its picks and origin.
5. *Magnitudes* for every new or relocated unedited event. `progress` counts events.
6. Picks that no event took stay **unassociated**. Nothing is thrown away.

Message: `3 個事件 · 41 筆已關聯 · 18 筆未關聯`.

The current event stays current. When it was empty or was deleted in step 2, the
earliest new event becomes current.

**Manual editing.**
- `P`/`S` (key at the cursor, armed button, row menu) places a pick for the **current
  event**. If the current event already has that phase at that station, the pick moves
  there, as before. Otherwise a new pick is created and associated to the current event.
- **Pick selection.** A click on a marker (≤ 8 px) selects that pick: a ring on the label,
  and its row in a table. The current event's markers win over others, and the nearest in
  time wins after that.
- Keys on the selected (or hovered) pick:
  - `Delete` deletes it;
  - drag moves it;
  - `A` associates it with the current event (the current event's other pick of that
    phase at that station becomes unassociated);
  - `U` unassociates it.
- Moving or editing an automatic pick turns it manual and marks its event `edited`.
- Pick menu (right-click on a marker): 相 ▸ P / S, 極性 ▸, 權重 ▸, 加入目前事件, 移出事件,
  切換到事件 #n (for another event's pick), 刪除挑選.
- `new_event` adds an empty event and makes it current. It no longer discards anything.
- `open_event`, `load_catalog_event` and `open_auto_event` **add** an event to the
  workspace and make it current. Their picks get new ids; an identical unassociated pick
  (same channel and phase, time within 1 ms) is reused, not duplicated.
- `remove_event{id, keep_picks}` removes an event. With `keep_picks` its picks become
  unassociated; without it they are deleted. The page confirms first when the event is
  `dirty`.
- `clear_workspace` removes everything. The page confirms first when any event is
  `dirty`.

**Display.**
- *Wave rows*. Picks still belong to a station: they show on every row of that station,
  with the label filled on their own channel.
  - The current event's picks look as before: P red, S green.
  - Another event's picks keep their phase colour at 45% opacity, with the event number
    in the label (`P·2`).
  - An unassociated pick is a grey dashed line labelled `P?` / `S?`; its tooltip shows the
    method and probability.
  - The toolbar 挑選 ▸ 顯示 switches between 目前事件 and 全部 (default 全部, persisted).
  - Theoretical arrivals are drawn for the current event only.
- *Event panel*. A new first section, **0 事件清單**, always present:
  - rows `#n`, origin time, ML, depth, quality, picks/stations, and chips (`未定位`,
    `過期`, `未儲存 ●`, `目錄`, `自動`). The current event's row carries the accent bar;
  - clicking a row sends `select_event`;
  - row menu: 移除事件（挑選改為未關聯）, 移除事件與挑選;
  - header: `+` (`new_event`) and `⋯` ▸ 清空工作區;
  - the last line, `未關聯挑選 18 筆`, unfolds a table (station, phase, time, method,
    probability, and `加入目前事件` per row).

  The 挑選 section below lists the current event's picks, as before.
- *Map*: every workspace event, the current one in accent and the others muted, plus the
  auto-monitor layer.

**Contract.** `EventView` describes the workspace and its current event:
- `picks`: the current event's picks, each with `id` and `event_id`;
- `other_picks`: every other pick (other events' picks and unassociated ones), with
  `event_id`;
- `events[]`: `{id, number, time, lat, lon, depth_km, magnitude{value, type} | null,
  quality, n_picks, n_stations, located, origin_stale, dirty, edited, reference, auto_id,
  path}` in number order;
- `current_id`;
- `unassociated`: the count of unassociated picks;
- every other field is about the current event, as before.

Pick commands take the pick `id`: `move_pick{id, time}`, `set_phase{id, phase}`,
`set_uncertainty{id, …}`, `set_polarity{id, …}`, `set_weight{id, …}`, `delete_pick{id}`,
`associate_pick{id}`, `unassociate_pick{id}`. `place_pick{nslc, phase, time}` stays
channel-based and acts on the current event. New event commands: `select_event{id}`,
`remove_event{id, keep_picks}`, `clear_workspace`.

## Auto monitor (unattended location, SeisComP-style)

The app can run unattended and build its own automatic catalogue from the live streams,
the way SeisComP chains scautopick → scautoloc → scamp/scmag → scevent. It runs in the
engine beside the workbench and never touches the current event: the analyst keeps
working while it runs, and opens an automatic event (like scolv) to review it.

**Data.** The monitor uses what the active source already streams (EarthScope SeedLink,
Taiwan discovery: `TW.*.*.BH?` + `IU.TATO`), from the engine's live store. It needs no
other connection. Every station with three live components is a monitor station.

**Cycle** (every `step` = 15 s, one at a time on its own worker thread; a cycle that
overruns delays the next one and the delay is reported, never hidden):

1. *Pick.* For each 3-C instrument (grouping as auto-pick), PhaseNet runs over the new
   contiguous data since its cursor, starting 30 s before the cursor so that every
   arrival is seen whole by one window. The end is the earliest end of the three
   components. New picks merge into the pick pool: the same station and phase within
   0.5 s count as one pick, and the higher probability is kept. The pool keeps 10 min.
2. *Associate and locate.* `associate_and_locate` (the gdms-eq chain: grid association,
   locate, rescan every station, relocate, quality gate) runs over the pool picks inside
   the last `window` = 240 s. It uses the 1-D TW-H14 model, and the 3-D tables when they
   have been built.
3. *Track.* Each solution is matched to a tracked event. A match needs half of the
   smaller pick set shared, or |Δorigin time| ≤ 5 s and epicentres ≤ 50 km apart.
   - A match whose picks or origin changed is an **update** (`revision` + 1).
   - No match makes a **new** event (`id` from `event_id(origin time)`).
   - An open event that is missing from 2 consecutive cycles is **withdrawn**: it stays
     in the list, greyed out, and is not notified.
   - An event whose origin time is older than `now − window` is **final**: it can no
     longer gain picks and is never changed again.
4. *Magnitudes.* Each update recomputes magnitudes (ML first, as in the event panel)
   from the stations whose responses are known.

**Persistence.** Every new event and every update writes the event as QuakeML 1.2
(`qn-pipeline::realtime::auto_event_xml`) with the monitor fields (`status`, `revision`,
`created_at`, `updated_at`) to `<event folder>/auto/YYYYMMDDTHHMMSSZ_<id>.xml`. At startup
the last 7 days of `.xml` files are read back. Withdrawn events stay on disk.

**Gaps and failures.**
- A station whose data stops leaves the pick step; its cursor restarts at the new data.
- Fewer than 4 live 3-C stations sets the state to `no_data`, with the count.
- A cycle error sets `error` with the message; the next cycle retries.
- While the monitor runs, the desktop app keeps macOS App Nap from throttling it.

**UI.**
- *Top bar*: after the source control, a **monitor control**:
  - an LED (`--ok` while running, muted when stopped, `--warn` for `no_data`, `--danger`
    for `error`) and a label (`自動監測` · `運作中` / `已停止` / `測站不足` / `錯誤`);
  - a click opens a popover: Start/Stop, monitor stations (live of total), last cycle
    finished at hh:mm:ss, cycle time, delay behind now, picks in the last 10 min, events
    today;
  - all of these are measured values.
- *事件 tab*: a new first section, *自動*, newest first:
  - each row shows a magnitude badge, local time, place or lat/lon, depth, quality, and
    a status chip (`更新中 r3` / `定案` / `撤銷`);
  - a row that arrived since the tab was last seen carries an unread dot;
  - a click adds the event to the workspace as the current event (or selects it when it
    is already there), with its picks and its stations as wave rows. Saving it writes a normal saved event; the
    automatic file is left as it is.
- *Map*: automatic events of the last 24 h are drawn as circles sized by magnitude. The
  newest event is drawn in accent, final ones solid, open ones outlined, withdrawn ones
  hidden.
- *Notification*: the engine sends `monitor_alert` once per event, when its magnitude
  first reaches the threshold (setting, default 3.0; ML first). An event without a
  magnitude or a withdrawn event never alerts, and events read back at startup count as
  already alerted. The page raises a system notification ("M3.4 · 23.85°N 121.60°E ·
  深 12 km · 03:43:20", the place name instead of lat/lon when there is one); the
  browser harness raises a toast. An optional short tone is off by default.
- *Settings*, section 自動監測: 啟動時自動開始 (off), notification threshold, sound,
  and, folded under 進階, `step`, `window` and 排除測站 (station codes to leave out).

**Contract** (`src/engine/client.ts`: `MonitorCommand`, `MonitorView`,
`AutoEventItem`, `MonitorSettings`; Tauri command `monitor_command{cmd}`):
- `monitor_start`, `monitor_stop`, and `monitor_configure{step_s, window_s,
  notify_magnitude, sound, autostart, exclude}`. The settings are the engine's `monitor`
  section (docs/SETTINGS_FORMAT.md 4.6): the shell validates `monitor_configure`, stores
  it and forwards it to the live engine, whichever window sends it. The page reads
  `useSection("monitor")` and only sends the command on change. The live engine runs the
  startup itself, when it starts and before any command: it configures the monitor from
  the section and starts it when `autostart` is set.
- `open_auto_event{id}` is an event command. It loads the automatic event as the current
  event, with no `path`: saving writes a new saved event. Its scope is the event's
  stations, all components, `t0 − 30 s … t0 + 150 s`.
- `monitor_replay{t0, t1, speed}` is for tests and demos, from the bridge and the
  harness only. It fetches archived FDSN data for the monitor stations over
  `[t0 − window − 30 s, t1]` into a buffer of its own; the live store and the viewports
  are not touched. It then runs the same monitor on a replay clock that advances `step_s`
  every `step_s / speed` wall seconds, and keeps running past `t1` until every event is
  final.
  - While and after a replay, `auto_events` lists the replay's events, written under
    `auto/replay/`, and `monitor.replay` is set.
  - `monitor_stop` or `monitor_start` returns to the live list.
- Notices:
  - `monitor{monitor: MonitorView}`, sent when it changes, at most once a second;
  - `auto_events{items}` (last 7 days, newest first), sent at startup and on any change;
  - `monitor_alert{event}`.


## Keyboard

Keys are ignored while focus is in an input. `⌘` = Cmd on macOS, Ctrl elsewhere.

| key | scope | action |
|---|---|---|
| `⌘Z` / `⇧⌘Z` | global | undo / redo event edits (picks **and** the origin and magnitudes they had) |
| `⌘S` | global | save event |
| `⌘N` | global | new empty event in the workspace, made current |
| `⌘G` | global | focus the time field |
| `⌘,` | global | Settings |
| `?` | global | shortcut sheet |
| `Esc` | global | innermost first: close menu/modal → cancel drag → disarm P/S → clear row selection |
| `←` `→` | wave | pan 20% |
| `=` (`+`) / `-` | wave | zoom in / out ×2 around the centre |
| `Backspace` | wave | back in history |
| `End` | wave | back to live |
| `W` `.` `G` `O` (also `,` `/` `;`) | wave | view type of the selected rows (Swarm keys; `S` is pick-S, so spectra is `.`) |
| `F` | wave | filter on/off |
| `P` / `S` | wave | place P / S at the pointer (row and time under it) |
| `C` `D` `N` | wave | polarity compression (up) / dilatation (down) / unknown of the selected or hovered pick (HYPO71 C/D) |
| `0`–`4` | wave | weight of the selected or hovered pick |
| `A` / `U` | wave | associate the selected or hovered pick with the current event / make it unassociated |
| `X`, `Delete` | wave | delete the selected or hovered pick |
| `↑` / `↓` | wave | select the previous / next row |
| `⌘A` | wave | select all rows |
| `←` `→` / `End` | helicorder | scroll a quarter span / back to now |

## Frontend state

Settings live in the engine's store (`quakeneko.db`, docs/STATE.md 3.3), never in the
page. Each webview has:

- **One notice hub** (`src/state/hub.ts`): the webview's only `subscribeEvents` call,
  fanned out to listeners.
- **One config mirror** (`src/state/config.ts`): the engine's latest `ConfigView`, read
  with `useSection(name)`. Writers send `config_command` (`set`, `channel_prefs_set`, the
  source and subscription commands) and draw what the next `config` notice carries; the
  page keeps no copy. `localStorage` `qn.boot.v1` caches `general` and the main window's
  layout for the first paint only, until the engine's view arrives.
- **One workspace store** (`src/state/workspace.ts`, React context +
  `useSyncExternalStore`): page state that is neither engine output nor a setting. Engine
  output stays in the notice reducers (`src/engine/session.ts`, `src/state/page.ts`).

Fields marked (W) are the main window's `workspace` section (docs/SETTINGS_FORMAT.md
4.12). The window loads it with `get{include: ["workspace"]}` and saves each change with
`set{workspace}`, 1 s after the last one (`src/state/layout.ts`); other windows never
persist. Each save carries the `workspace` revision of the last load or save
(`base_revision`); the engine refuses it when another window's import replaced the
layout meanwhile, and the window loads the layout again. Preferences every window shares
(locate method and model, row height, spectrogram, map base and layers, theme, locale,
timezone, keybindings) are the
`locate`, `display`, `channel_prefs`, `map`, `general` and `keybindings` sections
(`src/state/prefs.ts`, `src/state/keybindings.ts`).

```ts
rows: { nslc: string; kind: RowKind }[]            // (W) default: the 8 BHZ of v1
savedRows, savedWindow                              // what an opened event replaced
selection: string[]; anchor: string | null          // nslc of selected rows
window: { kind: "live"; span_s } | { kind: "fixed"; t0; t1 }   // (W: live span only)
history: TimeWindow[]                               // max 50
filter: WaveFilter; lastFilter: WaveFilter          // (W)
armed: null | "P" | "S"
activePane: "wave" | "top"
left: { tab; collapsed }                            // (W)
eventPanel: { tab; collapsed; open: { picks; locate; magnitude } }  // (W)
heli: { nslc; follow; line_s; span_h; end; filter; kind }          // (W except end)
autoSeen: Record<id, revision>                      // (W)
cursor: { t: number; nslc: string | null } | null   // shared crosshair and readout
selectedPick: string | null
logSeen: number                                     // per window: problemCount when the log was opened
modal: null | settings | shortcuts | confirm | confirm_autopick | delete_auto | share_report
mapFocus: { lat; lon; seq } | { reset: true; seq } | null
```

Panes read the store and the session through hooks (`useWorkspace`, `useSession`,
`useEngine`, `useSection`) and take no props from `App.tsx`. `App.tsx` only lays out the
panes.

**No backward compatibility**: builds before the store are not imported; settings start
from defaults (decision of 2026-12-16). `localStorage` holds only the `qn.boot.v1`
first-paint cache (`src/state/config.ts`); `src/state/storage.test.ts` fails on any other
`localStorage` or `sessionStorage` use (the browser harness's `qn.e2e.*` keys aside).

## Engine contract (v2)

The TypeScript side is `src/engine/client.ts`; the Rust side must match it.

- No `Mode`. `EventSession` always holds one event. `analyze_window`, `close_event` and
  `analyze_catalog_event` are removed; `new_event` and `load_catalog_event{id}` replace
  them. Pick commands work at any time.
- **Scope.** `scope{t0,t1,channels}` is what the engine loads data for (its internal
  `analyze` viewport) and what auto-pick and magnitudes use. It is set by `auto_pick`
  (its channels plus the other components of each instrument, its window), by
  `load_catalog_event` (the 10 stations nearest the epicentre that have streams, all
  components, `t − 30 s … t + 150 s`), and grown by manual picks (adds the picked
  station's components; widens the window to `first pick − 60 s … last pick + 120 s`).
- **Edits keep results.** A pick edit keeps the origin, arrivals and magnitudes and sets
  `origin_stale` / `magnitudes_stale`. A new location clears `origin_stale`; new
  magnitudes clear `magnitudes_stale`. Undo/redo snapshots hold picks, origin, arrivals,
  magnitudes and both flags, so undo restores exactly what was on screen.
- `revision` increments on every change; `dirty` is true after any change since the last
  save/open/new. Saved events are JSON (`qn-pipeline::event_json`) in the event folder
  (`~/Documents/QuakeNeko/events`, from `EngineConfig`; tests use a temp dir), named
  `YYYYMMDDTHHMMSSZ_<id>.json` from the origin time, else the first pick, else now.
  Export writes `.hypo71` / `.xml` (QuakeML) / `.json` next to it and reports the path
  in `message`. `saved_events` is emitted at startup, after save, and on
  `list_saved_events`.
- **Filter** is parametric (`WaveFilter` above, Butterworth order 4, causal as in v1)
  for both the wave viewport and the helicorder.
- **Progress rows.** `progress.rows` is always present. Entering `picking` lists every
  scope station as `waiting`; the picker workers move a row to `running`, set `t` after
  each PhaseNet batch (the end of the furthest window finished: one window per step at
  batch size 1, a 1501-sample stride, about 15 s), and end it `done` or `failed` with the
  picker's error. `t` only grows and stays inside the scope. Starts and positions keep
  to the 10 Hz progress pace; a finished or failed station goes out at once, together
  with its count. Every other stage sends `rows: []`; after `cancel_job` no notice
  carries rows. Stations without usable data stay `waiting`.

## Empty and failed states

Every empty area says why and what to do, in one muted centred line:
- wave pane without rows: `在左側「頻道」點分量，或在地圖上點測站，把波形加進來。`
- helicorder without channel: `選一個頻道。`
- event panel without picks: see 挑選 above.
Failures use `--danger` with the engine's message and the Retry or Refresh control next
to them. Coverage captions (`載入中`, `無資料`, `失敗`) that do not fit their gap are
shown in the row label's second line instead of being dropped.
