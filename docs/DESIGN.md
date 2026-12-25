# QuakeNeko desktop: design (v2, Swarm-style workbench)

Audience: anyone implementing or reviewing the desktop UI in `apps/desktop/src`.
`docs/ARCHITECTURE.md` still applies: the frontend only displays and sends intents.

v1 split the app into a Monitor mode and an Analyze mode. That split caused most of the
problems found in review: work was discarded when leaving Analyze, zoom in Analyze only
stretched a frozen frame, the helicorder replaced the whole screen, and a pick edit wiped
the location. v2 has **no modes inside a window**. It follows USGS Swarm's model (data
chooser, helicorder, wave clipboard, map, event) and keeps Swarm's keys wherever they do not
clash.

The app runs as two kinds of main window that share one frame: the live window, the
*monitor wall* (監看牆), which monitors, and manual windows, the *review desk* (審閱台), which
edit; plus helicorder, analysis and log windows (see *Windows*). The redesign "monitor wall +
review desk" and its phases are in `docs/UI_REDESIGN.md`. This file describes the app as it
is at `26d794d` (redesign phases 0–7 done); each later phase updates it.

## Principles

1. **No modes inside a window.** The wave pane is either following now (live) or showing a
   fixed window. Navigating never destroys work. Picking, auto-picking, locating and
   magnitudes happen in a manual window (the review desk); the live window shows picks and
   events read-only (an engine rule the redesign keeps).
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
   Starting or stopping the monitor leaves the panels alone (the layout patch went in
   redesign phase 5). A file load leaves the manual source alone (phase 5); the review
   inspector has no sub-tab to pick, a first pick no longer unfolds the right column, and
   a finished location in a manual window only points the map's camera at it: the left
   tab and its fold stay, and 地圖 shows the location when the user opens it (phase 7c).
   A review hand-off is the user's action: it opens both of the review desk's side panels,
   the left one on 資料 (phase 7b). So is starting 自動挑選 in the review desk: it shows
   地圖 on the left and 4 定位 in the inspector (docs/UI_REDESIGN.md decision 7; see
   *Right column, manual window*); the job's picks and the location that follows still
   switch nothing.
6. **Dense and quiet.** 12 px text, monospaced numbers, 1 px lines, no shadows except
   modals and menus, colour carries meaning only.
7. **State is always visible, and only true state.** A long task shows its stage and
   real progress and can be cancelled; no animation pretends to show progress it does
   not measure. A disabled control says why. Errors are shown where they happen, in
   `--danger`, not only in a tooltip or the Log.

## Windows

Each window is its own webview and React tree; `src/main.tsx` picks the page from
`window.__QN_WINDOW_PARAMS__.mode`. The commands in `src-tauri/src/commands/windows.rs` open
them, and a command goes to the engine of the caller's window label (`ShellHub::shell_for`,
`src-tauri/src/hub.rs`). Settings is a modal inside the live and manual windows, not a window.

| window | label | opened by | engine it talks to |
|---|---|---|---|
| live | `main` | app start | the live shell: SeedLink / FDSN streams, auto monitor, catalogue, NTP clock |
| manual | `manual-N` | `open_manual_window{tab?, t0?, t1?, event?}` | its own shell (`create_manual_shell`, `Mode::Manual`), offline, system clock |
| helicorder | `helicorder-N` | `open_helicorder_window{nslc?}` | the opening window's shell (`owners` in the hub) |
| analysis | `analysis-N` | `open_analysis_window{nslc, t0?, t1?}` | the opening window's shell |
| log | `log` | `open_log_window` | none; it follows the live shell's notices |

**Live (`main`)**, the *monitor wall*. Layout below. It starts with the default Taiwan BHZ
rows on a live 10 min span, the left panel on 地圖 and the right column on its 事件 column's
自動 group. It shows the workspace's picks and events, but every edit is off: the P/S tools and
keys, the pick keys and menu, pick drag, `⌘Z` and `⌘N` work only in a manual window
(gated on `mode === "manual"` in `src/wave/WaveStage.tsx`, `src/panes/WavePane.tsx` and
`src/state/GlobalKeys.tsx`). `⌘G` (跳到時間) works here too: a time leaves live follow. An
opened auto, catalogue or saved event shows read-only on the 事件 column's summary card; a
review action hands it to the review desk (see *Review hand-off* below), and `開啟審閱台` in
the top bar opens an empty one. The auto-monitor control, the alert banner and per-cycle
read heads exist only here. Its layout is the store's `workspace` section, its geometry is
restored (`src-tauri/src/window_state.rs`), and with `general.run_in_background` closing it
hides it to the tray.

**Manual (`manual-N`)**, the *review desk*. Opened by `開啟審閱台` (live top bar; always a new,
empty desk), by a review action on an event (below), by 在手動模式分析此時段… (row menu) and
by the helicorder window; `tab` (`history` | `file`) picks the 資料 tab's source, and
`t0`/`t1` preset the history query, which fetches that range at once when stations are
selected and otherwise opens the station picker. Each manual window has its own engine, so
it shows only what it loads: a history fetch (FDSN dataselect for chosen stations and time)
or files (MiniSEED, SAC, SEG-Y, TXT, CSV; drag and drop works); loaded files become its data
scope. It mirrors the live shell's `catalog`, `sources` and `status`; settings reach it as
they reach every window. It starts with no rows, the left panel open on 資料 and the right
column folded; each hand-off, the opening one included, unfolds both and shows 資料
(`ReviewDeskEffects` in `src/shell/ReviewDesk.tsx`, mounted by `AppShell` while the window is
open). Picks, auto-pick, location (re-run by itself 5 s after the last edit,
`src/event/useAutoLocate.ts`), magnitudes, save and export happen here. Its layout is not
persisted. Closing it closes its helicorder windows and drops its engine.

**Review hand-off** (`src/state/review.ts`, `src-tauri/src/review.rs`). One action reviews
any event: `審閱 ⏎` on the alert banner (or `Enter` while it has focus), `審閱 ⏎` on the live
summary card (or `Enter` on the open event's row in the 事件 column), and 在手動模式重新分析 in
the summary card's `⋯`. Each sends `open_manual_window{event}` (`reviewEvent`), where `event`
is `{kind: auto | catalog | saved, id, time, stations}`: the saved file name when the event
has one, else its automatic id, else its catalogue id (`reviewRefOf`); its origin time; the
`NET.STA` of its picks (for an alert, of the monitor's picks for that event, empty once the
rolling pick pool has dropped them). An open event that names none of these opens a desk on
a time range instead: the review window around its origin time, else the fixed window shown,
else the last span of 5 min to 1 h (`manualRange`, `src/panes/useOpenInManual.ts`). The
review window, origin − 30 s … + 150 s, is one constant pair (`REVIEW_LEAD_S`,
`REVIEW_TAIL_S`, `reviewWindow` in `src/state/review.ts`) for every path that opens a review
or reads an event's time: the hand-off's scope, this range, a catalogue row in the review
desk, and an opened catalogue event's wave window (`loadWindow`, `src/event/load.ts`).

```
alert banner [審閱 ⏎] ──────────────┐
summary card [審閱 ⏎], Enter on row ┼─► open_manual_window{event}
⋯ 在手動模式重新分析 ───────────────┘    ├─ newest desk without unsaved changes: focused, `review` notice
                                         └─ otherwise a new desk, `event` in its init params
review desk: left panel on 資料 › 歷史, right column unfolded
  ├─ fetches origin − 30 s … + 150 s on the picks' stations (scope chip: 撈取中 42%)
  ├─ the fetch settles (ready or failed) → open_auto_event / open_event (catalogue: data only)
  ├─ 資料's query shows the scope (range, stations): 撈取 fetches it again until the user changes it
  └─ edit picks → the location re-runs 5 s after the last edit (or 重新定位 at once), measuring
     the magnitudes (they follow every change of their inputs by themselves) → 儲存 ⌘S
     (the saved list updates in every window)
```

The newest open manual window whose workspace has no unsaved changes (its latest `event`
notice: the current event or any workspace event `dirty`) is focused and handed the
reference as a `review` notice to that window only (never retained or replayed); otherwise a
new window opens with it in `__QN_WINDOW_PARAMS__.event`. Without `event` a new window always
opens. The desk shows 歷史 and fetches origin − 30 s … + 150 s at once on the picks'
stations, a one-off target list on the first FDSN archive that never writes the stored
`stations.history_selection`; with no pick stations it fetches the current selection, and with
none chosen, or without an origin time, the station picker opens. The history query then
shows the scope (`ScopeQuery`, kept in the desk's store): its real range (the start and
`3 分鐘`, not the nearest listed span) and the event's stations as its targets, so `撈取歷史`
fetches the same scope again, and the event opens again on the data that replaced the
workspace. It shows the scope until the user changes the query: a new time or span, or a
catalogue row's time, shows the stored selection again; a station edit starts from the
stations shown and becomes the stored selection. The event's own picks and origin open once that
fetch has settled, landed or failed (`loadReview`), because a fetch that lands replaces the
manual engine's workspace: an automatic event with `open_auto_event`, which a manual engine
reads from the QuakeML file the live engine wrote (`<event folder>/auto`, then
`auto/replay`; `find_auto_event`), as a new event without a file; a saved event with
`open_event`. A catalogue earthquake loads only its data scope, and the desk keeps the
earthquake (latitude, longitude, depth, time, magnitude and its type, from the catalogue the
desk mirrors, which may come later) as a reference (`DeskReference`): 測站 sorts by its
epicentre and the role chip shows its magnitude while the desk has no origin or magnitude of
its own. It is never a located origin and makes no event; the next hand-off, or a history
query over a window without its time, drops it. With no fetch to wait for the event opens
at once; a later fetch over another time window, or the next hand-off, drops a
waiting open.

**Helicorder (`helicorder-N`).** One channel as a helicorder. Toolbar: channel select,
跟隨選取列, line length (每行, default 15 min), total span (總長, default 12 h), `◀` `▶` (a
quarter of the span), 現在, wave or spectrogram kind, its own filter; footer: channel, cursor
time, zone toggle. A click marks a time window (drawn as a band); a double-click, or the
在手動模式分析 {time} button, opens a manual window on it. Opened from a row label
double-click, 在連續記錄圖顯示 (row and station menus) and the spectrogram control. It uses the
opening window's engine and a workspace of its own, seeded from the main window's `heli`
layout and never persisted (`src/shell/HelicorderWindow.tsx`, `src/wave/HelicorderStage.tsx`).

**Analysis (`analysis-N`).** 進階地動與震度分析 for one channel, opened from the row and
station menus with the row's time range. It calls `analyze_channel` on the opening window's
engine (`src-tauri/src/commands/responses.rs`) and shows the report: intensity cards (CWA
2020, CWA pre-2020, JMA, LPGM, CSIS, MMI), PGA and PGV series, Fourier and response spectra (Sa, Sv), JMA
real-time intensity, engineering tabs (LPGM, HVSR, Husid), the instrument-response table with
the calibration mode (auto or GDMS) and a share image. Its 儀器響應 button (toolbar, and the
missing-response page) opens Settings' 儀器響應 section in a dialog, the same component and
the frontend's one response import; a new responses summary runs the analysis again. It
attaches the notice hub and config mirror for theme, language and the responses summary
(`src/shell/AnalysisWindow.tsx`).

**Log (`log`).** One instance, opened from the top bar's `⚠ n` or `▤`, or the status bar's
`⚠ n` (each marks the problems seen). It has no engine: it subscribes to the live shell's notices for
`general` (theme, language) only. Entries come from the Rust log ring (`log_entries`
snapshot, then `log-entry` events, `src-tauri/src/logging.rs`): level filter with counts,
search, autoscroll, copy, clear, open the log folder (`src/shell/LogWindow.tsx`).

## Tokens

CSS variables in `src/index.css`; dark is the default (`:root, .dark`), light is `.light`.
Redesign phase 9a (`docs/UI_REDESIGN.md` section 4) set the colours below. Contrast is WCAG
2.x on `--panel` unless noted; `src/lib/contrast.test.ts` computes it from the stylesheet (text
4.5:1, UI parts and marks 3:1). Canvas, WebGL and MapLibre colours read these tokens through
`src/lib/tokens.ts`, per theme; components never copy them as hex
(`src/lib/hexColors.test.ts`).

| token | dark | light | use |
|---|---|---|---|
| `--background` | `#0a0c0e` | `#f6f7f8` | plot and app background |
| `--panel` | `#0f1215` | `#edeff1` | bars, panels, dialogs, `--card` |
| `--raised` | `#171b20` | `#e2e5e8` | hover, selected rows, menus, `--popover`, `--muted` |
| `--border` | `#252b31` | `#c9ced3` | every line, 1 px (decorative) |
| `--input` | `#5a646e` (3.12:1) | `#7f8891` (3.12:1) | input borders, ≥ 3:1 |
| `--foreground` | `#d6dde4` (13.7:1) | `#1b2025` (14.2:1) | primary text |
| `--muted-foreground` | `#7c8792` (5.13:1, 4.73:1 on raised) | `#56606a` (5.56:1, 5.07:1 on raised) | labels, secondary text; the neutral status level |
| `--dim` | `#525c66` | `#8a939c` | ticks and disabled text only, never readable text (2.7:1) |
| `--accent` | `#e5a23a` (8.55:1) | `#8a5806` (5.24:1) | selection and the window's one primary action (`開啟審閱台` on the monitor wall, `自動挑選` in the review desk), nothing else; `--primary`, `--ring` |
| `--accent-foreground` | `#0a0c0e` (8.92:1 on accent) | `#ffffff` (6.04:1 on accent) | text on accent |
| `--live` | `#3ecf7e` (9.33:1) | `#157a45` (4.67:1) | LED and chip: connected, live, synced |
| `--ok` | `var(--live)` | `var(--live)` | status ok, always with ✓ |
| `--warn` | `#e3c64a` (11.1:1) | `#7a6000` (5.20:1) | status degraded, always with ⚠ |
| `--danger` | `#f0564a` (5.49:1) | `#b42318` (5.70:1) | status failed, errors, unsaved-and-about-to-be-lost, always with ✕; `--destructive`. Red means this only |
| `--phase-p` | `#38bdf8` (8.77:1) | `#0369a1` (5.15:1) | picked P: P picks, the P tool, P arrival circles on the map (blue) |
| `--phase-s` | `#c084fc` (7.11:1) | `#7c3aed` (4.94:1) | picked S: S picks, the S tool, S arrival circles on the map (purple) |
| `--phase-p-pred` | `#2dd4bf` (10.1:1) | `#0e716a` (5.08:1) | theoretical P: dashed, 60% opacity (70% light), `~P` (teal) |
| `--phase-s-pred` | `#f472b6` (7.09:1) | `#be185d` (5.24:1) | theoretical S: dashed, 60% opacity (70% light), `~S` (pink) |
| `--trace` | `#cfe2f3` | `#1b2a38` | waveform ink |

Status has three levels plus neutral: `--ok` ✓, `--warn` ⚠, `--danger` ✕ and neutral –
(`--muted-foreground`), each shown with its icon (`StatusIcon`, `src/lib/status.ts`) or its
words, never colour alone. Chips tint the level's colour behind foreground text, so the words
stay at 4.5:1.

The shadcn names are aliases: `--card` panel; `--popover`, `--secondary`, `--muted` raised;
`--primary`, `--ring` accent; `--destructive` danger; `--chart-1`…`--chart-5`
trace, accent, phase-s, phase-p, dim; `--sidebar-*` panel, accent, raised, border. Radius
`--radius` 3 px (Tailwind `radius-sm` 2 px, `radius-md` and up 3 px). A pressed button
(`[data-slot="button"][aria-pressed="true"]`) and the selected tab of a side panel's tab bar
(`[aria-selected="true"]`) are raised with accent text and a 1 px accent underline. Under
`prefers-reduced-motion` every animation and transition is cut to 0.01 ms.
`qn-progress-pulse` is a progress bar's whole track pulsing gently in opacity while the
engine has not said how much there is to do; nothing moves along the bar.

Type: UI `-apple-system, "PingFang TC", "Noto Sans TC", sans-serif` at 12 px (line height
1.35); numbers, times and codes `ui-monospace, "SF Mono", Menlo, monospace` with tabular
figures. Text sizes are the semantic utilities `text-ui-lg`, `text-ui`, `text-ui-sm` and
`text-micro` (13, 12, 11, 10 px here); only the 15, 17 and 18 px headline figures stay
literal (`src/lib/styleGuards.test.ts`). Sizes:
top bar 36 px, side tab bars and the wave toolbar 30 px, status bar 22 px, every button 22 px
(`src/components/ui/button.tsx`), list rows 24 px, left panel 320 px (240–680), right column
340 px (280–720), folded rail 28 px, wave label column 112 px, wave rows at least 48 px.
Motion 120 ms. These are the compact sizes; the other densities are below.

### Density

`display.density` (`compact`, the default, `standard` or `spacious`; `docs/SETTINGS_FORMAT.md`
4.8) is set in Settings → 顯示與波形 → 密度. `ThemeProvider`
(`src/components/theme-provider.tsx`) writes it to the root element as `data-density`, beside
the theme, in every window (main, review desks, helicorder, analysis, log). Until the engine's
first view arrives it takes the density from the boot cache (`qn.boot.v1`, docs/STATE.md 3.6),
in a layout effect, so a window on standard or spacious never draws a compact first frame.
`src/index.css` gives each density its variables; `:root` holds the compact ones.

| variable | compact | standard | spacious | read by |
|---|---|---|---|---|
| `--ui-font-lg`, `--ui-font`, `--ui-font-sm`, `--ui-font-micro` | 13, 12, 11, 10 | 14, 13, 12, 11 | 16, 15, 13, 12 | `text-ui-lg`, `text-ui`, `text-ui-sm`, `text-micro`; the body; canvas text |
| `--control-h` | 22 | 26 | 32 | buttons, inputs, segmented items (`src/components/ui`); folded rails, section headers and section toolbars (the review inspector's, 挑選's) are 6 px larger; smaller or larger controls are offsets from it (`calc(var(--control-h) ± n px)`) |
| `--toolbar-h` | 30 | 32 | 38 | the wave toolbar, the side panels' tab bars, the review inspector's header, the helicorder and map toolbars, the active pane's marker |
| `--list-row` | 24 | 26 | 32 | 事件 and 頻道 list rows, the inspector's tables (picks, arrivals, magnitudes, events), menu items, the job bar |
| `--label-col` | 112 | 136 | 168 | the wave label column |
| `--row-min` | 48 | 64 | 80 | the shortest wave row when rows share the pane |

Classes read the variables (`h-(--control-h)`, `w-(--label-col)`). Code that needs a number reads
it with `useRootPx` (`src/lib/density.ts`), which reads it again when `data-density` changes:
the wave stage lays out again, the time axis spaces its labels for the new text size, and the
wave toolbar measures its groups again before it decides what goes under ⋯. A fixed row height
(`row_height_px`, 48–360 px) is the user's and does not follow the density, nor do the heights
of the top bar (36 px) and the status bar (22 px), the fixed controls inside them, and the
helicorder and log windows' status footers. Neither do icon-sized glyph buttons in rows (16–20
px, many bound to fixed table columns), badges, health bars and plot bands such as the time
axes.

A wave label's second line shows the channel's reason first whenever it is not ready, whole at
every density; the sample rate and the rest follow if they fit, and the line's tooltip has all
of it.

### Phase colours

Four colours, one meaning each, drawn by the same rules in the monitor wall and the review
desk (`docs/UI_REDESIGN.md` section 2, decision 9). Tokens in `src/index.css`; `phaseColor`,
`arrivalColor`, `markColor` and `autoPickMark` in `src/wave/marks.ts`; `PickMark` and the
arrival marks in `src/wave/RowOverlays.tsx`.

| what | token | dark | light | line |
|---|---|---|---|---|
| picked P | `--phase-p` | `#38bdf8` blue | `#0369a1` | solid |
| picked S | `--phase-s` | `#c084fc` purple | `#7c3aed` | solid |
| theoretical P | `--phase-p-pred` | `#2dd4bf` teal | `#0e716a` | dashed, `~P` |
| theoretical S | `--phase-s-pred` | `#f472b6` pink | `#be185d` | dashed, `~S` |

- A pick of an event is a solid line in its phase colour, its label filled on the channel it
  was made on and outlined on the station's other rows; the hovered pick is 3 px wide, the
  selected one has a ring, and another event's pick is at 45% with its event number (`P·2`).
- A pick of no event is a grey dashed line (`--muted-foreground`) labelled `P?` / `S?`,
  whatever its phase.
- A theoretical arrival is a dashed line in its theoretical colour at 60% opacity in dark and
  70% in light (`ARRIVAL_OPACITY`, 30% when stale), labelled `~P` / `~S` unless the current
  event's pick of that phase is within 1 s.
- The monitor wall's live auto picks (`monitor_picks`) go through the same `PickMark`: a pick
  of a monitor event (`auto_id` set) is drawn as the current event's, one of no event as
  unassociated. They carry `data-auto-pick`, `data-auto-pick-id` and `data-associated`
  instead of `data-pick` and `data-pick-id`.
- `src/lib/contrast.test.ts` checks all four at 4.5:1 as text on `--background`, `--panel` and
  `--raised`, at 3:1 as marks, the theoretical ones at their opacity at 3:1 on the plot, and
  that they are four colours at least 20° apart in hue in each theme.

Red is `--danger` only: S used to be red (`#ff5b50`, nearly `--danger`) and theoretical P amber
(the accent and `--warn`) until phase 9a. From phase 9a until 2026-12-17 a theoretical arrival
shared its phase's hue and only the dash told it from a pick.

### Colours outside the tokens

- Channel health, the 2 px bar left of each wave label: `CHANNEL_STATUS_META` in
  `src/wave/rows.ts` maps the channel states to the status tokens, following the theme:
  `ready` ok; `missing_response`, `low_sample_rate`, `no_location`, `incomplete_data`,
  `missing_channels` warn; `anomaly` danger; `no_data` and `vertical_only` neutral. The state is
  said in words on the label's second line (`wave.reason_*`: 無響應, 缺分量, 僅垂直 …) with its
  level's icon; the tooltip lists every issue. `vertical_only` is an instrument whose metadata
  lists its vertical and no horizontal (the stations 加入全球測站 adds): nothing is missing, so
  it is said last, after any real issue, without a warning; an instrument whose metadata lists
  horizontals that are not held still warns `missing_channels`. The monitor wall's station
  health (`src/shell/stationHealth.ts`) folds stations with the same mapping and tokens, but a
  vertical-only station is ok there (neutral means no data on the wall). `incomplete_data` (有缺口) means missing samples: a seam of
  one sample interval or more. A clock tear (a timestamp step under one sample,
  `qn_core::STITCH_TOLERANCE_SAMPLES`) is not a gap: coverage, the gap count and the picker's
  input run across it.
- The map (`src/map/style.ts`, `overlayInk`) reads the tokens per theme: a station dot is filled
  (`--foreground`) while the station has a wave row and hollow otherwise, its ring is its health
  (ok, warn, danger, neutral), the same in both windows; the active event's stations get an
  accent ring (location) or an accent halo (magnitude); P and S arrival circles are the picked
  phase colours (`--phase-p`, `--phase-s`), not the theoretical ones: each is drawn around a
  station for one of its used picks, with the radius that pick's observed time gives
  (`dist_km + residual / dtdd`); catalogue events are neutral (`--muted-foreground`). The
  basemap keeps its own palette (TREM-Lite / DPIP).
- The wave plot's coverage (WebGL `COVER_FS` and the Canvas 2D fallback, `plotInk` in
  `src/wave/renderer.ts`): a failed read `--danger`, a gap `--dim`, the loading hatch
  `--muted-foreground`.
- The live window's role chip `即時` is `--live`; the review desk's is `--accent`. Log levels:
  errors `--danger`, warnings `--warn`, info and below neutral.
- Not tokens, allow-listed in `src/lib/hexColors.test.ts`: the analysis window's CWA intensity
  and JMA LPGM badge scales and intensity band tints (published scales), and its NS / EW / UD
  component colours (`COMPONENT_COLORS`, `src/shell/AnalysisCharts.tsx`): the Okabe–Ito
  colour-blind-safe orange / bluish green / blue, chosen so that no component is red, one set
  per theme (dark `#e69f00` / `#009e73` / `#56b4e9`, light `#a36200` / `#00805c` / `#0072b2`),
  each at least 4:1 on `--panel` and on the share image's plot. The share image
  (`analysisShareImage.ts`) draws the same set.

## Layout

The live and manual windows share one frame, `AppShell` (`src/shell/AppShell.tsx`, filled by
`src/App.tsx`): top bar, three columns (left panel, wave pane, right column), status bar; the
modals, global keys and the page's effects come after the panes. What differs is what each
slot holds (`useAppMode()`): the top bar's fields, the left panel's tabs, the right column
(the live 事件 column or the review inspector) and the status bar's right side. Below
900 × 440 px the window shows only the wave rows, without bars, columns or wave toolbar
(`useCompactViewport`, `src/shell/layout.ts`).

Live window (the monitor wall), with an alert waiting and the catalogue fetch failed:

```
┌────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┐
│ QuakeNeko • 0.1 [即時]  ● EarthScope 已連線 ▾  ● 自動監測 · 運作中 ▾  ⌕ 跳到時間 ⌘G                       [↗ 開啟審閱台]  ▤  ⚙ │ top bar 36
├──────────────────────┬────────────────────────────────────────────────────────────────────────────┬────────────────────────────┤
│ 測站│地圖          ‹ │ ◀ ▶ − 10 分鐘 + ⟲ │● 即時│W S G O 全部│不濾波▾│挑選▾│排序▾│− 自動 +      ⋯ │ 事件 自動3│目錄5✕│已存3  › │ tab bars, toolbar 30
│ ⌕ 搜尋    通道(8)▾   ├────────────────────────────────────────────────────────────────────────────┤ ✕ 目錄：HTTP 502 [重試]    │
│ ✓ 18  ⚠ 2  ✕ 0       │ ▌ML 3.4 自動定位 花蓮縣秀林鄉 深 12 km 03:43:20 +1 [審閱 ⏎][地圖][✕]       │ ● 運作中                 ▤ │ alert banner
│ ▾ ● EarthScope 11 站 ├────────────────────────────────────────────────────────────────────────────┤ ● ML 3.4 03:43 更新中 r3   │
│  ▾ TW 10 站          │ ▌NACB BHZ │~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~                  │   花蓮縣秀林鄉 12 km B     │
│   ▾ NACB Nanao   ✓ ● │ ▌20 Hz ±9k│                                                                │ ● ML 4.1 02:43 定案        │
│      BH  Z N E       │ ▌YULB BHZ │~~~~~~~~~~~~~~~~~~~~~~~~~~~~      ⚠ 延遲 242 s                  │   台東縣海端鄉 22 km A     │
│   ▸ SSLB Shuili  ✓ ● │ ▌20 Hz ±7k│                                                                │   ML 3.4 02:13 撤銷        │
│   ▸ YULB Yuli    ⚠ ● │  …        │                                                                │ ────────────────────────── │
│   …                  │           │ 00:50    01:10    01:30    01:50    02:10                      │ ML 3.4 更新中 r3       ⋯ ✕ │
│  ▾ IU 1 站           │                                                                            │ 03:43:20 花蓮縣秀林鄉      │
│                      │                                                                            │ 12 km · B · 14/8           │
│                      │                                                                            │ [審閱 ⏎]            ▸ 詳情 │
├──────────────────────┴────────────────────────────────────────────────────────────────────────────┴────────────────────────────┤
│ 03:43:26.655 NACB BHZ −1.90e+3 counts S−P 4.6 s≈38 km │ ML 3.4 …                           ⚠2 42 封包/秒 延遲 1.2 s 本地 UTC ● │ status bar 22
└────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┘
```

Review desk after a hand-off, with the scope loaded and the event located (one inspector
column that scrolls, at every window width):

```
┌────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┐
│ QuakeNeko • 0.1 [審閱 #1 ML 3.3 ● 未儲存] [資料 自動事件 qn-a · 8 站 · 03:42:50–03:45:50 ▾] ⌕ 跳到時間 ⌘G  ⟲ ⟳ │ [儲存 ⌘S] ▤ ⚙ │
├──────────────────────┬────────────────────────────────────────────────────────────────────────────┬────────────────────────────┤
│ 資料│測站│地圖     ‹ │ ◀ ▶ − 2 分鐘 + ⟲│完整波形│W S G O 已選 1│不濾波▾│P S│自動挑選              │ 未儲存 ● ✕ 退出事件    ⋯ › │
│ [ 歷史  │  檔案 ]    │ 挑選▾│排序▾│− 自動 +│通道 (8)▾   │P │S ¦理論P ¦理論S                       │ ▾ 1 摘要                   │
│ ‹ 03:42:50 · 5 分鐘 ›├────────────────────────────────────────────────────────────────────────────┤   ML 3.3 B (AB) ◎ ⧉ 分享   │
│ [測站 · 12 站]       │ ▌KMNB BHZ │~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~P▲~~~~~~~~~~~~~~                  │   03:43:20.000 UTC+8       │
│ [⤓ 撈取歷史]         │ ▌20 Hz ±5k│                                                                │   深度 12 km RMS 0.18 8P/7S│
│ 歷史波形 · 24 頻道   │ ▌NACB BHZ │~~~~~~~~~~~~~~~P▼~S~~~~~~~~~~~~~~~~~~~~~~~~~~~~                 │ ▾ 2 規模                   │
│ · 1 站無資料         │ ▌20 Hz ±6k│               ¦ ¦                                              │   [加入全球測站]           │
│                      │ ▌SSLB BHZ │~~~~~~~~~~~~~~~~P~~~~S2~~~~~~~~~~~~~~~~~~~~~~~~~~               │   ML 3.30 ±0.20 · 6 站     │
│                      │  …        │                                                                │ ▾ 3 挑選 15                │
│                      │           │ 03:42:55   03:43:25   03:43:55   03:44:25                      │  15 筆 · 8 站 ⟲ ⟳          │
│                      │                                                                            │   NACB P 03:43:26.31 ▼ 0   │
│                      │                                                                            │   …                        │
│                      │                                                                            │   未關聯挑選 3 筆          │
│                      │                                                                            │ ▾ 4 定位                   │
│                      │                                                                            │   Taiwan H14 1-D ▾         │
│                      │                                                                            │   [重新定位]               │
│                      │                                                                            │ ▌挑選已變更，結果可能過時  │
│                      │                                                                            │   5 秒後自動重新定位       │
│                      │                                                                            │ ────────────────────────── │
│                      │                                                                            │ ▸ 事件清單 2               │
├──────────────────────┴────────────────────────────────────────────────────────────────────────────┴────────────────────────────┤
│ 03:43:26.655 NACB BHZ −1.90e+3 counts S−P 4.6 s≈38 km │ ML 3.3 …                                 歷史波形 · 24 頻道 本地 UTC ● │
└────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┘
```

Its 測站 tab once the current event has an origin:

```
┌────────────────────────┐
│ 資料│測站│地圖       ‹ │
│ ⌕ 搜尋      通道(8)▾   │
│ 依震央距離排序         │
│ ▸ NACB Nanao    9 km ● │
│ ▸ SSLB Shuili  14 km ● │
│ ▸ YULB Yuli    51 km ● │
│ ▸ TATO Taipei 128 km   │
└────────────────────────┘
```

- The **left panel** (default 320 px, 240–680) and the **right column** (default 340 px,
  280–720) resize by dragging their inner edge (a double-click resets) and fold to a 28 px
  icon rail with their chevron: the left rail shows each tab's icon; the live right rail
  carries an accent dot while automatic events are unread, the review desk's while the
  current event has unsaved edits. Widths, tabs and folds are the workspace's
  (`leftWidthPx`, `rightWidthPx`, `left`, `eventPanel`), persisted in the live window only;
  only the user changes them, a review hand-off (which unfolds the desk's two panels)
  and 自動挑選 in the review desk (地圖 on the left, 4 定位 on the right) included. The review
  desk's right column is the stored width at every window width, like the live one.
- Keys go to the active pane (`activePane`); in these windows that is always the wave pane.

### Top bar

36 px, one field order in both windows (`TopBarFrame` in `src/shell/AppShell.tsx`, filled by
`src/shell/TopBar.tsx`): logo, wordmark and version; the role chip; `重啟更新 {version}` once
an update is staged; the window's data; the monitor control (live only); `跳到時間 ⌘G` (see
below); then, at the right, `⚠ n` in `--danger` while problems are unread (`ProblemCount`: the
window's monotonic problem counter less its value when the log was last opened from this
window; a click opens the log; its name says the count and that it opens the log), the
window's actions and its tools: `▤` (the log window; a `--danger` dot while problems are
unread) and `⚙` (Settings, `⌘,`).

**Live (monitor wall):** the role chip `即時` (whatever the monitor's state);
the **source control** (LED, source name, state text, `--danger` on error; a click opens
connect / disconnect per source and the sources' settings); the **monitor control**
(`● 自動監測 · 運作中 ▾`, see *Auto monitor*); `跳到時間 ⌘G`; at the right `開啟審閱台`, the
monitor wall's primary action, which opens a new, empty review desk: solid accent and one
step larger than the other top-bar controls (`--control-h` + 4 px tall, at most 34 px; wider
padding; its icon kept). An event's `審閱 ⏎` opens the desk on that event (see *Review
hand-off*).

**Review desk** (`src/shell/ReviewDesk.tsx`, texts in `src/shell/deskChips.ts`):
- The **role chip** `審閱 #1 ML 3.4 ● 未儲存`, in accent: the window's number (from its label
  `manual-N`), the current event's magnitude (its event-list row's, else the preferred one,
  written as `ML 3.4`; without one, a catalogue hand-off's reference magnitude, its tooltip
  saying so) and `● 未儲存` in `--warn` while the current event or any workspace event is
  `dirty`; each part only when it exists.
- The **data-scope chip**: `資料`, then what the desk loaded: `自動事件 <id>`, `目錄地震 <id>`
  or `已存事件 <file>` for a hand-off, `歷史查詢` for a query from 資料, or `已載入 n 檔 · m 頻道`
  for files; then the station count (the stations asked for, and once the fetch has landed
  the stations that loaded) and the time window in the display zone
  (`03:42:50–03:45:50`); `尚未載入資料` before anything. Its state comes from the engine's
  history fetch over that window: while the engine reports it loading, `撈取中 42%` and a 2 px
  accent line at that fraction (`撈取中…` with no line while the total is unknown); a failed
  fetch, `撈取失敗` in `--danger`. Before the engine reports the fetch, no progress shows. A
  fetch over another window shows as `歷史查詢`. A click shows the 資料 tab, where the data is
  changed.
- `跳到時間 ⌘G`; at the right `⟲` `⟳` (undo, redo) │ `儲存 ⌘S`, all disabled while a job runs
  (`請等目前的步驟完成`).

**`跳到時間 ⌘G`, both windows** (`GotoTime` in `src/shell/TopBar.tsx`): a popover with the
time field, on the wave window's middle. Enter or `前往` moves the waves to a fixed window of
the current span around that time (`goTo`; leaving the field only keeps the entry for `前往`),
Esc closes it. In the manual window it also lists the loaded range with 起點 / 中點 / 終點, and
refuses a time outside it (`貼齊邊界` moves the entry to the nearest edge). In the live window a
time leaves live follow, as the helicorder's click does (回到即時 returns), a time after now is
refused, and `now` goes back to live.

### Time entry

One time input, `TimeField` (`src/components/TimeField.tsx`), in the 跳到時間 popover and the
history query's start. No native date or time pickers. It shows `YYYY-MM-DD HH:MM:SS`, 24 h, in
the display zone, whose label (`UTC`, `UTC+8`, `zoneLabel`) sits beside the text. It accepts
(`parseTimeInput`, `src/state/timeparse.ts`):

| entry | means |
|---|---|
| `2026-12-16 03:43:20`, `2026-12-16 03:43`, `2026-12-16 03:43:20.5` (also `T` or `/`) | that time in the display zone |
| the same with a zone: `Z`, `UTC`, `UTC+8`, `UTC+5:30`, `+08:00`, `+0800` (`2026-12-15T19:43:20Z`) | that time in the zone it names |
| `03:43:20`, `03:43` | that time on the day the field shows (today when it shows none) |
| `-30s`, `-10m`, `-2h`, `-1d` (decimals allowed) | back from the engine's clock |
| `now` | the engine's clock; in the live 跳到時間, back to live |

It keeps a draft while the user types (`useFollowedDraft`): a value that moves meanwhile does
not overwrite it. Enter or leaving the field commits; Esc cancels; an emptied field shows its
value again. An entry it cannot read (`3:43 PM`, `11/10/2026`), or one outside its limits,
shows an inline error (`role=alert`, tied to the input with `aria-describedby`, the input
`aria-invalid`) and commits nothing.

### Left panel: 資料 · 測站 · 地圖

The live window has `測站 │ 地圖`; the review desk `資料 │ 測站 │ 地圖`, 資料 first
(`src/shell/LeftPanel.tsx`). 地圖 and 資料 stay mounted, hidden, once shown (the map keeps its
WebGL context and camera, 資料 the query being typed); what must outlive a fold (a hand-off,
a fetch already made, a catalogue row's time) waits in the desk's own store (`ReviewDesk`,
`src/state/review.ts`).

- **資料 (review desk).** `歷史 │ 檔案` on top, the desk's source: it changes only when the
  user picks it, when the window opens with `tab`, or with a hand-off (歷史); loading a file
  does not switch it (`src/shell/ManualSourceBar.tsx`).
  - 歷史, the history query, one step under the other (`src/shell/HistoryQueryBar.tsx`): the
    time range (`‹` start · span `›`; the arrows move it by half the span, at least 1 min; its
    popover has relative presets 15 分前 … 24 小時前, the start as a `TimeField`, −1h … +1h
    nudges and the span, 5 分鐘 … 6 小時), `測站 · n 站` (the station picker, as a list or a
    map), `撈取歷史` (`撈取中… 42%` while it loads), then `歷史波形 · m 頻道` or the error, and
    the report chip (`· n 站無資料`, `· n 站改由其他來源取得`; its popover lists each station's
    sources and reasons). Every fetch started here becomes the desk's data scope (`歷史查詢`).
  - 檔案: `匯入波形` with the supported formats; once loaded, `加入檔案`, `取代波形` and
    `已載入 n 檔 · m 頻道`.
  - A click on a row of the inspector's 目錄 list sets the query's start and span (the
    review window, the earthquake's time − 30 s … + 150 s), opens its station picker and
    shows 資料; with 檔案 as the source it does nothing.
- **測站.** Search (matches `NET.STA`, station name, channel code) and the channel preset menu
  `通道 (n) ▾`. Tree: in the live window, data source (LED, name, station count) → network →
  station when the sources report their streams; otherwise network (code, station count) →
  station. A station row: mono code, muted name, its health mark (live) or distance (review
  desk, below), an accent dot when one of its channels is a wave row; a double-click adds its
  vertical channels. Under it, one line per instrument: location and band (`00 BH`, `HH`),
  then one chip per component (`Z` `N` `E` `1` `2`, tooltip the full NSLC) that toggles that
  channel as a wave row. Station right-click: 加入垂直分量, 加入三分量, 從波形列移除,
  在連續記錄圖顯示, 在地圖上顯示, 進階地動與震度分析, plus 取消訂閱此測站 (live) or
  從工作區移除此測站 (manual). Rows 24 px. In the live window a search of two or more
  characters also lists the server's matching streams to subscribe, and, when a source
  reports its available stations, `挑選伺服器全球測站 · n 站` opens the server's station browser
  (`src/shell/ServerStationsModal.tsx`).
  - *By distance (review desk).* Once the current event has an origin, or a catalogue
    hand-off gave the desk its earthquake as a reference, the stations are one list under
    `依震央距離排序`, nearest the epicentre first, each with its distance in whole
    kilometres (`NACB 9 km`); stations without coordinates come last
    (`stationsByDistance`, `src/shell/channels.ts`). Without an origin, the network tree.
  - *Station health (live window).* Under the search, a summary `✓ n ⚠ n ✕ n` (and `– n`
    while some stations have no data): each count is an icon in its status token with the
    level in words as its label. A count filters the tree to its stations (groups open, as
    for a search); a second click clears. Each station row carries the same mark, its tooltip
    the level and the wave rows' state (`正常：正常（就緒）`, `注意：缺少響應`). The level folds the
    wave rows' channel states (`evaluateChannelStatus`), judged per instrument with the
    station taking its best one: `ready` and `vertical_only` ✓ `--ok`, `anomaly` ✕ `--danger`,
    `no_data` (none of its channels live) – muted, any other state ⚠ `--warn`
    (`src/shell/stationHealth.ts`).
    Without a frame, coverage gaps and the sample rate are not judged here.
- **地圖.** Toolbar: base (標準 地形 街道), 全部測站 and 事件 (fit), toggles 定位圓, 目錄地震 (live
  only), 測站代碼; a 圖例 legend. Station dots: green when used for the magnitude, accent when
  used to locate (with no event: when shown as a wave row), grey otherwise, a red ring for an
  anomaly; a click toggles the station's vertical channels, a right-click opens the station
  menu. Also drawn: catalogue circles sized by magnitude, automatic events of the last 24 h,
  workspace events (`#n`, the current one in accent), the origin star with its ERH circle, the
  reference hypocentre and the P/S travel-time circles (定位圓). A new origin is fitted once.

### Wave pane (the clipboard)

**Toolbar** (30 px, always one line; `src/wave/WaveToolbar.tsx`), left to right, the same in both
windows:

| group | controls |
|---|---|
| time | `◀` `▶` (pan 20%), `−` span select `+` (presets 10 s, 30 s, 1, 2, 5, 10, 30 min, 1, 2, 6 h; `−`/`+` step ×2), `⟲` back (disabled with a reason when history is empty) |
| live / fit | live window: `● 即時` while following now, otherwise `回到即時` (`End`); manual window: `完整波形` (zoom to the loaded history or files) |
| view | segmented `W` `S` `G` `O` = wave, spectra, spectrogram, particle motion for the selected rows, or all rows when none is selected; a scope button `全部` / `已選 n`; mixed = none pressed |
| filter | menu: 不濾波, 高通 1 Hz, 高通 2 Hz, 帶通 1–10 Hz, 帶通 2–8 Hz, 帶通 0.5–5 Hz, 低通 5 Hz, 自訂… (corners, order, zero phase). The label shows the active filter; `F` toggles between none and the last filter. With spectrogram rows, the dB and palette control follows |
| pick (manual) | `P` `S` arm a **one-shot** placement (crosshair, `Esc` disarms); then, as its own part, `自動挑選`, auto-pick over the current rows and window: the review desk's primary action, always solid accent and always on the line (never in `⋯`), a spinner while it runs, its reason as the tooltip while it cannot; starting it shows 地圖 and 4 定位 (see *Right column, manual window*) |
| display | `挑選 ▾` (show the current event's picks or all), `排序 ▾` (測站代碼, 震央距離 (needs an origin), P 到時) |
| rows | row height `−` `自動` or `n px` `+` (48–360 px, step 16, presets; `display.row_height_px`), channel preset menu `通道 (n) ▾` |
| legend | `P` `S` `未關聯` `理論 P` `理論 S` drawn as on the rows (see *Phase colours*), always, in both windows (the monitor wall draws its live picks without a workspace event) |
| overflow | `⋯` (`data-toolbar-more`): the groups that do not fit, in the same order |

What does not fit moves into `⋯` from the least essential end. The time group, `自動挑選`
(review desk, once data is loaded) and `⋯` always stay: `自動挑選` sits right after `P` `S`,
and in the same place, after time and live / fit, when `P` `S` wait in `⋯`; it is placed
before any group, with its label while that fits beside time and `⋯`, else as its icon alone
(its name stays its accessible name). The other groups keep this priority, most essential
first (`TOOLBAR_PRIORITY` in `src/wave/toolbarFit.ts`): live / fit, `P` `S`, filter, view, the
spectrogram's dB, `挑選 ▾`, `排序 ▾`, row height, channels, legend. From the first group that does not fit, it and every
less essential one move. A `ResizeObserver` on the line and on each group measures them on
resize and on content change only (`src/wave/useToolbarFit.ts`); a group in `⋯` keeps its last
measured width. When even the time group, `⋯` and `自動挑選` as its icon do not fit, the span
label truncates. In `⋯`, each group is a menu entry with the same action, state and `data-*`
selector (`src/wave/toolbarGroups.tsx`): view and `P` `S` as radio items, filter, `挑選`, `排序` and
row height as submenus, the spectrogram's dB and the channel presets as entries that open
their popover at `⋯`, the legend as a footer. When everything fits there is nothing to open: `⋯` is hidden and
keeps its room, so the line does not move when a group starts to wait in it. The 自動定位中 status takes the room the controls leave and is left out otherwise. Keys
work the same whether their control is on the line or in `⋯` (they act through the pane).
At 1280 px the live window keeps time, 即時, view, filter and `挑選 ▾` on the line; the review
desk, between both open panels, keeps time, 完整波形, filter, `P` `S` and `自動挑選`. At 900 px
the review desk keeps time, `自動挑選` as its icon and `⋯`, the span label truncated.

**Alert banner (live window).** Under the toolbar, the newest monitor alert stays until the
user deals with it: `ML 5.1 自動定位 花蓮縣秀林鄉 深 22 km 03:43:50`, `+n` when more wait, then
審閱 ⏎, 地圖 and ✕ (`src/shell/MonitorAlerts.tsx`, `src/monitor/banner.ts`). 審閱, or Enter
while the banner has focus, hands the event to the review desk (`reviewEvent` with its id,
origin time and the stations of the monitor's picks for it) and dismisses the alert; ✕
dismisses it; either way the next newest shows. 地圖 switches the left panel to 地圖 and flies
to the epicentre, and keeps the banner. The text follows the engine's latest `auto_events`
entry for the event (a withdrawal adds 撤銷). It fades in over 150 ms; nothing else moves.

**Rows.** A 112 px label column: the channel health bar, station (mono; `--danger` on a failure
or QC issue), channel (`--dim`), a `QC` badge, a spinner while a job reads the row; second line
`rate Hz · ±scale`, plus a custom spectrogram window and the coverage caption (`載入中`,
`無資料`, `失敗`). Selected rows: 2 px accent bar and a raised label. Rows share the pane height,
at least 48 px each (then the pane scrolls), unless a fixed row height is set. Dragging a
label's bottom edge resizes the rows (a double-click resets), dragging a label reorders it, and
a double-click on a label opens a helicorder window for that channel. In the live window a
row whose newest sample is older than the monitor's live grace window (180 s,
`LIVE_CHANNEL_GRACE_S`, from the frame row's `latency_s`) says so at its right end:
`⚠ 延遲 242 s` in `--warn`. Ordinary SeedLink latency (the TW BH rows run about 45–75 s) is not
marked.

**Mouse on the plot:**

| input | action |
|---|---|
| hover | crosshair across **all** rows at the pointer time; readout in the status bar; the pick marker within 8 px is highlighted (the one the pick keys act on) |
| click (no drag) | selects that row (`⌘` toggles, `⇧` extends); on a pick marker selects the pick; with `P`/`S` armed (manual) places the pick instead |
| left-drag on empty plot | **box zoom**: a translucent band; release zooms to it if ≥ 0.5 s and ≥ 4 px; `Esc` cancels. Pushes history |
| left-drag on a pick marker (manual, ≤ 8 px) | moves the pick (live preview), release sends `move_pick` |
| `⌥`-drag or middle-drag | pans time |
| horizontal wheel, `⇧`+wheel, trackpad swipe | pans time |
| `⌘`/Ctrl+wheel, trackpad pinch | zooms around the pointer |
| vertical wheel | scrolls rows |
| right-click on a row | 頻道詳情…, 通道設定…, 檢視 ▸ (W S G O), 套用此檢視至全部通道, 在此標 P / 在此標 S (manual) or 在手動模式分析此時段… (live), 上移, 下移, 進階地動與震度分析（新視窗）, 在連續記錄圖顯示, 在地圖上顯示, 移除此列 |
| right-click on a pick marker (manual) | 相 ▸ P / S, 極性 ▸, 權重 ▸, 加入目前事件, 移出事件, 切換到事件 #n, 刪除挑選 |

Time actions (pan, zoom, box zoom, back, go to) apply to the whole pane: all rows share one
time axis. A fixed window may end past now only while it is being dragged; release clamps it
so it never ends in the future. Spectra and particle-motion rows have no time axis: drag, box
zoom and pick placement do nothing on them.

**Live.** The live window follows now with the chosen span. Any navigation to the past (pan,
box zoom, back, opening an event, a pick-table click) switches to a fixed window and the live
control becomes `回到即時`. Nothing else leaves live.

**History.** Every window change made by navigation pushes the previous window (max 50).
`⟲` / `Backspace` pops it. `回到即時` also pushes, so Backspace returns to the fixed window.

**Picks on rows.** P/S lines with a label box at the top (`P▲`, `S`, a weight above 0 as a
suffix, e.g. `P▲2`). Picks belong to a station: they show on every row of that station, the
label filled on the channel the pick was made on and outlined on the others. Theoretical
arrivals from the origin are dashed in their own colours, teal P and pink S (current event
only); when `origin_stale` they are drawn at 30% opacity. See *Phase colours*, and
*Workspace* for other events' and unassociated picks.

**Job bar.** 24 px: stage, `done / total` and % when the total is known, Cancel, and the
shared 3 px progress bar (`components/ProgressBar.tsx`, also the review desk's scope chip and
the history fetch) that shows the engine's real fraction (the track's opacity pulse only when
the total is unknown; no spinner beside it). The final message
stays in the event panel; the bar itself collapses after 3 s. When the workspace has several
located events, a strip of them follows under the toolbar.

**Read heads (true scan).** While a job runs, the plot shows what the engine is really
reading, never a decorative sweep. The engine reports one entry per station in
`progress.rows` (`waiting`, `running`, `done`, `failed`, and for running PhaseNet picking
`t`, the end of the last window the picker has finished). On every row of that station:
- `waiting`: the row is dimmed to 70%.
- `running` with `t`: the part up to `t` is at full brightness, the rest stays dimmed,
  and a 1 px accent line marks `t`. Stations are picked in parallel, so several heads
  move at once, each at its own real position, in steps of the windows actually done.
- `running` without `t` (a row without a time axis: spectra, particle motion): full
  brightness, a spinner in the label.
- `done`: full brightness, no line. `failed`: the row stays dimmed (nothing was read),
  the label turns `--danger`, tooltip = error.
Rows of stations the job does not touch stay dimmed. Stages without a station or time
position (association, location, magnitudes: `qn-magnitude` measures every station in
one call) show no heads; loading shows its truth through the coverage hatching. Nothing
moves that the engine did not report: a head slides 120 ms to a new notice's position
in a fixed window, never while live or while the view pans or zooms, and not at all
under `prefers-reduced-motion`. In the live window each auto-monitor cycle draws the same
heads from the engine's `monitor_scan` notice, without row spinners; the timed sweep that
used to follow a cycle was removed in `6a0b6e2`.

### Right column, live window: one 事件 column

No tabs (UI redesign phase 6z; `RightColumn` in `src/panes/RightColumn.tsx`). Top to
bottom:
- **Header (30 px):** `事件`, the segmented filter `自動 n │ 目錄 n │ 已存 n`
  (`EventGroupFilter`, `src/shell/EventsTab.tsx`; every group always listed with its row
  count; a failed group carries ✕; 自動 carries the unread count while its list is not shown),
  and the fold chevron. The chosen group is the page's own (not stored) and changes only on a
  click; it outlives a fold.
- **Error lines:** `✕ 目錄：<failure> [重試]` for each failed group other than the shown one
  (the catalogue fetch, with Retry; the monitor in its error state, with its text), so a
  failure shows without opening anything. The shown group says it in its own header.
- **The chosen group's header and list** (`LiveEventLists`), each with an empty state:
  *自動*, the monitor's events, newest first: magnitude badge, time, place, depth, quality,
  picks, status chip (`更新中 r3`, `定案`, `撤銷`), an unread dot, share and delete buttons;
  the monitor state (and its error) and an open-folder button in the header; empty:
  `尚無自動事件`, plus a hint and 開始 while the monitor is stopped. *目錄*: catalogue source
  and refresh, then the status line (fetched-at, or the failure with Retry), then the rows.
  *已存*: the event folder path, open folder, refresh, the rows. A click opens the event
  (read-only) and points the map's camera at its epicentre (`focusMap`); the left panel keeps
  its tab and fold, and 地圖 shows the epicentre when the user opens it (phase 7e1). Only an
  explicit map action switches to 地圖 (`showOnMap`: the alert banner's 地圖, the station and
  row menus). `Enter` on the open event's row reviews it. An 自動 row whose event a saved
  event was reviewed from shows `✓ 已審閱` in `--ok` (the saved event's `session.source`,
  listed in `saved_events`).
- **Summary card** (`src/panes/EventSummaryCard.tsx`, `data-event-summary`), always in its
  place: with no event open, `點一下列表中的事件即可查看摘要`. Otherwise the magnitude, the
  status (`更新中 r3` / `定案` / `撤銷` from the monitor's row; `目錄` or `已存` for the
  others), time, place, depth,
  quality, picks/stations, the engine's last message, `⋯` (在手動模式重新分析, 儲存, 匯出 ▸,
  分享定位圖片…, 開啟已儲存…, which shows the 已存 group), `✕` (退出事件: back to live), `審閱 ⏎`
  (the review hand-off, see *Windows*) and `▸ 詳情`, which unfolds the event pane's read-only
  cards: 概覽 (state chip, origin card, magnitudes, focal mechanism, waveform fit, location
  details), 挑選 and 到時. `▸ 詳情` stays as the user left it from one event to the next.

### Right column, manual window: the review inspector

No tabs (`RightColumn` in `src/panes/RightColumn.tsx`, `src/panes/EventPane.tsx`,
docs/UI_REDESIGN.md 3.2). It starts folded; the user, a review hand-off or 自動挑選 (below)
unfolds it, and only the user folds it.

- **Header** (30 px): state chip (`空白`; `未儲存`, muted, for an event never saved and not
  changed; `未儲存 ●` once changed; `已儲存` with the file name), a `‹ #n/m ›` switcher when
  the workspace has several events (its `#n/m` unfolds the event lists),
  `退出事件` when the event came from a source or replaced the rows (a new empty event), `⋯`
  (新事件, 儲存, 匯出 ▸ HYPO71 / QuakeML / JSON, 分享定位圖片…, 開啟已儲存…, which
  unfolds the event lists, 移除事件（挑選改為未關聯）, 移除事件與挑選, 清空工作區) and the
  fold chevron.
- Under it `定位中…` while a location runs, or the locate prerequisite
  before the first location; then the engine's last message.
- **Four numbered sections**, always all there and in this order, each folding by its
  header (a button in an `h3`, `aria-expanded`):
  - *1 摘要*: the origin card (magnitude, quality, time, lat/lon, depth, RMS, GAP, P/S
    counts and stations; map, copy, share; the catalogue reference), or `尚未定位`;
  - *2 規模*: `加入全球測站`, the magnitude table, focal mechanism and waveform fit. No
    button, menu item or shortcut measures the magnitudes: the desk measures the current
    event's by itself whenever their inputs change
    (`crates/qn-engine/src/service/magnitude_due.rs`). A location measures them in its own
    pass; any other change of the origin (undo, redo, an event opened, loaded or made
    current) or of the picks (Mpd reads the P picks), of the scope stations' responses (a
    response file kept 臨時 or 保存, FDSN responses cached, an epoch deleted: every engine
    gets `RefreshResponses`) or of the scope's data (a history fetch over the data held,
    files added) starts the magnitude job once no job waits or runs and the inputs have
    stayed unchanged for 1 s (`EngineConfig::magnitude_settle`); while the origin is stale
    and the picks allow a location, 7 s (`magnitude_relocate_settle`), past the automatic
    relocation, whose own pass then takes the run's place. The run locks nothing: picks,
    origin edits, undo and redo, switching events, 自動挑選 and 重新定位 stay available, and
    *2 規模* shows the engine's stage while it waits for its data or measures (the view's
    `measuring`, not `pending`; no job bar). It reads a snapshot of its inputs (the origin
    and its model, the picks, a generation counting the scope's response and data changes)
    and applies its result only when they still hold, before its job starts and when it
    ends; otherwise the result is dropped and it runs once more with the latest state.
    Switching events drops it at once; a job that locks (a location, auto-pick, 加入全球測站,
    the distant stations' picking) supersedes it, and a location measures the magnitudes
    in its own pass. Changes coalesce: however many come before the run, or while it runs,
    make one run more, with the latest state. Without an origin nothing runs; cancelling a
    job drops the run until the next change; a run that finds no samples keeps the
    magnitudes the event has. 加入全球測站 measures them
    itself, and the spans the magnitude job fetches for itself are part of that run, not a
    change. The run keeps the message it started under (a location's or 加入全球測站's
    note), and an event measured to the values it holds stays saved. The desk has no
    magnitude settings (`MagnitudeConfig::default`); a live window's events keep the
    monitor's real-time magnitudes. `加入全球測站` (`add_global_stations`) asks the FDSN station services in order
    (the session's FDSN sources, the desk's last history service, the enabled sources in
    the settings, each once) until one lists global broadband verticals (IU, II, IC, CU,
    GT; BHZ, else HHZ) operating at the origin time 2°–100° away, keeps one station of
    those within 5 km of each other (the higher network, a regular code over an `X`
    test code), takes at most 30 spread over 12 azimuth bins
    (`crates/qn-engine/src/global_stations.rs`), fetches each one's teleseismic span and
    response and adds those with data to the scope. Then the added stations are picked round
    their AK135 P (`far_picking`, counted in stations; `crates/qn-engine/src/service/far_picks.rs`):
    at least 1000 km away the guided onset picker (`qn_picker::guided`: a Maeda AIC onset on
    the 0.5–2 Hz vertical within ±20 s of the predicted P, kept when its SNR is at least 4 and
    it lies within 10 s of it; weight from the SNR, no polarity), nearer PhaseNet's strongest
    P within 20 s; every predicted P first moved by the guided stations' common shift (the
    median offset of their onsets read within ±45 s: the origin's own errors, its origin
    time first, shift them all alike). The picks join the event directly as automatic picks pending review (not
    through the associator, whose tables reach 900 km, 2500 km beyond its box; a manual pick of the phase at the
    station stays), the event is relocated (*4 定位*'s model last used, else the bundled
    regional model of its origin, else the default; from its start, else its origin). Once
    located, the distant stations still without a P are picked once more round the new
    origin's AK135 P (`far_repicking`, counted in stations), each first moved by the median
    offset of the distant P picks in hand (by the stations' own common shift without three),
    with the same picker and gates; a pick is added only where the station has no P, so none
    is replaced or moved, and when one is read the event is located once more. There is
    never a third pass. Then the magnitudes are computed, with the note
    `已加入 n 個全球測站（a°–b°），方位涵蓋 k/12；m 站讀到 P 波，已重新定位（model）` (after a second
    pass that read some: `m 站讀到 P 波，其中 j 站是依新震源再挑一次讀到的，已重新定位（model）`).
    Without any onset nothing is relocated: the magnitudes alone, with
    `已加入 n 個全球測站…`. It is
    refused, with the reason as its tooltip, without an origin, while a job runs, without
    an FDSN station service (a desk of imported files and no FDSN source) and once every
    station listed is in the scope; after a location in a global table *4 定位* offers it
    too. A desk's magnitude job (after a location, or when its inputs change) first
    fetches, from its last history service, the part of each distant station's teleseismic
    span its records lack, counted in the loading progress; a desk of imported files reads what the files hold;
  - *3 挑選 n*: the picks table (scrolls inside, at most half the window high) with undo
    and redo, and `未關聯挑選 n 筆` under it;
  - *4 定位*: the velocity model (station terms, 3-D tables), `重新定位`, the stale banner
    `挑選已變更，結果可能過時`, the location details and the arrivals. A pick edit still
    relocates by itself, but only after the locate inputs (picks, model, station terms) have
    stayed unchanged for 5 s: every edit starts the wait again (`LOCATE_SETTLE_MS`,
    `src/event/autoLocate.ts`), never while a job runs, and never twice for the same inputs
    (not even after a failed locate). The banner says what really happens: while the
    picks allow a location, `5 秒後自動重新定位` counting down whole seconds to the real
    deadline (no spinner: nothing runs yet), then `定位中…` with a spinner only while the
    engine's locate job runs. Before the first location (first picks, auto-pick) the
    section shows the same, as `5 秒後自動定位`, where the location will be.
    `重新定位` locates at once and ends the wait. When the picks include arrivals at least
    1000 km from the start's epicentre (teleseismic P; `qn_pipeline::locate::far_picks`), the
    location is global-style for every candidate: no HYPO71 distance taper (XNEAR/XFAR) and
    no regional window, each arrival weighted by its pick alone; a regional model times the
    stations within 1000 km and AK135 those beyond, in its locate and its misfit, so every
    candidate scores the same picks (the 0.9× rules still decide), and the validity box and
    the other regions' models are judged on the stations within 1000 km. The note names the
    models: `以 X（1000 km 外用 AK135） 定位，含 n 筆 1000 km 外的到時…`, or the usual note when
    another region's model or AK135 was kept. Without such picks nothing changes.
- **Event lists** (`事件清單`, unnumbered, folding like a section, folded in a new manual
  window): at the foot of the column with their own scrolling (at most 40% of the window
  high), under the sections, which scroll together above. First the workspace's event list
  (`n 個事件` with `‹ ›`, `+` and `⋯` ▸ 清空工作區; shown with two events or unassociated picks),
  then `src/shell/EventsTab.tsx`: *本次偵測*, the located events of the loaded data (a click
  selects the event and moves the waves to it); *目錄* (catalogue source, refresh, fetched-at,
  failure with Retry; a click sets the 資料 tab's history query, see *Left panel*) and
  *已儲存* (event folder path, open folder, refresh; a click opens the event), both folded
  until opened. A row click also points the map's camera at its event and leaves the left
  panel alone (phase 7e1).
- **One column** (`src/panes/reviewLayout.ts`, docs/UI_REDESIGN.md decision 10): at every
  window width the four sections stand one under another in one column that scrolls, in
  the order above, at the stored `rightWidthPx`; there are no side-by-side columns.
- **Folds**: the workspace's `eventPanel.open` (`summary`, `picks`, `locate`, `magnitude`,
  and `events` for the lists), per window; no pick, location or job changes them.
- **自動挑選 switches the desk** (docs/UI_REDESIGN.md decision 7): when this window sends
  `auto_pick` (the toolbar's button or its `⋯` entry, after the manual-pick confirmation
  when there is one), the left panel unfolds on 地圖 and the column unfolds with 4 定位 open
  and scrolled into view in the sections' scrolling; the other sections and the event lists
  keep their folds (`showAutoPickLayout`, `src/state/workspace.ts`, applied as the command
  goes in `useEventActions`, `src/state/provider.tsx`). The inspector scrolls on its
  one-shot `inspectorReveal` request and clears it, so a later fold and unfold does not
  scroll again. It happens when the command is sent, not when the job ends: the picks, the
  location and the magnitudes that follow switch nothing, nor does a cancelled
  confirmation. The live window and the monitor never send `auto_pick`.

### Status bar

22 px, mono 11 px. Left: the cursor readout (time in the display zone with ms, NSLC, value in
`counts`, or `Hz dB` on spectrograms and `x y` on spectra or particle rows), then `S−P x s ≈
y km` when the hovered row's station has both picks (Vp 6.0, Vp/Vs 1.73), then the event
summary (`ML 3.3 · 23.85N 121.60E 12.0 km · B`; `—` when none). Right: `⚠ n` in `--danger`
(opens the log window), then in the live window `n 封包/秒` and `延遲 t`, in a manual window
`已載入 n 檔 · m 頻道`, the history progress (stage, %, ETA), `歷史波形 · m 頻道` once a fetch
has landed, or `尚未撈取歷史波形`; then the local
clock (hidden when the zone is UTC), the UTC clock and the NTP LED.

### Modals (one at a time)

- **Settings** (`⚙`, `⌘,`; `?` opens it on 快捷鍵): about 960 × 720, at most 94vw × 90vh
  (`xl` in `components/ui/dialog.tsx`), tabs 一般, 資料來源, 儀器響應, 顯示與波形, 自動監測,
  Discord 通知, 時間與網路, 快捷鍵, 備份, 關於與更新. Form tabs stop at 640 px; lists and tables
  (資料來源, 儀器響應, 快捷鍵, 備份) use the pane's width. 儀器響應 is the instrument-response
  database (`src/shell/ResponsesSettings.tsx`). Discord 通知 edits the `discord` section
  (`src/shell/DiscordSettings.tsx`): up to five webhooks (name, URL masked with a reveal
  toggle, enabled, threshold, 測試, delete), the update mode and the report image's theme.
- **Confirm discard**: `事件 #n 有未儲存的變更。` with `儲存後繼續` (accent), `捨棄`, `取消`. Used
  by `remove_event` on a `dirty` event and by `clear_workspace` when any event is `dirty`.
- **Confirm auto-pick** (when manual picks exist), **delete an automatic event**, **share
  report**.
- **Channel details** (row menu 頻道詳情…): the row's channel over the time range it showed.
- While one modal is open, another does not open over it or replace it (`openModal` in
  `src/state/workspace.ts`).
- Outside this rule today: the channel settings popover, `ServerStationsModal` and the
  analysis window's share and 儀器響應 dialogs.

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
  - `source` (manual / automatic), `method` (`auto`, `manual`), `probability`;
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

**Auto-pick** (`auto_pick{channels, t0, t1}`; PhaseNet picks the window, the guided onset picker the distant stations in step 7; the engine adds
every component of each instrument). Stages: `loading`, `model`, `picking` (read heads), `associating`,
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
   Beyond the grid's box, an out-of-network grid out to 1100 km from the nearest station
   finds earthquakes the network sees from one side (at least 6 P sites, stricter gates,
   located as the desk locates such an event: the regional model within 1000 km, AK135
   beyond), live and desk alike (`docs/ASSOCIATION.md`, "Out-of-network earthquakes").
5. *Magnitudes* for every new or relocated unedited event. `progress` counts events.
6. Picks that no event took stay **unassociated**. Nothing is thrown away.
7. *Distant stations*: when the current event then has an origin, its scope verticals at
   least 1000 km from the epicentre are picked round their AK135 P by the guided onset
   picker (`far_picking`, as 加入全球測站 picks them; their P may lie beyond the window, so
   those records load first), the picks join the event as automatic picks, it is
   relocated, the stations still without a P are picked once more round the new origin
   (`far_repicking`, relocated once more when one reads a P, as 加入全球測站 does), and its
   magnitudes computed: `n 個遠方測站讀到 P 波，已重新定位（model）` (after such a second pass
   `…，其中 j 站是依新震源再挑一次讀到的，…`). Without any onset the message stays the
   auto-pick's.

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
  - The current event's picks in their phase colours (P blue, S purple; see *Phase colours*).
  - Another event's picks keep their phase colour at 45% opacity, with the event number
    in the label (`P·2`).
  - An unassociated pick is a grey dashed line labelled `P?` / `S?`; its tooltip shows the
    method and probability.
  - The toolbar 挑選 ▸ 顯示 switches between 目前事件 and 全部 (default 全部, persisted).
  - Theoretical arrivals are drawn for the current event only.
- *Event panel*. An event list (`n 個事件`, first in the review inspector's event lists, and
  the `‹ #n/m ›` switcher in its header, see *Layout*):
  - rows `#n`, origin time, ML, depth, quality, picks/stations, and chips (`未定位`,
    `過期`, `未儲存 ●`, `目錄`, `自動`). The current event's row carries the accent bar;
  - clicking a row sends `select_event`;
  - row menu: 移除事件（挑選改為未關聯）, 移除事件與挑選;
  - header: `+` (`new_event`) and `⋯` ▸ 清空工作區;
  - under 3 挑選, `未關聯挑選 18 筆` unfolds a table (station, phase, time, method,
    probability, and `加入目前事件` per row).

  3 挑選 lists the current event's picks.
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
other connection. Every station with a live vertical is a monitor station: its instrument
with the most horizontals, or its vertical alone (picked for P only, as the desk does).

**Cycle** (every `step` = 15 s, one at a time on its own worker thread; a cycle that
overruns delays the next one and the delay is reported, never hidden):

1. *Pick.* For each instrument (grouping as auto-pick), PhaseNet runs over the new
   contiguous data since its cursor, starting 30 s before the cursor so that every
   arrival is seen whole by one window. The end is the earliest end of its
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
- Fewer than 4 live stations sets the state to `no_data`, with the count.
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
- *事件 column* (live right column): its 自動 group, newest first (see *Layout*):
  - each row shows a magnitude badge, local time, place or lat/lon, depth, quality, and
    a status chip (`更新中 r3` / `定案` / `撤銷`);
  - a row that arrived since the group was last shown carries an unread dot, and while
    another group is shown the filter's 自動 carries the unread count;
  - a click adds the event to the workspace as the current event (or selects it when it
    is already there), with its picks and its stations as wave rows, and shows its
    epicentre on 地圖. Saving it, here or in the review desk, writes a normal saved event;
    the automatic file is left as it is.
- *Map*: automatic events of the last 24 h are drawn as circles sized by magnitude. The
  newest event is drawn in accent, final ones solid, open ones outlined, withdrawn ones
  hidden.
- *Notification*: the engine sends `monitor_alert` once per event, when its magnitude
  first reaches the threshold (setting, default 3.0; ML first). An event without a
  magnitude or a withdrawn event never alerts, and events read back at startup count as
  already alerted. The live window shows the alert banner on top of the wave pane (see
  *Wave pane*), kept until dismissed or reviewed; inside Tauri it also raises a system
  notification when permitted (title `ML 3.4 自動定位`, body `23.85°N 121.60°E · 深 12 km ·
  03:43:20`, the place name instead of lat/lon when there is one). An optional short tone
  is off by default.
- *Magnitudes*: the monitor wall writes its events' magnitudes one way, type, space, one
  decimal (`ML 3.4`, `magnitudeLabel` in `src/monitor/format.ts`): the 自動 rows, the map
  tips of automatic and workspace events, the alert banner and notification, the status
  bar's event summary and the multi-event strip. Catalogue rows and tips still write
  `M4.6` / `ML4.6` (`magnitudeText` in `src/event/format.ts`).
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

Keys are ignored while focus is in an input (`Esc` there blurs it). `⌘` = Cmd on macOS, Ctrl
elsewhere. One listener per window (`src/state/GlobalKeys.tsx`) handles the global keys, then
hands the key to the active pane: the wave pane in the live and manual windows
(`waveKeyAction` in `src/wave/keys.ts`, run by `src/panes/WavePane.tsx`), the helicorder in a
helicorder window. While a modal is open only `Esc` works; while a menu is open the menu keeps
its keys. The *window* column says where a key acts; elsewhere it does nothing.

| key | scope | window | action |
|---|---|---|---|
| `⌘Z` / `⇧⌘Z` (also `⌘Y`) | global | manual | undo / redo event edits (picks **and** the origin and magnitudes they had) |
| `⌘S` | global | live, manual | save the current event |
| `⌘N` | global | manual | new empty event in the workspace, made current |
| `⌘G` | global | live, manual | open the 跳到時間 field |
| `⌘,` | global | live, manual | Settings |
| `?` | global | live, manual | Settings on its 快捷鍵 tab |
| `Esc` | global | live, manual | innermost first: close menu or modal → cancel a drag → disarm P/S → clear row and pick selection |
| `←` `→` | wave | live, manual | pan 20% |
| `=` (`+`) / `-` (`_`) | wave | live, manual | zoom in / out ×2 around the centre |
| `Backspace` | wave | live, manual | back in history |
| `End` | wave | live | back to live |
| `W` `.` `G` `O` (also `,` `/` `;`) | wave | live, manual | view type of the selected rows, or all rows when none is selected (Swarm keys; `S` is pick-S, so spectra is `.`) |
| `F` | wave | live, manual | filter on/off |
| `P` / `S` | wave | manual | place P / S at the pointer (row and time under it) |
| `C` `D` `N` | wave | manual | polarity compression (up) / dilatation (down) / unknown of the hovered or selected pick (HYPO71 C/D) |
| `0`–`4` | wave | manual | weight of the hovered or selected pick |
| `[` `]` / `{` `}` | wave | manual | move the hovered or selected pick by −/+ 0.05 s / −/+ 0.2 s |
| `A` / `U` | wave | manual | associate the hovered or selected pick with the current event / make it unassociated |
| `X`, `Delete` | wave | manual | delete the hovered or selected pick |
| `↑` / `↓` | wave | live, manual | select the previous / next row |
| `⌘A` | wave | live, manual | select all rows |
| `←` `→` / `End` | helicorder | helicorder | scroll a quarter span / back to now |

**Focus.** Tab reaches every top-bar control in order, WebKit included (a plain `<button>`
there needs `tabIndex={0}`; the shared `Button` and base-ui triggers already have it). Tab
strips are `Tabs` (`src/components/ui/tabs.tsx`: `tablist`, `tab`, `tabpanel`): the side
panels' bars, the Settings nav and the 資料 tab's 歷史 │ 檔案 (the review inspector's
sections fold by their header buttons instead); the arrow keys
select the next tab (`↑` `↓` in the vertical Settings nav) and show its panel. Single-choice
button groups are `Segmented` (`src/components/ui/segmented.tsx`: toggle buttons with
`aria-pressed`, one Tab stop): the arrow keys move focus, `Space` or `Enter` presses. Both
keep their arrow keys from the wave pane. The filter menu's choices are menu radio items.

Every key above except `Esc`, `0`–`4` and `[` `]` `{` `}` can be rebound in Settings → 快捷鍵:
the defaults are `BINDINGS` in `src/state/keybindings.ts`, and the overrides are the store's
`keybindings` section (`KeybindingsSettings` in `crates/qn-engine/src/config.rs`; the engine
checks only its size, the app drops unknown ids and invalid combinations). The key acts on the
pick under the pointer first, then on the selected pick.

## Frontend state

Settings live in the engine's store (`quakeneko.db`, docs/STATE.md 3.3), never in the
page. Each webview has:

- **One notice hub** (`src/state/hub.ts`): the webview's only `subscribeEvents` call,
  fanned out to listeners.
- **One config mirror** (`src/state/config.ts`): the engine's latest `ConfigView`, read
  with `useSection(name)`. Writers send `config_command` (`set`, `channel_prefs_set`, the
  source and subscription commands) and draw what the next `config` notice carries; the
  page keeps no copy. `localStorage` `qn.boot.v1` caches `general`, the density and the
  main window's layout for the first paint only, until the engine's view arrives.
- **One workspace store** (`src/state/workspace.ts`, React context +
  `useSyncExternalStore`): page state that is neither engine output nor a setting. Engine
  output stays in the notice reducers (`src/engine/session.ts`, `src/state/page.ts`).

Fields marked (W) are the main window's `workspace` section (docs/SETTINGS_FORMAT.md
4.12). The window loads it with `get{include: ["workspace"]}` and saves each change with
`set{workspace}`, 1 s after the last one (`src/state/layout.ts`); other windows never
persist. Each save carries the `workspace` revision of the last load or save
(`base_revision`); the engine refuses it when another window's import replaced the
layout meanwhile, and the window loads the layout again. Preferences every window shares
(locate model, row height, spectrogram, map base and layers, theme, locale,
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
left: { tab; collapsed }                            // (W) tab "data" (資料) only in the review desk
eventPanel: { tab; collapsed; open: { summary; picks; locate; magnitude; events } }  // (W)
leftWidthPx: number; rightWidthPx: number           // (W) side column widths, CSS px
heli: { nslc; follow; line_s; span_h; end; filter; kind }          // (W except end)
autoSeen: Record<id, revision>                      // (W)
cursor: { t: number; nslc: string | null } | null   // shared crosshair and readout
selectedPick: string | null
logSeen: number                                     // per window: problemCount when the log was opened
modal: null | settings | shortcuts | confirm | confirm_autopick | delete_auto | share_report
     | channel_details
mapFocus: { lat; lon; seq } | { reset: true; seq } | null
inspectorReveal: { section; seq } | null            // one-shot: the inspector scrolls a section into view, then clears it
```

Panes read the store and the session through hooks (`useWorkspace`, `useSessionSelector`,
`useEngine`, `useSection`) and take no props from `App.tsx` (the wave pane only `compact`).
`App.tsx` only hands the panes to `AppShell`.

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
  Their `session` object also holds `source` (`{"kind": "auto", "id": …}`), the automatic
  event an event opened from the monitor was reviewed from, kept through edits, saves and
  reopening; `saved_events` lists it with each file, beside the epicentre (`lat`, `lon`).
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
- wave pane without rows: a line pointing to the left panel's component chips and the map's
  stations (`waves.empty`).
- helicorder without channel: `選一個頻道。`
- review desk with nothing loaded: `手動分析模式` and
  `在左側「資料」查詢歷史波形，或直接匯入／拖放本機 MiniSEED、SAC、SEG-Y、TXT、CSV 檔案。`; while
  fetching, the history progress instead (stage, a bar at the real fraction, `42% (5/12)`
  and the ETA).
- event panel without picks: a hint in 3 挑選 (review desk). In the live window the summary
  card's place reads `點一下列表中的事件即可查看摘要` until an event is open, and an empty 自動
  group reads `尚無自動事件` (with a hint and 開始 while the monitor is stopped).
Failures use `--danger` with the engine's message and the Retry or Refresh control next
to them. Coverage captions (`載入中`, `無資料`, `失敗`) that do not fit their gap are
shown in the row label's second line instead of being dropped.
