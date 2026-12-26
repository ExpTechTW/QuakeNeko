# Chart style

One standard for every data graphic QuakeNeko draws: the wave pane (waveforms, spectrogram, spectra,
particle motion), the helicorder, the analysis window and its share picture, the location and
intensity pictures (Rust, `qn-report`), the maps, and the small graphics of the event panel. A chart
that breaks a rule here is a bug.

Code cites the sections by number. Do not renumber them. File paths without a root are relative to
`apps/desktop/src/`.

## 1. One source of colour and type

- **Colours** are the tokens in `index.css`, one value per theme, read in code through
  `lib/tokens.ts`. Two files hold other colours: `lib/intensityScale.ts` (section 1.3) and
  `map/style.ts` (the basemap). `lib/hexColors.test.ts` fails on a hex colour in any `.tsx` file.
- **The Rust pictures** copy the values into one table, `TOKENS` in
  `crates/qn-report/src/render.rs`, with a row `(name, dark, light)` per token. A name that starts
  with `map.` copies `map/style.ts`; `report.` is the picture's own.
- **Fonts on the page:** `--font-sans` for text, `--font-mono` for tick labels and numbers that
  align. Canvas code uses `fontStack()`, `canvasFont()` and `uiFontPx()` from `lib/uiFont.ts` and no
  font stack of its own. The analysis share picture uses the same stacks at fixed pixel sizes. The
  Rust pictures use the font files in [`assets/fonts`](../assets/fonts/README.md).

### 1.1 Chart tokens

Change a row together with `index.css`: nothing compares the two. The test
`the_palette_copies_the_css_tokens` in `crates/qn-report/src/render.rs` reads this table for a token
that is missing in `index.css`, so keep the form of the rows.

| Token | Dark | Light | Use |
|---|---|---|---|
| `--chart-grid` | `#1a1f24` | `#dde1e5` | gridlines, 1 px solid |
| `--chart-axis` | `var(--border)` | `var(--border)` | axis lines, zero line |
| `--comp-ns` | `#cf8d00` | `#a36200` | north–south component |
| `--comp-ew` | `#009e73` | `#00805c` | east–west component |
| `--comp-ud` | `#3a9ad6` | `#0072b2` | vertical component |
| `--trace-alt` | `#8fb3d4` | `#3d5f7d` | alternate helicorder lines |
| `--chart-model` | `#e879f9` | `#a21caf` | synthetic waveform (CMT fit) |

- `lib/contrast.test.ts` keeps the three components at least 30° apart in hue, and every colour here
  that draws data at 3:1 or more on `--panel` and `--background`.
- A horizontal resultant or any "total" drawn with the components is `--foreground` at 2 px, never a
  fourth hue.
- `--chart-model` is a model prediction, like the theoretical phase colours. It never appears on the
  same plot as them.
- Reference curves such as the Peterson noise models (NLNM, NHNM) are reference lines (2.7), not a
  hue. Every free hue already has a meaning.

### 1.2 Fixed meanings

A colour that has a meaning here is used for nothing else.

| Meaning | Token |
|---|---|
| Waveform | `--trace` (the helicorder alternates `--trace` and `--trace-alt`) |
| Picked P, S | `--phase-p`, `--phase-s`, solid, with a letter |
| Theoretical P, S | `--phase-p-pred`, `--phase-s-pred`, dashed, labelled `~P`, `~S` |
| Current selection, focus | `--accent`; never a peak, never data |
| Health or quality | `--ok`, `--warn`, `--danger`, always with an icon, a shape or a word |
| Missing, no data | `--dim` hatch or a hollow mark, labelled; never drawn as "good" |

The phase colours alone do not separate P from S for a colour-blind reader. A phase mark therefore
always has its letter, and a theoretical one is always dashed.

### 1.3 Domain scales

The class colours of CWA, CWA before 2020, JMA, MMI, CSIS and LPGM stay as published. They are in
`lib/intensityScale.ts`, the only place where the page writes them as hex.

A class colour can be below 3:1 on its surface, for example CWA 0 (`#202020`) on dark or the pale MMI
levels on light. `scaleNeedsRing` finds these, and the mark gets a ring of 1.5 px in `--foreground`
at 60% (`SCALE_RING`). The class is never left out.

The colours of a spectrogram are the user's choice; inferno is the default.

## 2. Anatomy every chart has

### 2.1 Title and metadata

The title says what the chart is. A line under it in `--muted-foreground` says what was used: station
· channels · filter · window, and the event (origin time, magnitude, distance) when one is open. An
item that is unknown is left out; "undefined" is never printed.

### 2.2 Axis titles with units

For example `Acceleration (gal)`, `Frequency (Hz)`, `Period (s)`, `Time (UTC+8)`. The units are
counts, nm/s, cm/s², gal, cm/s, cm, Hz, s, and dB with its reference (`dB re 1 count²/Hz`,
`dB re 1 (m/s²)²/Hz`). On the page, titles and units are in all
five locales; the Rust pictures are in Traditional Chinese only.

### 2.3 Ticks

The rules are in `lib/chartAxis.ts`. The wave pane's time ticks come from
`crates/qn-engine/src/time_axis.rs`.

- **Linear:** steps of 1, 2 or 5 × 10ⁿ, at most 7 ticks, and the same number of decimals on the whole
  axis.
- **Logarithmic:** a tick per decade, plus 2 and 5 where there is room, and every multiple when the
  axis would otherwise have fewer than two. Labels are written out from `0.01` to `1000` and as
  `10⁻⁴` outside. The other multiples are gridlines at half opacity.
- **Time:** round steps of 0.1, 0.2, 0.5, 1, 2, 5, 10, 15 or 30 s, 1, 2, 5, 10, 15 or 30 min, and 1,
  2, 3, 6 or 12 h; the wave pane also has shorter and longer ones. Labels are `HH:MM:SS`, with a
  decimal only for steps below 1 s. The zone (`UTC+8`, `UTC`) is written once, at the end of the axis.
  The date is written at the first tick and where the axis crosses midnight.
- **Collisions:** every set of labels goes through one filter, `keptTickLabels` in
  `wave/interact.ts`, or `kept_tick_labels` in `render.rs`. A label that would touch the one before it
  is left out.

### 2.4 Grid

1 px solid `--chart-grid`; the zero line is 1 px `--chart-axis`. A grid is never dashed.

### 2.5 Legend

Two or more series on one plot need a legend: one row above the plot, never over the data, with a
line key of 14 × 2 px and the label in the text colour. A single series is named by the title.

### 2.6 Peaks and key values

A marker (radius 4 px, with a 2 px ring in the surface colour) and a label such as
`PGA 123.4 gal · 12:34:56.78`, inside the plot and clear of its edges. Label the extreme, or the value
the chart is about, not every point.

### 2.7 Reference lines

Thresholds, f₀, D5–95 bounds and class boundaries are 1.5 px dashed (6 on, 4 off) in
`--muted-foreground`, and end in a label with name and value.

### 2.8 One y scale per plot

Class bands on a PGA or PGV plot are regions on the same scale: a boundary line, a small class chip at
the right edge inside the plot, and a fill of at most 8% opacity. Class 0 has no band.

## 3. Marks

- Lines are 1.5 px, a highlighted total 2 px. Waveforms may be 1 px where they are dense.
- Markers are at least 8 px wide, with a 2 px ring in the surface colour.
- Area fills are at about 10% opacity.
- Text never takes the colour of a series. The swatch or line key beside it tells which one it is.

## 4. Numbers

- Significant digits come from `lib/significant.ts` (`formatSignificant`). A value always has its
  unit.
- The time of a peak is `HH:MM:SS.ss` in the display zone. Durations are in s.
- Distances are in km, with one decimal under 100 km and whole above. Angles are whole degrees.

## 5. Interaction

- The wave rows, spectrograms, spectra and particle-motion rows follow the pointer. The status bar
  shows the values under it with their units, and for a spectrum also the reference curves at that
  frequency.
- Marks on the map have a tooltip each.
- A new chart on the page has a readout too: a crosshair with x and the value of every series for
  lines, a tooltip per mark for bars and dots, and the same on keyboard focus.
- Exceptions: the charts of the analysis window and the waveform fit have no readout yet, and pictures
  (PNG) cannot have one. Their axes, labels and tables must carry every value a reader needs.

## 6. Checks before a chart change is done

- Render it in both themes and look at it, with a screenshot or a test that writes a PNG: no labels
  collide, nothing is clipped, the axes are fully inside the frame.
- Check a new set of colours on the chart's real background in both themes: 3:1 or more for marks,
  and distinct for colour-blind readers. Add it to `lib/contrast.test.ts`, which checks the contrast.
  The repository has no tool for colour blindness.
