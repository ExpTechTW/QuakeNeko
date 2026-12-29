# QuakeNeko desktop: design

How the user interface in `apps/desktop/src` looks and behaves, and why. Read it before you change a
window, a panel, a colour or a key.

The page only displays: it sends intents and draws what Rust returns
([ARCHITECTURE.md](ARCHITECTURE.md)). Three subjects have their own document:

- who owns a setting and how it reaches every window: [STATE.md](STATE.md);
- the rules for every chart: [CHARTS.md](CHARTS.md);
- how picks, locations, magnitudes and intensities are computed: [SEISMOLOGY.md](SEISMOLOGY.md) and,
  for automatic events, [ASSOCIATION.md](ASSOCIATION.md).

Labels are quoted in Traditional Chinese (`src/i18n/locales/zh-TW.json`). File paths without a root
are relative to `apps/desktop/`.

The model is USGS Swarm: a data chooser, a wave clipboard, a helicorder, a map and an event. Swarm's
keys are kept where they do not clash.

## Principles

Code cites these by number. Do not renumber them.

1. **No modes inside a window.** The wave pane either follows now or shows a fixed window, and that
   is the only switch. What can be edited depends on the window, not on a mode: the live window
   shows picks and events, a manual window edits them.
2. **One current event, many in the workspace.** The workspace holds every pick and any number of
   events. Exactly one event is current, possibly an empty one, and the event panel shows it.
   Adding, opening or loading an event never discards anything. Only removing an event, clearing the
   workspace, loading other waveforms or closing the desk does. All but loading ask first when
   unsaved edits would be lost.
3. **Links are visible.** When one pane drives another, the driven state is drawn in the driving
   pane: the wave window is a band on the helicorder, the wave rows are filled station dots on the
   map.
4. **Every action has a visible control.** Keys and context menus are shortcuts. A context menu may
   repeat an action for the thing under the pointer; otherwise a control lives in one place.
5. **Nothing reorganises itself.** Panels, tabs, folds and selections change only when the user
   changes them. A result never switches a view: a finished location moves the map's camera, but
   地圖 is shown when the user opens it. Four actions of the user do rearrange the review desk: a
   [review hand-off](#review-hand-off) and starting [自動挑選](#自動挑選-changes-the-layout), which are
   decided exceptions, loading data, which unfolds the left panel, and a click on a catalogue row,
   which shows 資料 and opens the station picker.
6. **Dense and quiet.** Small text, monospaced numbers, 1 px lines, no shadows except on dialogs and
   menus. Colour carries meaning only.
7. **State is always visible, and only true state.** A long task shows its stage and its real
   progress and can be cancelled. No animation suggests progress that was not measured. A disabled
   control says why. An error is shown where it happened, not only in the log.

## Decisions to keep

Choices of the user that a later change could undo by mistake.

| Decision | Reason |
|---|---|
| Picked S is purple. Red is for errors only. | S was red once and could not be told from an error. |
| The four phase marks have four colours, the same in both windows. | A dash alone did not separate a theoretical arrival from a pick. |
| Compact density is the default, and the app never changes density by itself. | It shows the most rows. |
| Progress over the waveforms follows the engine's real position, never a timer. | A sweep on a timer claims work that is not happening. |
| There is no button that computes magnitudes. They are measured again whenever their inputs change. | A button leaves old values on screen until somebody remembers to press it. |
| The review desk relocates by itself 5 s after the last edit; `重新定位` does it at once. | An analyst often edits several picks in a row. Locating on the first edit would run on half of them. |
| ML comes first in headlines, unless it is saturated or doubtful. | It is the scale the user reads local earthquakes in. The rule is in one place, `qn_core::headline_magnitude`; see [Preferred magnitude](SEISMOLOGY.md#preferred-magnitude). |
| The monitor's early wake-up on STA/LTA stays. | It starts a cycle before the timer does. Only *picking* by STA/LTA was removed. See [Auto monitor](#auto-monitor). |
| Two windows, one frame. The live window is not editable. | One person watches while another reviews, on two screens. A single window that edits in place was rejected. |
| The review inspector is one column at every width, with 規模 right under 摘要. | The magnitude is read with the summary. Two columns on wide windows were rejected. |
| `開啟審閱台` and `自動挑選` are always solid accent, and `自動挑選` never moves into `⋯`. | They are each window's key action and were hard to find. |
| `自動挑選` shows 地圖 and 4 定位 when it is pressed, not when it finishes. | The user wants to watch the result arrive. |
| A blank field of the tsunami form shows the value that will be used and why, and the result lists every value with its origin. | Whoever reads a simulation has to see which values nobody filled in. |
| Settings of builds older than the settings store are not imported. A new setting gets a default. | No code has to be kept for formats that no longer exist. |

## Windows

Each window is a webview with its own React tree. `src/main.tsx` picks the page from
`window.__QN_WINDOW_PARAMS__.mode`. The commands in `src-tauri/src/commands/windows.rs` open them.

| Window | Label | Size, smallest size | Engine it talks to |
|---|---|---|---|
| live, the *monitor wall* (監看牆) | `main` | 1280 × 800, 320 × 220 | the live engine: streams, auto monitor, catalogue, clock |
| manual, the *review desk* (審閱台) | `manual-N` | 1200 × 780, 320 × 220 | an engine of its own that never streams |
| helicorder | `helicorder-N` | 1120 × 680, 600 × 380 | the engine of the window that opened it |
| analysis | `analysis-N` | 1280 × 860, 760 × 520 | the engine of the window that opened it |
| tsunami | `tsunami` | 1280 × 860, 960 × 640 | the live engine; one window with a tab for each simulation |
| log | `log` | 940 × 560, 480 × 320 | none; it follows the live window's notices |

Settings is a dialog inside the live and manual windows, not a window.

### Live window

For whoever is on duty. It streams, runs the auto monitor and raises the alerts. It starts with the
default Taiwan BHZ rows on a live 10 min span, 地圖 on the left and the 事件 column on the right.

It shows picks and events but edits none of them. The pick tools, pick keys, pick menu, pick
dragging, `⌘Z` and `⌘N` exist only in a manual window. A review action hands an event to the review
desk, and `開啟審閱台` opens an empty one.

The main window's size and position and its layout are restored at the next start. With 背景運作 on,
closing it hides it to the tray and monitoring goes on.

### Manual window

For the analyst: picks, auto-pick, location, magnitudes, saving and export. Any number can be open.
Each has its own engine and shows only what it loaded:

- a **history fetch**: archived waveforms of chosen stations and a time range;
- **files**: MiniSEED, SAC, SEG-Y / SU, JMA and NIED strong-motion CSV, text formats. They can be
  dropped on the window; see [Dropped files](#dropped-files).

It opens with no rows, 資料 on the left and the right column folded. `open_manual_window` takes
`tab` (`history` or `file`), `t0` and `t1` (a range to fetch) or `event` (a hand-off). A range is
fetched at once when stations are selected; otherwise the station picker opens.

Its layout is not kept. Closing it closes its helicorder and analysis windows and drops its engine,
with everything not saved. With unsaved events it asks first; see [Modals](#modals).

### Review hand-off

One action takes any event to the review desk: `審閱 ⏎` on the alert banner or on the live summary
card, `Enter` on the open event's row, or 在手動模式重新分析 in the card's `⋯`. The code is in
`src/state/review.ts` and `src-tauri/src/review.rs`.

1. The page sends a reference: automatic, catalogue or saved; its id; its origin time; the stations
   of its picks.
2. The newest review desk without unsaved changes takes it and comes to the front. If there is none,
   a new desk opens.
3. The desk unfolds both side panels, with 資料 on the left, and fetches the **review window**:
   origin − 30 s to + 150 s on those stations, or on the stations selected in 資料 when the
   reference has none. The query in 資料 shows this range and these stations until the user changes
   it.
4. When the fetch has landed or failed, the event opens. This order matters: a fetch of another time
   range empties the workspace.
5. The user edits. The location follows the edits, the magnitudes follow the location, `儲存 ⌘S`
   writes the event, and the saved list updates in every window.

A catalogue earthquake brings only its data. The desk keeps its published epicentre and magnitude as
a *reference*: 測站 sorts by distance from it and the role chip shows its magnitude, until the desk
has its own. It is never taken for a located origin.

An event that names no source opens a desk on a time range instead: the review window around its
origin, else the fixed window on screen, else the last span, between 5 min and 1 h.

### Helicorder window

One channel as a drum record. The toolbar has the channel, 跟隨選取列, 每行 (line length, 15 min at
first), 總長 (12 h at first), `◀` `▶` (a quarter of the span), 現在, waveform or spectrogram, and a
filter of its own. A click marks a time window, drawn as a band. A double-click, or 在手動模式分析
{time}, opens a review desk on it. It opens from a double-click on a row label and from
在連續記錄圖顯示 in the row and station menus. Its settings start from the main window's and are not
kept.

### Analysis window

進階地動與震度分析 for one channel and its sister components, opened from the row and station menus.
The engine computes everything (`analyze_channel`); the window draws it.

- **Header:** the station, 三分量合成 or 單分量, the sampling rate; 目前時間窗 │ 全部緩衝 when it
  was opened with a time range; 校準模式 (remove the instrument response, or data already calibrated
  by GDMS); 儀器響應; 分享圖.
- **Body:** a line that says whether the response was removed; a card per intensity scale (CWA 2020,
  CWA before 2020, JMA, LPGM, MMI, CSIS); acceleration, velocity and displacement; PGA, PGV and JMA
  real-time intensity against time; Fourier and response spectra; tabs for LPGM, HVSR and Arias /
  Husid; tables of peaks, engineering parameters, how long each class lasted, and the responses
  used.
- **Without a response** that covers the waveform, the window says so and computes nothing, so that
  no wrong intensity is shown. It offers the 儀器響應 dialog and takes dropped response files.
- It runs again whenever the response library changes, in any window.

What the scales mean and how they are measured: [SEISMOLOGY.md](SEISMOLOGY.md).

### Tsunami window

海嘯模擬 (`src/tsunami/`): one instance, with a tab per simulation. `海嘯模擬` in the top bar opens it
on a blank tab. 海嘯模擬… in the event menu, and the same button on an automatic event, open a tab
filled from that event; an event without an origin has to be located first. While the window is open,
both add a tab to it, or fill the blank one; the same event again goes to its tab as long as that is
neither changed nor started. When the window cannot open, as for an event that was deleted meanwhile,
a dialog says why.

- **Tabs:** the name (or the epicentre), Mw and the state. Closing a tab frees its result, and asks
  first while its run goes on; so does closing the window, for all of them. When the last run ends
  while the question is open, the question goes and the tab or the window stays, with the result. The
  engine keeps the runs and what they were started with, so a page that loads again finds them with
  their forms, however they went. The forms of tabs that were never run are gone.
- **Form**, on the left: 震源; 斷層, one rectangle with its beachball and the choice of nodal plane,
  or a pasted table of several; 模式, the eight models with their country, institute and equations,
  the recommended one with the reason; 網格與計算. The page sends the form 100 ms after a change
  (`tsunami_resolve`) and gets back what every value will be.
- **A blank field** has a dashed frame and shows the value that will be used. A word at every field
  says where its value comes from, and its tooltip says why: 填寫, 事件解算, 推導, 預設, 假設 (with ⚠),
  未填 or 此模式不用. An event's values stand in the fields as text and can be changed; a changed one
  is 填寫. What makes the result doubtful stands in words above the fields it is about.
- **Start:** 開始模擬 is the primary action, with the cells, steps, download and time it will take
  above it. The time is known once the model has run. When it cannot start, the line says what is
  missing. Without the global sea floor nothing can be simulated: when it could not be loaded, the
  foot of the window says so, and a start loads it again. A run shows the values of the form it was
  started with. A form is locked once its run is done; 複製到新分頁修改 makes a new tab from it.
- **While it runs:** stage, count, bar, simulated time and the time left, in hours and minutes. All of
  them are the engine's; nothing moves between two notices. The map shows the newest moment of the
  wave. Runs wait for each other.
- **Map:** the epicentre, the fault (its upper edge thicker) and the areas of the grids, also while
  the form is being filled in. Then the layers 最大波高, 到時, 波場動畫, 最大流速, 海底變動, 初始水位 and
  水深, each with its key; the coast points, zones and tide stations, which the key switches off; the
  value under the pointer. The animation shows a moment only when it has been read, so a slow disk
  makes it slower and skips nothing.
- **Under the map:** 沿岸分區, sorted by any column; 測站波形; 參數, the same list as in the picture;
  診斷. The panel and the form fold.
- `模擬結果，非官方海嘯警報` is always at the foot, and a height class is named by its metres, never
  by the name of a warning.

The colours are in [CHARTS.md](CHARTS.md), section 1.4.

### Log window

One instance, opened by `⚠ n` or `▤`, with two tabs.

- **紀錄:** the entries of the Rust log: level filter with counts, search, automatic scrolling, copy,
  clear, open the log folder.
- **記憶體** (`src/shell/MemoryPage.tsx`): what the app takes, now and at its highest since it
  started; both over the last three hours; and a table of what it goes to, per window, with the
  tsunami simulations on a line of their own, that adds up to the total. Files read in place and the processes that draw the pages stand below it, not in it.
  Bars and lines are neutral, because every free hue has a meaning. It reads again every 2 s while it
  is shown. 複製明細 copies the table as text.

Where the numbers come from: [ARCHITECTURE.md, "Memory"](ARCHITECTURE.md#memory).

### Rules between windows

- A manual window mirrors the live engine's sources, their status and the catalogue.
- Settings, and the list of saved events, are the same in every window. A change shows everywhere.
- Every window follows the language, theme and density, and the tray menu follows the language.
- Only the main window keeps its layout.
- `⚠ n` counts the problems reported since this window last opened the log.

## Visual language

### Tokens

Colours are CSS variables in `src/index.css`. Dark is the default (`:root, .dark`), light is
`.light`. Components use the variables or their Tailwind classes. Canvas, WebGL and the map read
them through `src/lib/tokens.ts`. No component contains a hex colour (`src/lib/hexColors.test.ts`
checks every `.tsx` file); published intensity colours live in `src/lib/intensityScale.ts`, the
basemap's own colours in `src/map/style.ts`.

Contrast is WCAG 2.x on `--panel`. `src/lib/contrast.test.ts` computes it from the stylesheet: text
at least 4.5:1, marks and parts of controls at least 3:1.

| Token | Dark | Light | Use |
|---|---|---|---|
| `--background` | `#0a0c0e` | `#f6f7f8` | the plot and the page |
| `--panel` | `#0f1215` | `#edeff1` | bars, panels, dialogs |
| `--raised` | `#171b20` | `#e2e5e8` | hover, selected rows, menus |
| `--border` | `#252b31` | `#c9ced3` | every 1 px line; decoration only |
| `--input` | `#5a646e` (3.12) | `#7f8891` (3.12) | borders of inputs |
| `--foreground` | `#d6dde4` (13.7) | `#1b2025` (14.2) | text |
| `--muted-foreground` | `#7c8792` (5.13) | `#56606a` (5.56) | labels, secondary text, the neutral status |
| `--dim` | `#525c66` (2.76) | `#8a939c` (2.71) | ticks and disabled text; never text that must be read |
| `--accent` | `#e5a23a` (8.55) | `#8a5806` (5.24) | see below |
| `--accent-foreground` | `#0a0c0e` | `#ffffff` | text on the accent |
| `--live`, `--ok` | `#3ecf7e` (9.33) | `#157a45` (4.67) | connected, live, good; ✓ |
| `--warn` | `#e3c64a` (11.1) | `#7a6000` (5.20) | degraded; ⚠ |
| `--danger` | `#f0564a` (5.49) | `#b42318` (5.70) | failed, or about to be lost; ✕ |
| `--trace` | `#cfe2f3` | `#1b2a38` | waveform ink |

The phase colours are [below](#phase-colours); the chart colours are in
[CHARTS.md](CHARTS.md#11-chart-tokens).

**The accent** means the current selection and the window's one primary action: `開啟審閱台` in the
live window, `自動挑選` in the review desk. It also marks what belongs to the current event (its
star, its ERH circle, the review desk's role chip), what is unread, and the read head. It is never
data and never a status.

The shadcn names in `index.css` are aliases of these tokens. Corners are 3 px, small ones 2 px. A
pressed button and a selected tab are raised, with accent text and a 1 px accent underline.
Transitions take 120 to 150 ms; with `prefers-reduced-motion` every one is cut to 0.01 ms.

### Text

- Text is `-apple-system, "PingFang TC", "Noto Sans TC", sans-serif`; numbers, times and codes are
  `ui-monospace, "SF Mono", Menlo, monospace` with figures of equal width.
- Sizes are the four classes `text-ui-lg`, `text-ui`, `text-ui-sm` and `text-micro`, which follow
  the [density](#density). `src/lib/styleGuards.test.ts` allows a size in pixels only for a few
  headline figures.
- Every string the page shows is in `src/i18n/locales/` in five languages (en, ja, ko, zh-CN, zh-TW)
  with the same keys. `src/i18n/literals.test.ts` and `parity.test.ts` check it. The tray's labels are
  in `src-tauri/src/tray.rs`. The Rust pictures and the Discord posts are in Traditional Chinese only.
- A magnitude is type, space, one decimal, everywhere outside the magnitude table: `ML 3.4`, or `Mw
  ≥6.6` for a lower bound (`magnitudeLabel` in `src/monitor/format.ts`).
- A depth that the arrivals did not solve says where it came from: `33 km（固定）`,
  `（區域歷史深度）`, `（手動固定）`, `（深度相位）` (`src/event/format.ts`). An unknown value is
  `—`.

### Density

`display.density` is `compact` (緊湊, the default), `standard` (標準) or `spacious` (寬鬆), set
under 顯示與波形. `ThemeProvider` writes it to the root element as `data-density` in every window,
and `src/index.css` gives each density its variables, in px:

| Variable | Compact | Standard | Spacious | Sets |
|---|---|---|---|---|
| `--ui-font-lg`, `--ui-font`, `--ui-font-sm`, `--ui-font-micro` | 13, 12, 11, 10 | 14, 13, 12, 11 | 16, 15, 13, 12 | the four text sizes, also on canvas |
| `--control-h` | 22 | 26 | 32 | buttons, inputs, section headers and folded side rails (+ 6) |
| `--toolbar-h` | 30 | 32 | 38 | toolbars, tab bars, panel headers |
| `--list-row` | 24 | 26 | 32 | list and table rows, menu items, the job bar |
| `--label-col` | 112 | 136 | 168 | the wave label column |
| `--row-min` | 48 | 64 | 80 | the shortest wave row when rows share the pane |

Classes read the variables (`h-(--control-h)`). Code that needs the number uses `useRootPx`
(`src/lib/density.ts`), which reads it again when the density changes.

The top bar (36 px), the status bar (22 px), a row height the user set, icon buttons inside rows and
badges do not follow the density.

### Phase colours

Four colours with one meaning each, drawn by the same rules in the live window and the review desk
(`src/wave/marks.ts`, `PickMark` in `src/wave/RowOverlays.tsx`).

| Mark | Token | Dark | Light | Line and label |
|---|---|---|---|---|
| picked P | `--phase-p` | `#38bdf8` blue | `#0369a1` | solid, `P` |
| picked S | `--phase-s` | `#c084fc` purple | `#7c3aed` | solid, `S` |
| theoretical P | `--phase-p-pred` | `#2dd4bf` teal | `#0e716a` | dashed, `~P` |
| theoretical S | `--phase-s-pred` | `#f472b6` pink | `#be185d` | dashed, `~S` |

- A pick belongs to a station, so it shows on every row of that station. Its label, at the top, is
  filled on the channel it was made on and outlined on the others. It carries polarity and a weight
  above 0: `P▲2`.
- A pick of another event is at 45% opacity with that event's number: `P·2`.
- A pick of no event is a grey dashed line, `P?` or `S?`, whatever its phase.
- The pick under the pointer is 3 px wide. The selected pick has a ring round its label.
- A theoretical arrival is computed from the current event's origin. It is at 60% opacity in dark
  and 70% in light, where 60% gave about 2.6:1 on the plot, and at 30% once a pick changed and the
  origin is out of date. It always keeps its label, at the foot of the line.
- The live window's automatic picks follow the same rules: a pick of a monitor event is drawn like
  the current event's, any other as a pick of no event.
- The arrival circles on the map use the picked colours, because their radii come from picks.

`src/lib/contrast.test.ts` checks that all four can be read as text, that theoretical marks reach
3:1 at their opacity, and that the four hues are apart.

### Status and channel health

A status has three levels and a neutral one: ✓ `--ok`, ⚠ `--warn`, ✕ `--danger`, –
`--muted-foreground`. It is always shown with its icon (`StatusIcon`) or its words, never by colour
alone.

A wave row's channel is in one of ten states (`CHANNEL_STATUS_META` in `src/wave/rows.ts`). A 2 px
bar left of the label has the level's colour, the label's second line gives the reason first, and
the tooltip lists every problem. When several apply, the first in this table is shown:

| State | Shown as | Level |
|---|---|---|
| `anomaly` | 異常 | danger |
| `teleseismic` | 遠地干擾: the instrument is healthy and records a distant earthquake; it is still used | warn |
| `no_location` | 無座標 | warn |
| `no_data` | 無資料 | neutral |
| `incomplete_data` | 有缺口: samples are missing. A time stamp that jumps by less than one sample is not a gap | warn |
| `missing_channels` | 缺分量 | warn |
| `missing_response` | 無響應 | warn |
| `low_sample_rate` | 低取樣 | warn |
| `vertical_only` | 僅垂直: the instrument has no horizontals, so nothing is missing | neutral |
| `ready` | no reason | ok |

### Map marks

The map follows the same rules (`src/map/overlay.ts`, `MARKS` in `src/map/style.ts`; the legend
draws from the same values).

- **A station** is a dot: filled when it has a wave row, hollow when not. Its ring is its health,
  with a small badge for ⚠ and ✕. A second ring in `--foreground` means it was used in the location,
  a halo that it was used in the magnitude.
- **The current event** is the only thing in the accent: its star, its dashed ERH circle (the
  horizontal error), and a ring on the catalogue or automatic event it came from. Its published
  hypocentre is a hollow circle.
- **Automatic events** of the last 24 h are circles sized by magnitude: solid when final, outlined
  while they still change, hidden when withdrawn. The newest has a halo in `--foreground`.
- **Catalogue earthquakes** and other workspace events (`#n`) are muted.
- **Arrival circles** (定位圓) are drawn round a station with the radius its pick's time gives: P
  solid, S dashed.

### Focus

Keyboard focus is one ring everywhere: 2 px `--ring`, 1 px away (`src/components/ui/focus-ring.ts`).
Tab reaches every control in order. In WebKit a plain `<button>` needs `tabIndex={0}` for that;
`styleGuards.test.ts` checks it. Tab strips use `Tabs` and single choices use `Segmented`
(`src/components/ui/`): one Tab stop each, moved in with the arrow keys.

## Layout

The live window and the review desk share one frame, `AppShell` (`src/shell/AppShell.tsx`): a top
bar, three columns and a status bar. What differs is what each part holds.

```
┌─────────────────────────────────────────────────────────────────────────────────┐
│ top bar: name · role · data · monitor · 跳到時間 ⌘G    ⚠ n · actions · ≋ · ▤ · ⚙ │ 36 px
├──────────────────┬──────────────────────────────────────┬───────────────────────┤
│ left panel       │ wave toolbar                         │ right column          │
│                  ├──────────────────────────────────────┤                       │
│ live:            │ alert banner (live)                  │ live:                 │
│  測站 │ 地圖      │ job bar, strip of events             │  事件                  │
│                  ├───────────┬──────────────────────────┤  自動 │ 目錄 │ 已存    │
│ review desk:     │ row label │ waveform                 │  summary card         │
│  資料 │ 測站 │ 地圖│ row label │ waveform                 │                       │
│                  │ …         │ …                        │ review desk:          │
│                  │           │                          │  1 摘要  2 規模         │
│                  │           │                          │  3 挑選  4 定位         │
│                  │           │                          │  事件清單              │
├──────────────────┴───────────┴──────────────────────────┴───────────────────────┤
│ status bar: cursor readout · event            ⚠ n · link or data · clocks · NTP │ 22 px
└─────────────────────────────────────────────────────────────────────────────────┘
```

- The left panel is 320 px wide at first (240 to 680), the right column 340 px (280 to 720). Drag
  the inner edge to resize, double-click it to reset. The chevron folds a side to a rail.
- The right rail carries a dot: unread automatic events in the live window, unsaved edits of the
  current event in the review desk.
- Below 900 × 440 px only the wave rows are shown, with the alert banner in the live window.

### Top bar

One order in both windows (`TopBarFrame`): name and version, role chip, `重啟更新 {version}` once an
update is ready, the window's data, the monitor control (live), `跳到時間 ⌘G`; then at the right `⚠
n` while problems are unread, the window's actions, `≋` (海嘯模擬), `▤` (log) and `⚙` (settings).

**Live window.** The role chip says `即時`. The *source control* shows the sources' state and opens
a menu to connect or disconnect each one and to manage them. The *monitor control* is described
under [Auto monitor](#auto-monitor). The action is `開啟審閱台`, one step larger than the other
controls.

**Review desk** (`src/shell/ReviewDesk.tsx`, `src/shell/deskChips.ts`).

- The role chip reads `審閱 #1 ML 3.4 ● 未儲存`: the window's number, the current event's magnitude
  (or a catalogue reference's, which its tooltip says) and whether any event has unsaved edits.
- The data chip says what was loaded: `自動事件 {id}`, `目錄地震 {id}`, `已存事件 {id}`, `歷史查詢`
  or `已載入 n 檔 · m 頻道`, then the station count and the time range, or `尚未載入資料`. While a
  fetch runs it shows `撈取中 {done} / {total} · {percent}%` with a bar at the engine's real
  fraction; a failed one is `撈取失敗`. A click opens 資料.
- The actions are undo, redo and `儲存 ⌘S`. They wait while a job runs.

### Time entry

`跳到時間 ⌘G` and the history query share one time input, `TimeField`
(`src/components/TimeField.tsx`); there are no native date pickers. It shows `YYYY-MM-DD HH:MM:SS`
in the display zone and reads (`src/state/timeparse.ts`):

| Entry | Means |
|---|---|
| `2026-12-16 03:43:20`, `2026-12-16 03:43`, with fractions, with `T` or `/` | that time in the display zone |
| the same with `Z`, `UTC`, `UTC+8`, `UTC+5:30`, `+08:00` or `+0800` | that time in the zone it names |
| `03:43:20`, `03:43` | that time on the day the field shows |
| `-30s`, `-10m`, `-2h`, `-1d` | that long before the engine's clock |
| `now` | the engine's clock; in the live window's `跳到時間`, back to live |

Enter commits and Esc cancels. A value that moves meanwhile does not overwrite what is being typed.
An entry that cannot be read, or lies outside its limits, shows an error and changes nothing.

`跳到時間` shows the waves around the chosen time at the current span. In the review desk it also
offers 起點, 中點 and 終點 of the loaded range and refuses a time outside it. In the live window it
refuses a time after now, and any other time leaves live.

### Left panel

**資料** (review desk) has `歷史 │ 檔案`. Only the user, or a hand-off, switches between them.

- *歷史:* the start and span (5 min to 6 h; the engine refuses more) with `‹` `›` (half a span), the stations (as a list or on a map),
  `撈取歷史`, then the result. A line lists the stations without data and those that another source
  supplied; its popover gives the reason for each.
- *檔案:* `匯入波形`; once loaded, `加入檔案` and `取代波形`.
- Loaded data replaces the wave rows with its vertical channels and unfolds the left panel. A fetch
  that overlaps the data already held fills its gaps, and `加入檔案` adds to it; both keep the
  picks. A fetch of another time range and `取代波形` start over and empty the workspace, without
  asking about unsaved edits. Undo brings the picks and events back, but not the old waveforms.
- A click on a catalogue row in the inspector puts that earthquake's review window into the query,
  shows 資料 and opens the station picker. While 檔案 is chosen it does nothing.

**測站** is a tree: network, then station, then a chip per component that toggles its wave row. In
the live window the sources are the top level when they report their streams. A search matches codes
and names. A double-click on a station adds its verticals. Its menu adds or removes rows, opens the
helicorder or the analysis window, shows it on the map, and unsubscribes it (live) or takes it out
of the workspace (review desk). An accent dot marks a station that has a wave row.

- *Live window:* `✓ n ⚠ n ✕ n` above the tree counts the stations by health, and a click on a count
  filters the tree. A station has the level of its best instrument (`src/shell/stationHealth.ts`).
  `vertical_only` counts as ✓ here, and `– n` counts the stations without data. A search also lists
  matching streams of the server to subscribe to, and 瀏覽伺服器全球測站 opens everything the server
  offers.
- *Review desk:* once there is an epicentre or a catalogue reference, the stations are one list,
  `依震央距離排序`, with their distance.

**地圖** has two modes, chosen by the user and kept with the settings. The legend (圖例) starts
folded in both, so that the map is clear, and remembers per mode whether it is open.

- *定位* draws the [marks above](#map-marks). Toggles: 定位圓, 目錄地震 (live window), 測站代碼. A
  click on a station toggles its vertical channels, a click on an earthquake opens it, a right-click
  opens the station menu.
- *震度* colours each station by the intensity it recorded in the wave pane's window, on the chosen
  scale: CWA 2020, CWA before 2020, JMA, LPGM, MMI or CSIS. It hides every other mark except the
  epicentre. Grey means below the scale's first step. A tip gives the class, PGA and PGV. The
  caption says which window was measured and how many stations answered. It follows the wave pane:
  in a live window at most every 5 s, in a fixed window once it has been still for 0.3 s. More than
  30 min is refused.
- Both offer the basemaps 標準, 地形 and 街道, and 全部測站 and 事件 to move the view.

### Wave pane

Under the toolbar come, when there is something to show, the alert banner (live window), the [job
bar](#job-bar) and, with two or more located events, a strip to step through them. Then the rows.

**Wave toolbar.** One line, in the same order in both windows (`src/wave/WaveToolbar.tsx`):

| Group | Controls |
|---|---|
| time | `◀` `▶` (20% of the span), `−` `+` (×2 each, 0.5 s to 2 days), between them the span menu (10 s to 6 h), `⟲` back |
| live or fit | live window: `● 即時`, or `回到即時` after leaving it. Review desk: `完整波形` |
| view | `W` `S` `G` `O`: waveform, spectrum, spectrogram, particle motion, for the selected rows or for all; `全部` / `已選 n` says which |
| filter | presets and 自訂 (corners, order 1 to 20, direction). Two-way (zero-phase) filtering is only for fixed data |
| spectrogram | dB range and colours, while a spectrogram row is shown |
| pick (review desk) | `P` `S` arm one placement; `自動挑選` |
| 挑選 ▾ | show the picks of 目前事件 or 全部 |
| 排序 ▾ | by 測站代碼, 震央距離 or P 到時 |
| rows | row height: 自動, or 48 to 360 px; `頻道（n）▾`: which channels are rows |
| legend | the marks of [Phase colours](#phase-colours) |

What does not fit moves into `⋯`, the least essential first (`TOOLBAR_PRIORITY` in
`src/wave/toolbarFit.ts`): legend, channels, row height, 排序, 挑選, spectrogram, view, filter, `P`
`S`, live or fit. The time group, `自動挑選` and `⋯` always stay on the line; `自動挑選` shrinks to
its icon before the span text is cut. An entry in `⋯` does the same as its control, and keys work
either way. `完整波形` and `自動挑選` appear once data are loaded, and `⋯` cannot be seen while it is
empty.

**Alert banner** (live window). The newest alert stays on top of the waves until the user deals with
it: magnitude, place, depth, time, `+n` for the ones waiting, then `審閱 ⏎`, 地圖 and ✕. 審閱 hands
the event to the review desk and closes the banner; 地圖 shows the epicentre and keeps it. The text
follows the monitor's latest result.

**Rows.** The label has the health bar, station, channel and a second line with the reason it is not
ready, or its sample rate and amplitude scale. A click selects a row (`⌘` adds, `⇧` extends). Drag
the label to reorder, drag its lower edge to resize every row, double-click it for the helicorder.
In the live window a row whose data are more than 180 s old says `⚠ 延遲 242 s` at its right end;
normal SeedLink delay is below that. The plot names its filter, because a filtered trace must not
pass for a raw one.

**Mouse on the plot.**

| Input | Action |
|---|---|
| move | a crosshair through all rows, its values in the status bar; the pick within 8 px is highlighted |
| click | selects the row, or the pick under the pointer; with `P` or `S` armed it places the pick |
| drag on empty plot | box zoom to that time range (at least 0.5 s); `Esc` cancels |
| drag a pick (review desk) | moves it |
| `⌥`-drag, middle-drag, sideways wheel, `⇧` + wheel | pans |
| `⌘` or Ctrl + wheel, pinch | zooms round the pointer |
| wheel | scrolls the rows |
| right-click | the row's menu, or the pick's |

The wheel never zooms by itself, because that was too hard to control. All rows share one time axis.
A window never ends after now. Spectrum and particle-motion rows have no time axis, so nothing is
dragged or picked on them.

**Live and history.** The live window follows now. Any navigation into the past (pan, box zoom,
back, a time, opening an event) switches to a fixed window, and only `回到即時` returns. Every
navigation remembers the window before it, up to 50; `⟲` goes back.

#### Job bar

Stage, `done / total`, percent and 取消, over the one progress bar of the app
(`src/components/ProgressBar.tsx`: also used by the data chip and the history fetch). The bar's
length is the engine's fraction. While the engine does not know the total, the whole track pulses in
place and nothing moves along it. The final message stays for 3 s, then the bar closes.

#### Read heads (true scan)

While the engine reads waveforms, each row shows how far it has really got. The engine reports every
station as `waiting`, `running`, `done` or `failed`, and for a running PhaseNet pass the time `t` it
has finished (`src/wave/heads.ts`).

- `waiting`, `failed` and stations the job does not touch: the row is dimmed to 70%. A failed one
  has a `--danger` label with the error in its tooltip.
- `running`: bright up to `t`, with a 1 px accent line there. Stations are read in parallel, so
  several heads move at once. Without `t`, or on a row without a time axis, the row is bright with a
  spinner.
- `done`: full brightness.

A head moves only when a notice moves it. It slides for 120 ms in a fixed window, and jumps while
live, while the view moves and under `prefers-reduced-motion`. Association, location and magnitudes
work on all stations at once, so they show no heads. In the live window the monitor's cycles draw
the same heads.

### 事件 column

The live window's right column (`src/panes/RightColumn.tsx`, `src/shell/EventsTab.tsx`).

- **Filter:** `自動 n │ 目錄 n │ 已存 n`. All three are always there with their counts; 自動 also
  shows how many are unread. Only a click changes the group.
- **目錄** is USGS's list for the Taiwan region: the last 7 days, M 3.0 and above, fetched every
  5 min (`crates/qn-engine/src/service/catalog.rs`).
- **Errors:** a group that failed says so even while another group is shown. The catalogue offers
  重試.
- **List:** magnitude, time, place, depth, quality. An automatic event also has `更新中 r3`, `定案`
  or `撤銷`, and `✓ 已審閱` once a saved event was reviewed from it. A click opens the event
  read-only and moves the map's camera; it does not switch to 地圖. Its buttons share its picture,
  simulate its tsunami and delete it.
- **Summary card** at the foot, always in its place: the open event, `審閱 ⏎`, a `⋯` menu, ✕
  (退出事件: back to the rows and window from before) and `▸ 詳情`, which unfolds 概覽, 挑選 and
  到時, all read-only.

### Event panel

The review desk's right column, the *review inspector* (`src/panes/EventPane.tsx`): four numbered
sections in one scrolling column. It starts folded. A section folds by its header, and only the user
folds it.

The header has the state (`空白`, `未儲存`, `未儲存 ●`, `已儲存` with the file name), `‹ #n/m ›`
when there are several events, 退出事件 and `⋯`: 新事件, 儲存, 匯出 (HYPO71, QuakeML, JSON),
分享定位圖片…, 海嘯模擬…, 開啟已儲存…, the two ways to remove the event, and 清空工作區.

1. **摘要:** magnitude, quality, time, epicentre, depth, RMS, phases and stations; show on the map,
   copy, share; the catalogue's values when there are any. `尚未定位` before a location.
2. **規模:** `加入全球測站`, the magnitude table, 震源機制 and 波形擬合.
3. **挑選 n:** the current event's picks, with undo and redo. Under it `未關聯挑選 n 筆`: the picks
   of no event, with buttons to associate or delete each or all.
4. **定位:** velocity model, 測站校正, 3-D tables, `重新定位`, the error measures and the arrivals.

At the foot, with their own scrolling, the **event lists** (事件清單): the workspace's events, the
ones detected in the loaded data, the catalogue and the saved events.

#### Magnitudes

The table has every scale the engine knows. A scale without a value says why, for example that a
response is missing or the station is out of range. The row the engine prefers is marked; it is the
headline everywhere. A `Mw*` card and an `Mww` card show the two moment tensors, and 波形擬合 the
observed and synthetic waveforms with their correlation.

**Uncertain values are marked, not hidden.**

- `≥` means a lower bound: the scale is saturated and the true value may be larger.
- `⚠` means the value may be inaccurate. Its tooltip starts with `可能不準確` and lists the reasons.
  The mark can be reached by keyboard (`src/event/MagnitudeWarning.tsx`) and appears wherever the
  headline does: the lists, the summary, the status bar and the role chip.
- ML outside Taiwan and Mj outside Japan are marked as for reference only.

**Magnitudes measure themselves.** The engine watches their inputs (origin, picks, responses,
waveforms) and measures once they have been still for 1 s, or for 7 s when a relocation is due,
whose own pass then does it (`crates/qn-engine/src/service/magnitude_due.rs`). This locks nothing.
If an input changes meanwhile, the result is dropped and the run repeats. In the live window the
monitor measures them.

**加入全球測站** gives a distant or large event the stations its magnitudes need. It asks the FDSN
station services for broadband stations of the global networks 2° to 100° from the epicentre, adds
at most 30 spread over all directions, picks their P, relocates and measures. While it cannot run,
its tooltip says why: no origin, a job running, no FDSN service, or every station already loaded.
After a location with a global travel-time table, 4 定位 offers it as well. How their P is picked:
[Guided onsets](SEISMOLOGY.md#guided-onsets-beyond-1000-km).

#### Relocation

A change of the picks, the model or the station terms starts a 5 s wait, and every further change
starts it again (`LOCATE_SETTLE_MS` in `src/event/autoLocate.ts`). The banner
`挑選已變更，結果可能過時` counts down to the real moment and shows a spinner only while the engine
locates. The same inputs are never located twice by themselves, not even after a failure. `重新定位`
runs at once.

#### 自動挑選 changes the layout

When the user presses `自動挑選`, the left panel shows 地圖 and the inspector opens 4 定位 and
scrolls to it (`showAutoPickLayout` in `src/state/workspace.ts`). This happens as the command is
sent. The picks, the location and the magnitudes that follow switch nothing.

### Status bar

Left: the cursor's time, channel and value; `S−P x s ≈ y km` when the station has both picks (with
Vp 6.0 km/s and Vp/Vs 1.73); the open event with its warning mark. Right: `⚠ n`, which opens the
log; packets per second and delay in the live window, or what was loaded in the review desk; the
local clock (left out when the display zone is UTC), the UTC clock and the NTP light.

### Modals

One at a time: while a dialog is open, another does not open over it (`openModal` in
`src/state/workspace.ts`, `src/shell/Modals.tsx`).

- **Settings** (`⚙`, `⌘,`; `?` opens 快捷鍵): 一般, 資料來源, 儀器響應, 顯示與波形, 自動監測,
  Discord 通知, 時間與網路, 快捷鍵, 備份, 關於與更新.
- **Unsaved changes**, before an event is removed or the workspace cleared: 儲存後繼續, 捨棄 or
  取消. Before the review desk closes: 儲存後關閉, 捨棄 or 取消, in place of any dialog that is
  open. Quitting and restarting, also for an update, ask every desk with unsaved events in the same
  way and go on once all of them have closed; one 取消 keeps the app running
  (`src-tauri/src/leave.rs`). Saving works while an analysis runs, and the current event stays the
  current one. When an event cannot be written, or an analysis has changed one meanwhile, the dialog
  stays, says so and offers all three answers again. A desk whose page crashed or hangs cannot ask:
  closing or quitting again more than 3 s later goes on without. The Dock's own Quit, and logging
  out, cannot be held up and do not ask.
- **Unfinished simulations**, before the tsunami window closes or the app quits: the same question for
  the runs that go on or wait.
- **自動挑選 with manual picks present**: 清除並自動挑選 clears the whole workspace first, all
  events included. Undo brings them back.
- **Delete an automatic event**, with its file.
- **Channel details** (頻道詳情…): state, source and buffer, quality control, response, part in the
  event.
- **Share** a location picture or an intensity map.
- **Response files** dropped on the review desk.

The channel settings popover, the server's station list and the dialogs of the analysis and tsunami
windows stand outside this rule.

### Sharing pictures

| Picture | From | Size | Drawn by |
|---|---|---|---|
| location report | 分享定位圖片… in the event's menu and summary, and on automatic events | 1920 × 1080 | Rust (`qn-report`) |
| intensity map | 分享震度圖 on 地圖 in 震度 | 1920 × 1080 | Rust (`qn-report`) |
| tsunami simulation | 分享圖片… in the tsunami window, once a run is done | 2560 wide, as tall as its content | Rust (`qn-report`) |
| analysis | 分享圖 in the analysis window | 2400 × 1760 | the page (`src/shell/analysisShareImage.ts`) |

Each opens a preview with a dark and a light version, 複製圖片 and 儲存 PNG…. The picture starts
light only when the app is set to light. The Discord reports use the same location picture. The
rules for what a picture shows are in [CHARTS.md](CHARTS.md).

### Dropped files

The engine looks into dropped files to tell waveforms from instrument responses; the name does not
matter (`src/state/responseDrops.ts`).

| Dropped on | Waveforms | Response files (SEED RESP, SeisComP XML, StationXML) |
|---|---|---|
| review desk | loaded at once; added when files are already loaded | asks `要如何使用這些儀器響應？` |
| analysis window | not accepted; the window says so | asks the same |
| Settings › 儀器響應, in any window | – | saved to the library |
| live window | ignored | ignored |

The question has two answers. 暫時使用 keeps the responses until QuakeNeko quits; 保存到響應庫 keeps
them for good. While Settings is open, it takes every drop on its window.

## Workspace: many picks, many events

The workspace follows SeisComP: picks are objects of their own, events refer to them, and one event
is current. The engine holds it (`crates/qn-engine/src/workspace.rs`); the page sends commands with
ids.

- A pick belongs to one event or to none.
- Within an event, a station has at most one P and one S. A channel can carry any number of picks.
- There is always a current event. Manual picks go to it, and locating, saving and exporting act on
  it.
- Events are numbered `#n` in order of time.
- An event is *edited* once the user changed or saved it, or when it came from a file, the catalogue
  or the monitor. Automatic work never overwrites an edited event.
- Undo and redo restore the whole workspace, origin and magnitudes included, up to 200 steps.
- A pick edit keeps the location and marks it out of date (`origin_stale`).

### Auto-pick

`自動挑選` works on the wave rows, with every component of each instrument, over the window shown
(`crates/qn-engine/src/auto.rs`):

1. Pick with PhaseNet.
2. Delete the earlier automatic picks in that window which belong to no event or to an unedited one,
   and the events this leaves empty.
3. Give events that already have an origin the new picks that fit them.
4. Associate the rest into new events and locate them.
5. Measure the magnitudes of the new and relocated events.
6. Leave every other pick unassociated. Nothing is thrown away.
7. If the current event has stations 1000 km away or more, pick those near their predicted P, and
   relocate.

Edited events and manual picks survive these steps. But when the workspace holds any manual pick,
the page asks first and then clears the whole workspace; see [Modals](#modals). The method is in
[ASSOCIATION.md](ASSOCIATION.md) and [SEISMOLOGY.md](SEISMOLOGY.md).

### Manual editing

`P` and `S`, the armed buttons and the row menu place a pick for the current event. If the event has
that phase at that station, the pick moves instead. Moving or editing an automatic pick makes it a
manual one.

**Pick selection.** A click within 8 px selects a pick, on the plot and in the tables. The current
event's picks win over others, then the nearest in time. The pick keys act on the pick under the
pointer, else on the selected one. The pick menu has 震相, 極性, 權重, 加入目前事件, 移出事件,
切換到事件 #n and 刪除挑選.

**Opening** an event adds it to the workspace and makes it current. A pick that is already there
unassociated (same channel and phase, within 1 ms) is used again.

**Saved events** are JSON files in `Documents/QuakeNeko/events`, named by origin time and id. A file
remembers the automatic event it was reviewed from. Exports are written beside it.

### Contract

`EventView` in `src/engine/client.ts` describes the workspace: `picks` (the current event's),
`other_picks`, `events`, `current_id` and `unassociated`; everything else in it is about the current
event. Commands are `EventCommand` in the same file. The *scope* (`scope{t0, t1, channels}`) is what
the engine loads and measures: the picked stations with all components, from 30 s before to 150 s
after the origin, or from 60 s before the first pick to 120 s after the last one before there is an
origin.

## Auto monitor

The live window's engine builds its own catalogue from the live streams, without anybody present. It
never touches the current event. How it picks, associates and judges is in
[ASSOCIATION.md](ASSOCIATION.md); this is what a user sees of it.

A cycle runs 30 s after the last one ended, over the last 5 min of data. It runs **earlier when two
stations trigger together** on a running STA/LTA (short-term over long-term average) detector, but
at least 5 s after the last one ended, and not before the data PhaseNet needs have arrived. The
wake-up is kept on purpose: without it a local earthquake waits for the timer. It only decides
*when* to look; PhaseNet does the picking.

An event is `更新中 rN` while new data may change it, `定案` once the waves have passed every
station or its time has left the window, and `撤銷` when two cycles in a row no longer find it.
Every change is written as QuakeML to `auto/` in the events folder. The last 7 days are read back at
the start.

**UI.**

- *Monitor control* in the top bar: a light and `運作中`, `已停止`, `測站不足` (fewer than 4 live
  stations) or `錯誤`. Its popover starts and stops the monitor and shows only measured values: live
  stations, last cycle, how long it took, delay, picks of the last 10 min, events today.
- The [事件 column](#事件-column), group 自動, and the circles on 地圖.
- *Settings*, 自動監測: 啟動時自動開始 (on), 通知門檻 (3.0), 提示音 (on), 自動定位到地震時彈出視窗
  (on), and under 進階 the period, the window (at least twice the period) and 排除測站, a list of
  `NET.STA` codes.

**Notification.** The engine sends one alert per event, when its magnitude first reaches the
threshold. Withdrawn events, events without a magnitude and events read back at the start never
alert. An alert raises the banner, a system notification and the alert sound. A new event below the
threshold plays a softer sound. With the popup on, either one brings the main window to the front,
also from the tray.

**Discord.** Every report of an automatic event can go to up to five webhooks, as text with the
location picture. Each webhook has a name, a magnitude threshold, a switch and a test button.
更新方式 is a new message per report (updates at most every 30 s) or one message per earthquake that
is edited (at most every 10 s). A withdrawal is reported too. **A webhook URL is a secret:** it is
masked until revealed, stays on this computer and is never in an exported settings file. Only the
live engine sends.

`monitor_replay` runs the monitor over archived data, for tests: the windowed app refuses it, it
writes to `auto/replay/`, and it never sends to Discord.

## Keyboard

`⌘` is Cmd on macOS and Ctrl elsewhere. One listener per window (`src/state/GlobalKeys.tsx`) handles
the global keys and passes the rest to the wave pane or the helicorder. Keys do nothing while a
dialog or menu is open or a text field has the focus, except the ones those use themselves.

| Key | Window | Action |
|---|---|---|
| `⌘Z`, `⇧⌘Z` or `⌘Y` | manual | undo, redo |
| `⌘S` | live, manual | save the current event |
| `⌘N` | manual | new empty event |
| `⌘G` | live, manual | 跳到時間 |
| `⌘,`, `?` | live, manual | Settings, Settings on 快捷鍵 |
| `Esc` | live, manual | the innermost first: a dialog or menu, a drag, an armed `P` or `S`, the selection |
| `←` `→` | live, manual | pan 20% |
| `=` or `+`, `-` or `_` | live, manual | zoom in, out |
| `Backspace` | live, manual | back |
| `End` | live | back to live |
| `W`, `.`, `G`, `O` (also `,` `/` `;`) | live, manual | waveform, spectrum, spectrogram, particle motion. `S` is the S pick, so the spectrum is `.` |
| `F` | live, manual | filter on or off |
| `P`, `S` | manual | pick at the pointer |
| `C`, `D`, `N` | manual | polarity up, down, unknown |
| `0` to `4` | manual | weight of the pick |
| `[` `]`, `{` `}` | manual | move the pick by 0.05 s, by 0.2 s |
| `A`, `U` | manual | add the pick to the current event, take it out |
| `X`, `Delete` | manual | delete the pick |
| `↑` `↓`, `⌘A` | live, manual | previous or next row, all rows |
| `←` `→`, `End` | helicorder | scroll a quarter of the span, back to now |

Every key except `Esc`, `0` to `4` and the bracket keys can be changed under 快捷鍵. The defaults
are `BINDINGS` in `src/state/keybindings.ts`. A new combination replaces all defaults of its action,
and one that is already taken is refused.

## Frontend state

Settings live in the engine's store and engine output in the notice reducers; see
[STATE.md](STATE.md#the-page). What is left is the page's own: `WorkspaceState` in
`src/state/workspace.ts`, one store per window, with the rows, selection, time window and its
history, filter, armed pick, panels and folds, crosshair, selected pick and the open dialog. Its
actions are pure functions that return the same object when nothing changed. Panes read it with
`useWorkspace` and take no props from `App.tsx`.

## Empty and failed states

An empty area says why it is empty and what to do, in one muted line:

- wave pane without rows: `在左側「測站」點分量，或在地圖上點測站，把波形加進來。`
- review desk with nothing loaded: `手動分析模式`, a line that points to 資料 and to dropping files,
  and a `匯入波形` button; while a fetch runs, its stage, bar, count and remaining time instead;
- live window with no event open: `點一下列表中的事件即可查看摘要`; without automatic events:
  `尚無自動事件`, and how to start the monitor when it is stopped;
- helicorder without a channel: `選一個頻道。`

A failure is in `--danger` with the engine's message and, where trying again can help, a 重試 or
refresh control beside it. A stretch of the plot without data says `載入中…`, `無資料` or `失敗`;
when that does not fit, the row's label says it.
