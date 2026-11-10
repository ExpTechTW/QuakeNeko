# QuakeNeko desktop: design

Audience: anyone implementing or reviewing the desktop UI in `apps/desktop/src`.
The direction is a **workbench layout in a professional instrument style**, like an
oscilloscope or a seismic observatory console. `docs/ARCHITECTURE.md` still applies:
the frontend only displays.

## Principles

1. **One screen.** All work happens on one screen. No drawers and nothing that covers
   the waveforms. Settings is the only modal.
2. **Dense and quiet.** Small controls, 12 px text, monospaced numbers, thin lines, no
   decorative space or shadows. Colour carries meaning only.
3. **State is always visible.** A long task says what it is doing and how far it has got,
   and can be cancelled. A disabled control says why. A live link shows an LED.
4. **One control per job.** Nothing appears in two places.

## Tokens

CSS variables in `src/index.css`. Dark is the default. Every shadcn token maps onto these,
so stock components follow.

| token | dark | light | use |
|---|---|---|---|
| `--background` | `#0a0c0e` | `#f6f7f8` | plot and app background |
| `--panel` | `#0f1215` | `#edeff1` | top bar, panels, status bar |
| `--raised` | `#171b20` | `#e2e5e8` | hover, selected rows, menus |
| `--border` | `#252b31` | `#c9ced3` | every line, always 1 px |
| `--foreground` | `#d6dde4` | `#1b2025` | primary text |
| `--muted-foreground` | `#7c8792` | `#5f6973` | labels, secondary text |
| `--dim` | `#525c66` | `#8a939c` | tick marks, disabled text |
| `--accent` | `#e5a23a` | `#b4730f` | active state, the one primary action |
| `--accent-foreground` | `#0a0c0e` | `#ffffff` | text on accent |
| `--live` | `#3ecf7e` | `#1f9d57` | LED: connected, synced |
| `--danger` | `#f0564a` | `#cf3a2e` | failure |
| `--phase-p` | `#ff5b50` | `#d3362b` | P picks |
| `--phase-s` | `#35c9a1` | `#0f8f6d` | S picks |
| `--trace` | `#cfe2f3` | `#1b2a38` | waveform ink, also passed to WebGL |

Radius is 3 px everywhere, 2 px on chips, and there are no shadows except on the
Settings modal and menus.

**Type.** UI: `-apple-system, "PingFang TC", "Noto Sans TC", sans-serif`, 12 px. Numbers,
times and station codes: `ui-monospace, "SF Mono", Menlo, monospace` with tabular
figures. Panel headings are 11 px, medium, `--muted-foreground`. Remove the Geist font.

**Sizes.** Top bar 36 px. Tool strip 30 px. Status bar 22 px. Controls 22 px tall. Left
panel 232 px, collapsible. Inspector 304 px. List rows 24 px.

**Controls.** Toolbar buttons are ghost. A pressed option in a segmented control has
`--raised` background, `--accent` text and a 1 px accent underline. A solid accent button
is the primary action, and at most one is visible at a time.

**Motion.** 120 ms, nothing bouncy, and all of it off under `prefers-reduced-motion`.

## Layout

```
┌──────────────────────────────────────────────────────────────────────────┐
│ QuakeNeko │ 監看 分析 │ 波形 連續記錄圖 地圖 ············ ● EarthScope  ⚙ │ top bar
├──────────────┬───────────────────────────────────────────┬───────────────┤
│ 測站 目錄 紀錄│ tool strip (changes with the view)        │ 事件分析       │
│              ├───────────────────────────────────────────┤ (Analyze only)│
│ station tree │ job bar (only while a job runs)           │               │
│   or         ├───────────────────────────────────────────┤ ① 挑選        │
│ catalogue    │                                           │ ② 定位        │
│   or         │  waves / helicorder / map                 │ ③ 規模        │
│ log          │                                           │ results       │
├──────────────┴───────────────────────────────────────────┴───────────────┤
│ 1.7 封包/秒 · 延遲 60 s · 7 筆挑選 · M4.9 ············ 本地 15:22 UTC 07:22 ●│ status bar
└──────────────────────────────────────────────────────────────────────────┘
```

**Top bar.** Wordmark, the Monitor | Analyze control, the view switch (Waves, Helicorder,
Map), then on the right an LED with the source name and the gear. There is no hamburger
menu: About moves to the bottom of Settings.

**Left panel.** Always there, collapsible with one chevron. Three tabs:
- *Stations.* The source name with its LED and one Connect or Disconnect control, a search
  field, then one row per station: code in mono, name in muted text, and a chip per
  channel showing its last letter (`Z`, `N`, `E`, `1`, `2`) with the full name as tooltip.
  A chip toggles that channel in Waves; on is accent. There are no expand or `+` controls.
- *Catalogue.* A dense list: magnitude badge in mono, local time, place truncated with the
  full text as a tooltip. Click opens Analyze. Refresh sits in the tab's header.
- *Log.* Engine problems, newest first.

**Tool strip.** Belongs to the centre column and changes with the view:
- Waves: in Analyze, the Cursor | P | S tool on the left with the key as a dim letter.
  Then `−`, the span as text (`5 分鐘`), `+`, then the filter. On the right the live label
  or the back-to-live button.
- Helicorder: channel, line length, total span.
- Map: base map choice, no longer floating over the map.

**Wave rows.** A 112 px label column: station in mono, channel in dim text on one line.
Rate, latency and scale appear on hover or selection. A selected row has a 2 px accent
bar on its left edge.

**Inspector.** A vertical stepper, not a list of buttons. Each step shows a state dot
(empty, spinning, filled accent, or failed) and a title. A finished step collapses to one
result line (`7 筆 · 7 站`, `22.32 N 121.39 E · 深 2.7 km`, `ML 4.9`) and can be reopened. The
next step to do is open, and its button is the screen's one primary action.
1. **挑選**: pick list, auto-pick method and button.
2. **定位**: velocity model, station terms, 3-D tables, button.
3. **規模**: button.

Results sit under the steps. A disabled button shows its reason on a muted line beneath.

**Status bar.** Packets per second, median latency, event summary, then the clocks and
the NTP LED, all in mono.

## Long tasks

Loading, auto-picking, location and magnitudes all follow the same pattern, driven by
`event.pending` and `event.progress` from the engine.

- **Job bar** across the centre column, 24 px, only while a job runs: a 12 px spinner, the
  stage (`job.loading`, `job.model`, `job.picking`, `job.associating`, `job.locating`,
  `job.magnitudes`), the count (`5 / 8 站`) when `total > 0`, and a Cancel button. A 2 px line
  along its bottom edge shows the fraction, or a moving segment when `total` is 0.
- **Locked while running.** The pick tool, pick keys, marker dragging and every Inspector
  button are disabled, with `event.busy` as the reason. The running step shows the spinner
  in its dot and its button reads as busy. The plot shows `cursor: progress`.
- **Scan line.** A thin accent line sweeps slowly across the plot while a job runs, and the
  traces dim to 70%. It is drawn in CSS, never in WebGL.
- A finished job ends with one line in the job bar for 3 s (`保留 7 筆挑選，排除 1 筆`), and
  the bar then collapses without moving the plot abruptly.

## Empty and failed states

Every empty panel says why and what to do, in one muted centred line. Failures use
`--danger` with the engine's message, and the Retry or Refresh control sits next to them.
