# QuakeNeko desktop: UI/UX redesign (monitor wall + review desk)

Audience: whoever implements or reviews a phase of the desktop UI redesign. `docs/DESIGN.md`
describes the app as it is; this file is the agreed target and the order of work. Each phase
updates `docs/DESIGN.md` for what it changed.

Source: a UI/UX audit of `e3863ba` (44 states × dark/light × 1440/1920 screenshots, WebKit,
browser harness with MockEngine, no network), condensed and checked against the code at
`9c7823d`. The decisions are the user's, made on 2026-12-16. Paths are relative to
`apps/desktop/` unless they start with `crates/` or `docs/`; e2e specs are named without
`e2e/` and `.spec.ts`; files marked *(new)* do not exist yet.

**Status:** phases 0–9 are done; each phase's heading lists its commits.

## 1. Problems, ranked by impact

1. **Reviewing an auto event takes a second window and mental model.** The live window shows
   picks read-only; 在手動模式重新分析 opens a manual window with another top bar, folded panels
   and another data model: the v1 mode split again, as a window (6+ actions per correction).
2. **Memory climbs in a saw-tooth.** Whole frames re-sent (a new ArrayBuffer each), per-frame
   and 10 Hz re-renders, spectrogram copies during render, hidden windows still decoding,
   `frame_drawn` per draw: WebContent reached ~2.2 GB before GC.
3. **The layout rearranges itself** (DESIGN principle 5). Monitor start/stop switches the left
   panel to 地圖 and opens or folds the right column (`monitorLayoutPatch`); the 事件 pane picks
   its own sub-tab; a manual window jumps to 檔案 once files load; panel widths are not kept.
4. **Fake progress motion:** a timed 700 ms `qn-scan-sweep` after each monitor cycle. **Fixed
   in `6a0b6e2`**; only the engine's per-station read heads remain.
5. **Colour meanings overlap.** S red ≈ `--danger` (luminance ratio 1.12 dark, ~1.0 light);
   amber is theoretical P, selection and `--warn`; 8 hard-coded health colours for both themes,
   two equal to P blue and theoretical-S purple; DESIGN.md had P and S wrong.
6. **Contrast below WCAG AA.** `--dim` text 2.7:1 (channel codes, ticks); light theme accent
   text 3.37:1, white on accent 3.89:1, `--danger` 4.24:1, muted on raised 4.42:1; input
   borders 1.3:1.
7. **Event lists behind a misnamed tab.** The right column's 定位 tab holds 自動 / 目錄 / 已儲存;
   目錄 and 已儲存 are folded at the bottom, so a failed catalogue fetch is invisible; the 事件
   tab appears and disappears.
8. **Alerts and link state too quiet for a duty desk.** A small toast that covers the folded
   lists (`M3.4`, lists say `ML 3.4`); a dropped link only in top-bar text and a small `⚠n`,
   never on the waves; the cursor readout far away in the status bar, as `1.52e+3`.
9. **One thing, several ways.** 頻道詳情… beside 通道設定…; two time inputs (none in the live
   window); 5 tab, 20+ segmented and 4 dialog implementations; `ChannelDetailsModal` bypasses
   the one-modal rule and lets keys through; English left in zh-TW.
10. **Density does not scale.** 12 px text and 22 px controls everywhere; the 112 px label
    column truncates `±5.7k…`; Settings ~660×480 at 1920×1080; the 340 px right column hides
    the picks table; 22 px buttons and ~16 px chips are under the 24 px target (WCAG 2.5.8).

Smaller: no "add default stations" on first run; a failed history fetch shows the raw English
error twice, no Retry; the compact layout (< 900 × 440 px) hides the top and status bars; a
pick edit silently starts a relocation (`useAutoLocate`) instead of a stale banner; catalogue
places are English while auto events are zh-TW; NS/EW/UD in red/green/blue in the analysis
window, whose response import repeats the one in Settings.

**Keep:** real progress (engine fraction, per-station read heads, history `42% (5/12)` with
ETA); Swarm gestures (box zoom, shared crosshair, P/S at the pointer, pick drag, undo that
restores the location); the dense picks table; measured values only in the monitor popover;
empty states with an action and errors in place with Retry; rebindable shortcuts with conflict
detection; per-section backup with a diff; the analysis intensity cards; the log filters.

## 2. Decisions (2026-12-16)

1. **Monitor wall + review desk.** Keep two main windows that share one shell (top-bar field
   order, three-column frame, toolbar order, components). The live window is the **monitor
   wall** (監看牆), for whoever is on duty; the manual window becomes the **review desk**
   (審閱台), for the analyst. Any event, automatic or catalogue (or saved), opens in the review
   desk with one action (`Enter` or a button), its data scope loaded and both side panels open.
   The engine rule stays: the live window is not editable. *Rejected:* a single window with
   editing in place (the live engine would need pick edits and a new scope and workspace
   design, and "watch on one screen, review on the other" would be lost).
2. **Phase colours.** P stays blue, S becomes purple. Red means errors and danger only. A
   theoretical arrival is a dashed line in the same hue as its phase (its colour superseded by
   decision 9).
3. **Density.** Three modes, compact, standard and spacious; compact (today's sizes) is the
   default, and the app never switches by itself.
4. **No fake progress motion.** Progress drawn over data follows real engine state: real
   per-station read heads are fine, a timer-driven sweep is not (the timed `qn-scan-sweep` was
   removed in `6a0b6e2`). An indeterminate segment only while the total is unknown.
5. **No backward compatibility.** Settings start from store defaults; a new setting (such as
   `display.density`) gets a default and no migration code.
6. **Automatic relocation waits for the edits to settle (2026-12-17).** The review desk still
   relocates by itself after a pick edit (and after auto-pick, a model or a station-terms
   change), but only once the locate inputs have stayed unchanged for 5 s; every edit
   restarts the wait, so quick edits locate once, after the last (`LOCATE_SETTLE_MS`,
   `src/event/autoLocate.ts`). The 4 定位 banner counts down to the real deadline
   (`5 秒後自動重新定位`) and shows a spinner only while the locate job runs (decision 4).
   The explicit `重新定位` locates at once and ends the wait. *Rejected:* locating on the
   first edit with a rate limit (the analyst often edits several picks in a row), and
   dropping automatic relocation.
7. **自動挑選 switches the review desk to 地圖 and 4 定位 (2026-12-17).** When the user starts
   an automatic pick in the review desk (whenever that window sends `auto_pick`), the left
   panel unfolds on 地圖 and the inspector unfolds with 4 定位 open and scrolled into view
   (in its one column, decision 10); the other sections keep their folds. The switch
   comes with the command, not with the result. It is the user's own action, so it is a
   decided exception to "nothing reorganises itself" (phase 5), like the review hand-off.
   A location result still switches nothing, a first pick unfolds nothing, and the live
   window and the monitor's automatic picking change no layout (`showAutoPickLayout`,
   `src/state/workspace.ts`; e2e `inspector.spec.ts`).
8. **2 規模 right under 1 摘要 (2026-12-17).** The inspector's order is now 1 摘要,
   2 規模, 3 挑選, 4 定位: the magnitude is read with the summary, before the work on picks and
   location. Two columns kept their places (摘要 over 規模 beside 挑選 over 定位) and numbered
   in reading order (the two columns superseded by decision 10); one column moves 規模 up
   under 摘要 (`REVIEW_SECTIONS`, `src/panes/reviewLayout.ts`). This supersedes the order in
   result 7c below.
9. **Four phase colours, one set of rules for both windows (2026-12-17).** Theoretical P,
   theoretical S, picked P and picked S each get their own colour: picked P blue
   (`--phase-p`, unchanged), picked S purple (`--phase-s`, unchanged), theoretical P teal
   (`--phase-p-pred`, dark `#2dd4bf`, light `#0e716a`) and theoretical S pink
   (`--phase-s-pred`, dark `#f472b6`, light `#be185d`). Light theoretical P was proposed as
   `#0f766e` and darkened one step in the same hue: at its 70% opacity it gave 2.95:1 on the
   plot. The lines keep one meaning each, the same in the monitor wall and the review desk: a
   pick of an event solid in its phase colour, a pick of no event grey dashed (`P?`), a
   theoretical arrival dashed in its theoretical colour (`~P`). The monitor wall's live auto
   picks used to be drawn apart, unassociated ones dashed in the phase colour at 85%; they now
   go through the review desk's `PickMark` (`src/wave/RowOverlays.tsx`). The map's arrival
   circles keep the picked colours: their radii come from the picks' observed times.
   *Rejected:* keeping the dash as the only difference between theoretical and picked
   (decision 2): the user asked for the four to differ in colour.
10. **The review inspector is always one column (2026-12-17).** At every window width the
    inspector's four sections stand one under another in one column that scrolls, 1 摘要,
    2 規模, 3 挑選, 4 定位 (`REVIEW_SECTIONS`), with the event lists at its foot, and the
    right column keeps the user's stored width (`rightWidthPx`, 280–720 px). The two columns
    from a 1680 px window on (1 摘要 + 2 規模 beside 3 挑選 + 4 定位, the column at least
    600 px wide) are gone with their code (`reviewColumnCount`, `reviewColumns`,
    `TWO_COLUMN_*`, `data-columns`). 自動挑選 still opens 4 定位 and scrolls it into view
    (decision 7). This supersedes the two columns of result 7c and decision 8's two-column
    sentence. *Rejected:* keeping two columns on wide windows: the user asked for one
    column that scrolls, the right column's sections under the left one's.
11. **開啟審閱台 and 自動挑選 are the windows' primary actions (2026-12-17).** The user found
    the way into the review desk and the automatic pick, the app's key actions, too hard to
    see. The monitor wall's `開啟審閱台` (`LiveTopBar`, `src/shell/TopBar.tsx`) is now solid
    accent and one step larger than the other top-bar controls (`--control-h` + 4 px tall, at
    most 34 px inside the 36 px bar; wider padding, `font-medium`, its icon kept), in the
    actions slot as before. The review desk's `自動挑選` (`AutoPickButton`,
    `src/wave/toolbarGroups.tsx`) is always solid accent, `font-medium` with its icon; its
    spinner while it runs and its reason while it cannot are unchanged. It left the `picks`
    group (now `P` `S` only, same priority) for a part of its own that is always on the
    toolbar line, like time and `⋯`, and never moves into `⋯`: right after `P` `S`, or in the
    same place after time and live / fit when they wait in `⋯`. It is placed before any
    group, with its label while that fits beside time and `⋯`, else as its icon alone (its
    name stays its accessible name), and only then does the span label truncate (at 900 px
    between both open panels) (`primary` in `src/wave/toolbarFit.ts`). Its keys and
    actions are unchanged (`auto_pick`, then 地圖 and 4 定位, decision 7). This supersedes
    "solid accent only when it is the suggested next step" (`suggestedAction` and
    `data-primary` are gone) and the secondary `開啟審閱台` of 3.1 and result 7b. Nothing else
    changes colour: the accent stays for selection and each window's one primary action.
    *Rejected:* accent only as the suggested next step (the user saw it too rarely to find
    it), and letting 自動挑選 move into `⋯` on narrow windows.

## 3. Information architecture

**One shell.** Both windows share the top-bar field order (role chip, data, monitor or scope,
time field `⌘G`, problems, log, settings), the three-column frame (left tabs, wave pane, right
column), the wave toolbar order (time, live or fit, view, filter, pick tools `P` `S` and `自動挑選`,
overflow `⋯`) and
the components: `src/shell/AppShell.tsx` *(new, phase 7)*. Panels and tabs change only when the
user changes them, and their widths persist (phase 5).

### 3.1 Monitor wall (live window)

- **Left `測站 │ 地圖`,** with a health summary on top of 測站 (`✓ ⚠ ✕` counts, click to filter).
- **Centre: waves only.** One toolbar line; what does not fit goes into `⋯`, except time and
  `⋯` itself, and in the review desk `自動挑選`, solid accent, which never leaves the line
  (decision 11). An alert is a
  **banner** on top of the wave pane, kept until dismissed (`審閱 ⏎`, 地圖, ✕), not a toast. A
  row whose data stopped says so (`⚠ 延遲 68 s`).
- **Right column 事件:** 自動 / 目錄 / 已存 always present as a segmented filter with counts; a
  group's error sits on its header with Retry; the selected event gets a summary card with
  `審閱 ⏎`; overview, picks and arrivals are read-only expandable cards. No tab comes and goes.
- **Top bar:** role chip `即時` │ source (LED, name, `2/2`) │ monitor │ `⌘G 跳到時間` │ `⚠n` │
  log │ settings. `手動模式` became `開啟審閱台`; it opens an empty review desk and the event
  row opens one on its event. Since decision 11 `開啟審閱台` is the monitor wall's primary
  action again: solid accent, one step larger than the other top-bar controls.
- Optional: the cursor readout as a floating label by the crosshair (the status bar keeps it).

```
┌────────────────────────────────────────────────────────────────────────────────────────────────────────────┐
│ ◉ 即時 │ ● EarthScope 已連線 2/2 ▾ │ ● 自動監測 運作中 12/18 ▾ │ ⌕ 跳到時間 ⌘G    ⚠ 2 │ 開啟審閱台 │ ▤ │ ⚙ │
├────────────────┬────────────────────────────────────────────────────────────────┬──────────────────────────┤
│ 測站│地圖      │ ◀ ▶ − 30 分 + ⟲ │● 即時│波形 頻譜 時頻 質點│濾波▾│列 20▾│⋯     │ 事件 自動 3│目錄 5│已存 3│
│ ⌕ 搜尋         ├────────────────────────────────────────────────────────────────┤ ┌──────────────────────┐ │
│ ✓18 ⚠2 ✕0      │ ▌ML 3.4 自動定位 花蓮秀林 深 12 km 03:43:20  [審閱 ⏎][地圖][✕] │ │ML 3.4      更新中 r3 │ │
│ ▾ TW 10 站     ├────────────────────────────────────────────────────────────────┤ │03:43:20 花蓮秀林     │ │
│  NACB ●ZNE     │ NACB BHZ│~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~ │ │12 km · B · 14/8      │ │
│  SSLB ●Z       │ 20 Hz ✓ │                                                      │ │[審閱 ⏎]      ▸ 詳情  │ │
│  YULB ⚠ZNE     │ YULB BHZ│~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~            ⚠ 延遲 68 s │ └──────────────────────┘ │
│  …             │ …       │                                                      │ ML 4.1   定案  02:43     │
│ ▾ IU 1 站      │         │ 00:50    01:10    01:30    01:50    02:10            │ —        撤銷  02:13 ░░░ │
│                │                                                                │ 目錄：✕ HTTP 502 [重試]  │
├────────────────┴────────────────────────────────────────────────────────────────┴──────────────────────────┤
│ 03:43:26.655 NACB BHZ −1,903 counts S−P 4.6 s≈38 km │ ML 3.4 23.85N 121.60E 12 km B  42/s 1.2 s 本地 UTC ● │
└────────────────────────────────────────────────────────────────────────────────────────────────────────────┘
```

### 3.2 Review desk (manual window)

- **Top bar:** role chip `審閱 #1 ML 3.4 ● 未儲存` │ **data scope chip** (自動事件 qn-a · 8 站 ·
  03:42:50–03:45:50; click to change; shows fetch progress) │ `⌘G` │ `⟲ ⟳` │ `儲存 ⌘S`.
- **Left `資料 │ 測站 │ 地圖`:** the history query (time and stations) and file import move from
  the top bar into 資料; 測站 is sorted by epicentral distance.
- **Right: review inspector,** four numbered sections, 1 摘要, 2 規模, 3 挑選, 4 定位, one
  under another in one column that scrolls, at every window width (decision 10): no
  sub-tabs.

```
 alert banner [審閱 ⏎] ───┐
 event row ⏎ / [審閱] ────┼─► review desk (second screen; an open one is focused, not doubled)
 catalogue / saved row ⏎ ─┘    ├─ loads the event's scope (stations, t0 − 30 s … t0 + 150 s),
                               │  fetch progress on the data scope chip
                               ├─ both side panels open; the right column shows 3 挑選
                               └─ edit → stale banner → [重新定位] (the magnitudes follow by
                                  themselves) → ⌘S (the saved list updates everywhere; the
                                  wall's event row shows 已審閱)
```

`open_manual_window{tab, t0, t1, event}` (`src-tauri/src/commands/windows.rs`) takes the
event (auto id, catalogue id or saved file name, with its origin time and its picks' stations)
and focuses an open review desk without unsaved changes instead of doubling it (phase 6x,
`src/state/review.ts`, `src-tauri/src/review.rs`). The desk loads the data scope, then the
event's own picks and origin once that fetch has landed, since a landed fetch replaces the
workspace (phase 6w, `loadReview`): in a manual engine `open_auto_event` reads the automatic
event from the live engine's QuakeML file (`<events>/auto`, then `auto/replay`;
`find_auto_event`), as a new review, unsaved and clean; a saved event opens from its file.

```
┌────────────────────────────────────────────────────────────────────────────────────────────────────────────┐
│ ◉ 審閱 #1 ML 3.4 ● 未儲存 │ 資料：自動事件 qn-a · 8 站 · 03:42:50–03:45:50 ▾ │ ⌕ ⌘G          ⟲ ⟳ │ 儲存 ⌘S │
├────────────────┬────────────────────────────────────────────────────────────────┬──────────────────────────┤
│ 資料│測站│地圖 │ ◀ ▶ − 2 分 + │波形…│濾波▾│[P] [S]│自動挑選│⋯                   │ 1 摘要 ML 3.4 B(AB) 12 km│
│ 依距離排序     ├────────────────────────────────────────────────────────────────┤   RMS 0.18 GAP 96° 8P/7S │
│ ☑ NACB   9 km  │ NACB BHZ│~~~~~~~▼P~~~S~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~   │ 2 規模 ML 3.40 ±0.21 7站 │
│ ☑ HWAB  14 km  │ SSLB BHZ│~~~~~~~~~P~~~~~S2~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~ │ 3 挑選 15 筆·8 站 ⟲ ⟳    │
│ ☑ YULB  51 km  │ TPUB BHZ│~~~~~~~~~~~P▲1~~~~~~S~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~ │   站   相 時間      極 權│
│ ☐ TATO 128 km  │ …       │                                                      │   NACB P 03:43:26.31 ▼ 0 │
│                │         │ 03:42:55     03:43:25     03:43:55     03:44:25      │   …                      │
│                │                                                                │ 4 定位 H14▾ [重新定位]   │
│                │                                                                │   ⚠ 挑選已變更，可能過時 │
├────────────────┴────────────────────────────────────────────────────────────────┴──────────────────────────┤
│ 游標讀數 │ 事件摘要 │ 工作：定位中 3/8 [取消]                                                   本地 UTC ● │
└────────────────────────────────────────────────────────────────────────────────────────────────────────────┘
```

### 3.3 Global

- **Settings:** a larger panel (about 960 × 720, at most 90vh) instead of the 660 px modal.
- **Instrument responses:** their own Settings tab (today `ResponsesSettingsSection` at the end
  of 一般); the analysis window links there instead of importing on its own.
- **One time input,** `TimeField` *(new)*: 24 h ISO, accepts `-10m` and `now`, shows the zone,
  in both windows; replaces `TimePickerField` and `HistoryTimePicker`.

## 4. Visual language

- `--accent` (amber): selection and the one primary action, nothing else (`開啟審閱台` on the
  monitor wall, `自動挑選` in the review desk; decision 11).
- **Phases:** P blue (`--phase-p`, unchanged), S purple. Theoretical arrivals are dashed, same
  hue, 60% opacity: the line style, not the hue, says "theoretical". `--phase-p-pred` and
  `--phase-s-pred` become aliases of the phase tokens, or go away. *(2026-12-17: superseded
  by section 2, decision 9: theoretical P teal and theoretical S pink.)*
- **Status:** three levels, `--ok`, `--warn`, `--danger`, plus neutral, each with an icon or
  shape (✓ ⚠ ✕), never colour alone.
- **Channel health:** the 8 hard-coded colours of `CHANNEL_STATUS_META` (`src/wave/rows.ts`)
  become the three status tokens, following the theme, with the reason as text on the label's
  second line (無響應, 缺分量 …). Proposed mapping: `ready` → ok; `missing_response`,
  `low_sample_rate`, `no_location`, `incomplete_data`, `missing_channels` → warn; `anomaly` →
  danger; `no_data` → neutral.
- **Map:** station dot fill = has a wave row, ring = health, the same in both windows; the
  overlays read tokens instead of the hex copies in `OVERLAY_COLORS` (`src/map/style.ts`).
- **Focus:** a 2 px outline with a 1 px offset on every interactive element (today `Button`,
  `src/components/ui/button.tsx`, only recolours its 1 px border).
- **Type:** semantic classes (`text-ui`, `text-ui-sm`, `text-micro`) bound to CSS variables, no
  9 px text (at `9c7823d`: 276 × `text-[11px]`, 198 × `text-[10px]`, 21 × `text-[9px]`).

**Target token values** (phase 9). Only tokens that change; today's values are in
`docs/DESIGN.md` *Tokens*. Contrast is WCAG 2.x on `--panel` unless noted.

| token | dark | light | why |
|---|---|---|---|
| `--phase-s` | `#ff5b50` → `#c084fc` (7.1:1) | `#d3362b` → `#7c3aed` (4.9:1) | red goes back to errors |
| `--phase-p-pred` | `#fbbf24` → `--phase-p`, dashed, 60% | `#b45309` → same | line style says "theoretical" |
| `--phase-s-pred` | `#c084fc` → `--phase-s`, dashed, 60% | `#7c3aed` → same | as above |
| `--accent` | unchanged | `#b4730f` → `#8a5806` (5.24:1; white on it 6.04:1) | AA for text and primary buttons |
| `--danger` | unchanged | `#cf3a2e` → `#b42318` (5.70:1) | AA |
| `--muted-foreground` | unchanged | `#5f6973` → `#56606a` (5.07:1 on `--raised`) | AA on raised |
| `--live` | unchanged | `#1f9d57` → `#157a45` (4.67:1) | AA |
| `--input` | `var(--border)` → `#5a646e` (3.12:1) | `var(--border)` → `#7f8891` (3.12:1) | input borders ≥ 3:1 |
| `--dim` | kept | kept | ticks and disabled only; text uses muted |

Open, not in the audit: light `--phase-p` (`#0284c7`, 3.55:1) and light `--warn` (`#9a7a00`,
3.53:1) pass 3:1 for marks and LEDs but not 4.5:1 for text (P/S toolbar buttons, the wave
legend). Phase 9 decides.

## 5. Density modes

A 密度 option in Settings → 顯示與波形, stored as `display.density` (`compact` | `standard` |
`spacious`, default `compact`), applied as `data-density` on the root with CSS variables.

| variable | compact (today) | standard (≥ 1440p) | spacious (duty wall, presenting) |
|---|---|---|---|
| `--ui-font` | 12 px | 13 px | 15 px |
| `--control-h` | 22 px | 26 px | 32 px |
| `--toolbar-h` | 30 px | 32 px | 38 px |
| `--list-row` | 24 px | 26 px | 32 px |
| `--label-col` (wave labels) | 112 px | 136 px | 168 px |
| `--row-min` (wave row minimum) | 48 px | 64 px \* | 80 px \* |

Compact is what the code uses today: every `Button` size, the 30 px tab bars and wave toolbar,
`h-6` list rows, `LABEL_PX` in `src/wave/WaveStage.tsx`, `ROW_MIN_PX` in `src/wave/rows.ts`. The
audit's compact column (toolbar 28, list row 22, row minimum 32) did not match the code, and
its standard row minimum (48) equals today's compact one. \* Scaled from 48; confirm in phase 9.

## 6. Phase plan

Structural splits first, pure styling last. For every phase: one agent, one goal; it does not
commit or push (the phase is committed once it passes verification); no production service,
no ExpTech host, no `tauri dev`, never the user's running app; e2e with
`QN_BROWSER=webkit QN_E2E_PORT=<free port> bunx playwright test e2e/<spec>.spec.ts`; acceptance
always includes `cd apps/desktop && bun run lint && bun run typecheck && bun run test` and the
phase's e2e specs; a pure move changes no `data-*` selector; `docs/DESIGN.md` follows each
change.

Order: 1 → 3 and 2 → 4 (3 ∥ 4) → 5 → 6 ∥ 7 → 8 ∥ 9; phase 0 could run at any time.

| phase | parallel with | needs |
|---|---|---|
| 0 spec sync | 1, 2 | — |
| 1 split WaveStage | 0, 2 | — |
| 2 split TopBar / Modals | 0, 1 | — |
| 3 frame hot path | 4 | 1 |
| 4 shared UI components | 3 | 2 |
| 5 state ownership | — | 3, 4 |
| 6 monitor wall IA | 7 (new locale keys only under `live.*`) | 5 |
| 7 review desk and shell | 6 (new locale keys only under `review.*`) | 5 |
| 8 wording and i18n | 9 | 6, 7 |
| 9 tokens, density, a11y | 8 | 6, 7 |

### Phase 0: spec sync (docs only). Status: done in `cd7538f`

- **Goal:** `docs/DESIGN.md` describes today's app (Layout, Tokens, Keyboard, a new Windows
  section, phase colours); this plan is in the repo as `docs/UI_REDESIGN.md`.
- **Acceptance:** the layout matches the `main-live20` and `manual-picks` screenshots; the token
  table equals `src/index.css` and marks phase 9's targets; no code change. **E2e:** none.

### Phase 1: split `WaveStage.tsx`. Status: done in `9c7823d`

- **Goal:** a pure move. **Result:** `src/wave/WaveStage.tsx` 3058 → 1632 lines (target about
  1600), split into `src/wave/XyChrome.tsx` (also used by `src/wave/HelicorderStage.tsx`),
  `src/wave/PickMenu.tsx`, `src/wave/RowOverlays.tsx`, `src/wave/RowLabel.tsx`,
  `src/wave/RowContextMenu.tsx` and `src/wave/stageGeometry.ts` (with a test); the pick colour
  helpers went to `src/wave/marks.ts`. No `data-*` change; these e2e specs passed unchanged:
  wave-rows, wave-time, wave-picks, picks, xy, spectro, job, helicorder, workspace.

### Phase 2: split `TopBar.tsx` and `Modals.tsx`. Status: done in `24196cc`

- **Goal:** a pure move. **Result:** `TopBar.tsx` 1871 → 174 lines, `Modals.tsx` 1202 → 30
  lines; the settings tab frame and its hooks moved to `src/shell/SettingsModal.tsx`.
- **Files:** `src/shell/TopBar.tsx` (1871 lines) into new `src/shell/` files `SourceControl.tsx`,
  `TimePickerField.tsx`, `ManualSourceBar.tsx`, `HistoryQueryBar.tsx` (plus
  `HistoryStationPicker.tsx`), `HistoryReportChip.tsx` and `historyTargets.ts` with a test
  (`buildHistoryTargets` and the history key helpers). `src/shell/Modals.tsx` (1202 lines) into
  `ModalShell.tsx`, `ConfirmModals.tsx` (`ConfirmDiscard`, `ConfirmDeleteAuto`,
  `ConfirmAutoPick`), `ShortcutsSettings.tsx` (`ShortcutsSection`), `TimeSettings.tsx` (with
  `NtpServer`), `GeneralSettings.tsx`, `DisplaySettings.tsx`, `AboutSettings.tsx`.
- **Acceptance:** `TopBar.tsx` ≤ 250 lines, `Modals.tsx` ≤ 150 lines; selectors unchanged.
- **E2e (run, do not edit):** shell, settings, history, backup, monitor, catalog, finish,
  workspace.

### Phase 3: frame hot path in the page (F1–F4). Status: done in `76acd55`

- **Result:** one grow-only helper (`src/wave/grow.ts`) backs the GPU buffers, the coverage
  scratch and the spectrogram copies; `FrameDrawnReports` in `src/engine/client.ts` paces the
  report; `FrameStore` holds notifications while the page is hidden.

- **Goal:** remove the per-frame allocations and React work behind problem 2.
- **Files:** F1 `TauriEngine.frameDrawn` in `src/engine/client.ts`, called from
  `src/wave/WaveStage.tsx` and `src/wave/HelicorderStage.tsx`: report a viewport's first frame,
  then at most once a second; drop the `heldRows` count (Rust ignores the report; the smoke
  check needs only the first call). F2 `src/state/frames.ts`, `src/lib/visibility.ts`: while
  hidden, store frames without notifying React; notify once when visible. F3
  `src/wave/geometry.ts`, `src/wave/glPlot.ts`: GPU buffers only grow, updated with
  `bufferSubData`; coverage uses one scratch array. F4 `src/wave/spectro.ts` (the
  `samples.slice` copy, called during render by `WaveStage`), `src/wave/canvas2dPlot.ts`: one
  growing copy per label written with `.set()`, memoised by frame.
- **Acceptance (vitest):** 100 frames → ≤ 2 `frameDrawn` calls; 50 sets while hidden → 0
  notifications, then 1 when visible; FakeDevice frames of 1000, 1001, 999, 1002 columns → one
  buffer per row, at most one reallocation; 20 frames → the spectrogram copy keeps its `buffer`
  identity. Optional: WebContent RSS peak before and after (10 min at 5 Hz in the harness).
- **E2e:** real-frames, wave-time, spectro, job, helicorder.
- **Later, only with the user's go-ahead:** F5 stats at 1 Hz, F6 pause hidden windows'
  viewports, F8 Frame v2 deltas (Rust, frame format, golden bytes, `docs/ARCHITECTURE.md`).

### Phase 4: shared UI components. Status: done in `a194e91` (4a) and `6a3f384` (4b)

- **Result:** 4a: `components/ui/dialog.tsx` (focus trap, Esc innermost first, focus
  restore) under every dialog, plus `kbd.tsx` and `section-label.tsx`; `e2e/a11y.spec.ts`.
  4b: `components/ui/tabs.tsx` and `segmented.tsx` (ToggleGroup, `aria-pressed`, one Tab stop
  per group) across the side panels, settings navigation and option strips; the filter control
  is a radio menu; every top-bar control is reachable with Tab in WebKit. No tooltip or popover
  component: only one hand-made instance existed.

- **Goal:** one implementation each of dialog, popover, segmented control, tabs, tooltip.
- **Files:** new in `src/components/ui/`: `dialog.tsx` (base-ui Dialog, focus trap, Esc, focus
  restore, sizes sm/md/lg/full), `popover.tsx`, `segmented.tsx` (pick one: `role=radiogroup`
  with arrow keys, or `aria-pressed` everywhere), `tabs.tsx` (`tablist`/`tab`/`tabpanel`, arrow
  keys), `tooltip.tsx` (also on disabled controls), `kbd.tsx`, `section-label.tsx`. Migrate: the
  phase 2 settings tabs and confirm dialogs; `src/shell/AnalysisShareModal.tsx`,
  `src/shell/ServerStationsModal.tsx`, `src/shell/ShareReportModal.tsx`;
  `src/wave/ChannelDetailsModal.tsx` (frame only: portal, focus trap); `src/wave/FilterControl.tsx`
  (base-ui Menu radio items); the tabs of `src/shell/LeftPanel.tsx`, `src/panes/RightColumn.tsx`
  and the settings nav; the segmented controls of `src/wave/WaveToolbar.tsx` and
  `src/map/MapStage.tsx`. Leave `WaveStage.tsx` and `HelicorderStage.tsx` to phase 3.
- **Acceptance:** no hand-made `fixed inset-0` dialog outside `src/components/ui`; every tablist
  has tabpanels and arrow keys; `e2e/a11y.spec.ts` *(new)*: Tab reaches every top-bar control,
  Esc closes innermost first, focus returns to the trigger.
- **E2e:** settings (keep `data-settings-tab`), shell, channels (channel details), a11y.

### Phase 5: state ownership; nothing reorganises itself. Status: done in `0f8d0d8` (5a) and `10390b4` (5b)

- **Result (5a):** `monitorLayoutPatch` is gone, so monitor start/stop leaves the left tab,
  the right column's tab and both folds alone. The side column widths, which lived only in
  `useSideWidth`'s React state, are the workspace's `leftWidthPx` / `rightWidthPx` (format
  4.12: `left_width_px` 240–680, `right_width_px` 280–720, typed and range-checked by
  `WorkspaceDoc`). Channel details open in `workspace.modal` (`channel_details`), and
  `openModal` keeps an open modal instead of replacing it. E2e: monitor, shell.
- **Result (5b):** `src/lib/useFollowedDraft.ts` keeps a draft until commit or cancel
  (spectrogram inputs, history time picker, history query bar); a file load no longer switches
  the manual source tab; `useResolvedTheme()` and one exported `zoneLabel()` replace the copies.
  The timed `qn-scan-sweep` had already gone in `6a0b6e2`.
- **Goal:** the layout changes only on user action and survives a reload.
- **Files:** `src/App.tsx` and `src/shell/layout.ts`: remove `monitorLayoutPatch`.
  `src/shell/useSideWidth.ts`, `src/state/workspace.ts` (`LAYOUT_SLICES`), `src/state/layout.ts`:
  panel widths go into the persisted workspace. Channel details through `workspace.modal`
  (today `detailsModal` state in `src/wave/WaveStage.tsx`, opened from
  `src/wave/RowContextMenu.tsx`), so `src/state/GlobalKeys.tsx` blocks keys while it is open. A
  `useFollowedDraft` hook *(new)* for `src/wave/SpectroDbControl.tsx`,
  `src/shell/HistoryTimePicker.tsx` and `HistoryQueryBar`; no automatic switch to 檔案 in
  `ManualSourceBar`. `src/components/theme-provider.tsx` exports `resolvedTheme` for the local
  dark checks (`useIsDark` in `src/shell/AnalysisWindow.tsx`, `matchMedia` copies in
  `src/map/MapStage.tsx`, `src/shell/HistoryStationMap.tsx`,
  `src/shell/ServerStationsModal.tsx`); a `zoneLabel()` helper replaces the 5 `UTC+8` literals.
  (The audit's `qn-scan-sweep` item is done, `6a0b6e2`.)
- **Acceptance:** monitor start/stop leaves the left tab and right column unchanged; widths
  survive a reload (`keepStoreAcrossReloads`); channel details cannot open over Settings; no
  `[data-monitor-sweep]` after a monitor-cycle notice (regression guard); `useFollowedDraft`
  has a vitest.
- **E2e to update:** monitor (asserts the layout patch today; assert no change), workspace,
  shell; unit `src/shell/layout.test.ts`.

### Phase 6: monitor wall information architecture. Status: done in `b85f273` (6x), `a4bb244` (6w), `7faed5b` (6y) and `b870877` (6z)

- **Result (6x, 6w):** `open_manual_window` takes an event reference (`src-tauri/src/review.rs`)
  and hands it to the newest clean review desk, or opens one with it; `src/state/review.ts`
  (`reviewEvent`) loads the scope, origin −30 s to +150 s on the event's stations, then opens
  the event once the fetch is ready. A manual engine reads automatic events from the event
  store's XML (`find_auto_event`). E2e: review.
- **Result (6y):** the alert is a banner over the wave pane, kept until ✕, with `+n`, 審閱 ⏎ and
  地圖, magnitudes as `ML 3.4`; 測站 shows ✓ ⚠ ✕ health counts with a filter, and a channel
  without data for 180 s reads `⚠ 延遲 N s`. E2e: monitor, shell.
- **Result (6z):** the live right column is one 事件 column: segmented 自動 / 目錄 / 已存 with
  counts, error lines with Retry in plain sight, the list, and `EventSummaryCard` with 審閱 and
  read-only details. E2e: catalog, monitor, event (live side).
- **Goal:** section 3.1.
- **Files:** `src/panes/RightColumn.tsx` (one 事件 column); `src/shell/EventsTab.tsx` (segmented
  自動 / 目錄 / 已存 with counts, errors and Retry on the group header);
  `src/panes/EventSummaryCard.tsx` *(new: read-only summary with `審閱 ⏎`, calling today's
  re-analyse action, `data-reanalyze-manual`)*; `src/shell/MonitorAlerts.tsx` (toast → banner
  kept until dismissed, 審閱 / 地圖 / 關閉, `ML 3.4`); `src/shell/ChannelsTab.tsx` (health
  summary); `src/monitor/format.ts`; `open_manual_window` in `src-tauri/src/commands/windows.rs`
  takes an event reference and focuses an open review desk. New locale keys only under
  `live.*`. Leave `src/panes/EventPane.tsx` to phase 7.
- **Acceptance:** alert → review desk in ≤ 2 actions; a failed catalogue fetch visible without
  unfolding; no tab comes and goes; `assertLayout` passes at 1280 and 1920 in both themes.
- **E2e:** monitor (rows, unread, toast → banner), catalog, event (live side), map; a new
  handoff test asserting that the manual window opens with the event id.

### Phase 7: review desk and shared shell. Status: done in `dcdbeaa` (7a), `9f1aadf` (7b), `48ef571` (7c), `aa05324` (7d), `2202328` (7e1), `76dc608` (7e2) and `7c98415` (7e3)

- **Result (7b):** `src/shell/AppShell.tsx` frames both windows. The live top bar starts with a
  `即時` chip and offers `開啟審閱台` as a secondary button. The review desk's top bar has the role
  chip (`審閱 #N ML 3.4 ● 未儲存`), the data-scope chip with the engine's real fetch progress,
  `跳到時間 ⌘G`, ⟲ ⟳ and `儲存 ⌘S` (`src/shell/ReviewDesk.tsx`, texts in
  `src/shell/deskChips.ts`). The history query and file import live in a 資料 tab, first in
  the review desk's left panel; the hand-off state and scope are a per-engine store in
  `src/state/review.ts`. Channels sort by epicentral distance once an origin exists. E2e:
  a11y, history, review, shell.
- **Result (7c):** the review desk's right column is the inspector: 1 摘要, 2 挑選, 3 定位,
  4 規模 in a fixed order, no sub-tabs, two columns at ≥ 1680 px (`src/panes/reviewLayout.ts`;
  one column since decision 10), the event lists folded at its foot. Folds are the window's
  `eventPanel.open`. EventPane no longer picks a sub-tab, a first pick no longer unfolds the
  column, and a new location moves the map camera (`focusMap`) instead of switching the left
  panel to 地圖. E2e: inspector (new), event, picks, job, catalog, workspace, shell, a11y.
- **Result (7e1):** an event row click (live 自動, 目錄, 已存; the review desk's 本次偵測, 目錄,
  已儲存) points the map's camera (`focusMap`) and leaves the left tab and its fold; only
  explicit map actions (the banner's 地圖, menus) still switch (`showOnMap`). A saved event
  records the automatic event it was reviewed from (`session.source`, listed in
  `saved_events`), and the wall's 自動 row then shows `✓ 已審閱`. Catalogue earthquakes are not
  marked: a catalogue hand-off loads only the data scope, so the desk's event has no link to
  the catalogue id. E2e: event, monitor.
- **Result (7e2):** the wave toolbar is one line in both windows. Groups that do not fit move,
  by priority (live/fit and the pick tools last), into a ⋯ menu as entries with the same
  action, state and accessible name; the time controls and ⋯ never move. One ResizeObserver
  measures the line and each group (`src/wave/toolbarFit.ts`, `src/wave/useToolbarFit.ts`,
  `src/wave/toolbarGroups.tsx`), and keys work wherever a control is. E2e: toolbar (new), a11y.
- **Result (7e3):** one review window, origin −30 s … +150 s (`reviewWindow` in
  `src/state/review.ts`), for the hand-off, the catalogue row, the open-a-range fallback and the
  event loader. After a hand-off the 資料 tab's history query shows the scope's real range and
  the event's stations, so 撈取 refetches it and reopens the event. A catalogue hand-off keeps
  the earthquake as the desk's reference (distance sort, the role chip's magnitude marked as
  the catalogue's), never as a located origin. Both top bars show ⚠ n, the unread problems,
  which open the log. E2e: history, review, shell.
- **Result (7d):** Settings opens at 960 × 720 within 94vw and 90vh (dialog size `xl`); 儀器響應
  is its own tab, and the analysis window opens the same `ResponsesSettingsSection` in a
  dialog, so there is one response import. E2e: settings, a11y.
- **Result (7a):** one time input, `src/components/TimeField.tsx` (`useTimeField` + `TimeField`),
  replaces `TimePickerField` and `HistoryTimePicker`: 24 h ISO in the display zone with its
  `zoneLabel` beside the text, the formats of docs/DESIGN.md *Time entry* (`parseTimeInput` now
  also reads a named zone, `Z` / `UTC+8` / `+08:00`, a clock time on the shown day, and a full
  date without a clock), a draft while typing, Enter or blur commits, Esc cancels, an inline
  error with `aria-describedby`. No native date or time input is left in `src`. `跳到時間 ⌘G`
  (`GotoTime` in `src/shell/TopBar.tsx`) is in both windows: in the live window a time leaves
  live follow (`goTo`) and `now` returns to live. The history time range lives in
  `HistoryQueryBar` (`HistoryTimeRange`). E2e: shell, history, settings, a11y (live Tab order).
- **Goal:** sections 3.2 and 3.3.
- **Files:** `src/shell/AppShell.tsx` *(new)*; `src/shell/LeftPanel.tsx` (a 資料 tab in the manual
  window with `HistoryQueryBar` and `ManualSourceBar`); `src/components/TimeField.tsx` *(new:
  merges `TimePickerField` and `HistoryTimePicker`, 24 h ISO, `-10m` and `now` through
  `src/state/timeparse.ts`, no native date or time inputs, ⌘G in the live window too)*; a 儀器響應
  Settings tab on `src/shell/ResponsesSettings.tsx`, which `src/shell/AnalysisWindow.tsx` links
  to; `src/panes/EventPane.tsx` (numbered sections, two columns at ≥ 1680 px, one since
  decision 10; both panels expanded when opened from a review action). The automatic sub-tab
  choice in `EventPane` and the unfold-on-first-pick in `EventEffects` (`src/App.tsx`) go
  away. New locale keys only under `review.*`.
- **Acceptance:** a history query within 3 actions of opening the manual window; `TimeField`
  accepts every format in DESIGN.md (vitest); one response-import implementation.
- **E2e to update:** history, settings (responses tab), shell (time field), workspace (manual
  window), real-frames (help text); `openManual` in `e2e/helpers-wave.ts` expects a folded
  event panel today.

### Phase 8: wording and i18n. Status: done in `c2e00f2` (8a), `f55446a` (8b), `66d9ed9` (8c) and `805d5b5` (8d)

- **Result (8a):** one term per concept in every locale (zh-TW 頻道 / 分量 / 列, 時間窗 / 窗長,
  挑選 in 筆, 震相, 點一下 / 點兩下, full-width brackets, `5 s`, 請先…); zh-CN in mainland usage
  (台站, 通道, 震级); the station tree's tab is 測站. The picks table's 18 px phase column keeps
  相 until phase 9 widens it.
- **Result (8b):** UI strings moved to keys (error screen, analysis window and share image,
  LPGM classes, model names, wave tooltips as whole sentences); `src/i18n/literals.test.ts`
  guards CJK and English literals; `parity.test.ts` checks dynamic key families against their
  types, requires templates to be registered and fails on unused keys (79 removed); every
  magnitude goes through `magnitudeLabel` (`ML 4.6`, `mb 4.2`).
- **Result (8c):** backup summaries are structured (`SectionSummary`, tagged by `kind`;
  `SectionCodec<S>` in qn-store) and worded in the page through `backup.summary.*`.
- **Result (8d):** docs/DESIGN.md describes the app at `26d794d`.
- **Goal:** one zh-TW term per concept, no hard-coded strings.
- **Files:** `src/i18n/locales/*.json`: 頻道 (not 通道; 分量 for a component, 列 for a row);
  時間窗 (窗長 for the STFT; 視窗 only for OS windows); 挑選 counted in 筆 (選擇 or 瀏覽 for
  stations); 震相 (not 相, 相位); 長週期, 覆寫, 重新整理, 通訊協定, 未儲存, 紀錄檔; 點一下, 點兩下,
  右鍵; one bracket style, `5 s` with a space, disabled reasons as 請先…. Strings to keys: the
  error screen in `src/main.tsx`, axis labels in `src/shell/AnalysisWindow.tsx` (`Horizon`
  should be Horizontal), `src/shell/analysisShareImage.ts`, 階級1–4 in
  `src/shell/AnalysisCharts.tsx`, punctuation glued into wave row tooltips, `src/event/panel.ts`;
  backup summaries translated from structured data (today engine English like `2 sources: …`).
  Unused keys go; `src/i18n/parity.test.ts` also checks dynamic keys (`wave.status_*`).
- **Acceptance:** parity passes, dynamic keys included; a grep for CJK or English literals in
  JSX finds only allow-listed codes.
- **E2e to update:** every spec with a zh-TW text selector (grep `e2e/` for 通道 and 視窗 first).

### Phase 9: tokens, density, accessibility (style only, last). Status: done in `6589d0d` (9a), `6c93896` + `3a87492` (9b2), `0736e7d` (9b1), `e9d0f37` (9c), `b1709ac` (9e) and `f8cfcfd` (9f)

- **Result (9a):** S purple (`#c084fc` dark, `#7c3aed` light); the theoretical arrival tokens
  are aliases of the phase hues, told apart by the dashed line and `ARRIVAL_OPACITY` (60% dark,
  70% light); light-theme accent, danger, muted, live, P and warn darkened to AA; three status
  levels (`src/lib/status.ts`, `src/components/StatusIcon.tsx`, `channelStatusLevel`) with an
  icon each; the map's health ring reads the same tokens (`src/lib/tokens.ts`).
  `src/lib/contrast.test.ts` checks token contrast, `src/lib/hexColors.test.ts` hex colours in
  `.tsx` against an allow-list.
- **Result (9b2):** text sizes are `text-ui-lg`, `text-ui`, `text-ui-sm`, `text-micro`, bound to
  `--ui-font-*` (`src/lib/cn.ts` teaches class merging these sizes); canvas text reads them
  (`src/lib/uiFont.ts`); 48 `text-dim` labels are `text-muted-foreground`; raw buttons are tab
  stops; the picks table's phase column is 24 px with 震相. `src/lib/styleGuards.test.ts` fails
  on pixel text classes (beyond the 15/17/18 px figures), pixel canvas fonts and buttons
  without `tabIndex`.
- **Result (9b1):** `display.density` (compact by default, standard, spacious) in the engine,
  backup summaries and Settings → 顯示與波形 → 密度; `ThemeProvider` writes `data-density` in
  every window; `index.css` sets the type scale and `--control-h`, `--toolbar-h`, `--list-row`,
  `--label-col`, `--row-min` per density (`useRootPx` in `src/lib/density.ts`). A row label's
  second line puts the health reason first. E2e: density (new).
- **Result (9c):** one focus ring (`src/lib/focus-ring.ts`, 2 px `--ring` outline, 1 px
  offset) on every control and in a base `:focus-visible` rule; a wave row label is one tab
  stop, and Esc in channel settings returns focus to it. E2e: a11y.
- **Result (9e):** the review inspector's header, section headers, picks toolbar and rows, the
  pane frames, the helicorder toolbar and the job bar follow the density variables, so the
  inspector fits at 1280 and 1920 in every density and theme; the boot cache keeps the density,
  so a window opens at it without a compact frame first. E2e: density.
- **Result (9f):** the picks table's time and residual columns are measured in the rows' font
  (`ch`), so `HH:MM:SS.mmm` and `−12.34` read whole at every density. E2e: density.

- **Goal:** sections 4 and 5.
- **Files:** `src/index.css` (target values, three status levels, density variables,
  `data-density`); `src/components/ui/*` (2 px focus ring, 26 px controls in standard);
  `CHANNEL_STATUS_META` in `src/wave/rows.ts`; `src/wave/marks.ts` and `src/wave/glPlot.ts` read
  tokens; `src/map/style.ts`, `src/map/overlay.ts`; the window badge's Tailwind `sky-*` in
  `src/shell/TopBar.tsx`; the density option in `DisplaySettings` (phase 2); `display.density`
  in the engine (`DisplaySettings` in `crates/qn-engine/src/config.rs`, ConfigStore validation,
  TS types, `docs/SETTINGS_FORMAT.md` 4.8); `text-[9–11px]` to semantic classes; the token
  table in `docs/DESIGN.md`.
- **Acceptance:** a vitest computes token contrast (text ≥ 4.5:1, UI ≥ 3:1); no hard-coded
  `#rrggbb` in `.tsx` outside an allow-list; 3 densities × 2 themes × 1280/1920 pass
  `assertLayout`; the a11y spec sees the focus ring; the audit's screenshots are re-taken and
  compared.
- **E2e to update:** `P_INK` and the S colour asserts in workspace and wave-picks; colour
  asserts in picks, map, job, spectro; settings (density).

## 7. Multi-window sync: G1–G6, fixed in `3715e1f`

Six gaps found by an audit of state between windows, each fixed with a test that fails without it.

- **G1** Manual windows mirror the live engine's `sources` and `status`, also when opened late.
- **G2** Saving an event in any window refreshes the saved-events list in every window.
- **G3** The log window subscribes to the live shell's notices; its theme and language follow.
- **G4** A workspace save is a compare-and-set on its revision (`stale_revision` on refusal, then
  a reload), so another window's import is not overwritten.
- **G5** The unread-problems badge uses a monotonic counter instead of stopping at 200 entries.
- **G6** The tray menu follows `general.locale`.

## 8. The audit against the code (at `9c7823d`)

- Its line numbers are from `e3863ba` and stale (`WaveStage.tsx` has been split); this file
  names files and functions only. `qn-scan-sweep` is already gone, and the density table's
  compact column did not match the code (section 5).
- Map station dots are not coloured per window: one rule (`stationCollection` in
  `src/map/overlay.ts`: magnitude station green, located or shown accent, anomaly red, else
  grey) runs in both; the live window also feeds the auto monitor's circles in, which is why
  its dots turned green.
- The manual window's 定位 tab starts with 本次偵測 (detections in the loaded data), not 自動.
