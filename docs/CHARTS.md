# Chart style

One standard for every data graphic QuakeNeko draws: the wave pane
(waveforms, spectrogram, spectra, particle motion, helicorder), the
analysis window and its share image, the location report image (Rust,
`qn-report`), the maps, and the small event-pane graphics. A chart that
breaks a rule here is a bug.

## 1. One source of colour and type

- **Colours come from tokens in `apps/desktop/src/index.css`** (both themes),
  read in code through `lib/tokens.ts`. No hex in chart code except the
  domain scales listed in 1.3. The Rust report mirrors the same token values
  in one table at the top of `render.rs` (light and dark), with a comment
  naming the CSS token each one copies.
- **Fonts:** `--font-sans` for text, `--font-mono` for tick labels and
  numbers that align. Canvas code builds fonts with `canvasFont()` /
  `uiFontPx()` (`lib/uiFont.ts`); no private font stacks. The share image
  uses the same stacks at its own fixed pixel sizes.

### 1.1 Chart tokens (add to both themes)

| Token | Dark | Light | Use |
|---|---|---|---|
| `--chart-grid` | `#1a1f24` | `#dde1e5` | gridlines, 1 px solid |
| `--chart-axis` | `var(--border)` | `var(--border)` | axis lines, zero line |
| `--comp-ns` | `#cf8d00` | `#a36200` | north–south component |
| `--comp-ew` | `#009e73` | `#00805c` | east–west component |
| `--comp-ud` | `#3a9ad6` | `#0072b2` | vertical component |
| `--trace-alt` | `#8fb3d4` | `#3d5f7d` | alternate helicorder lines |
| `--chart-model` | `#e879f9` | `#a21caf` | synthetic waveform (CMT fit) |

The three components pass the palette validator all-pairs on `--panel` and
on white (CVD ΔE ≥ 8.2, normal-vision ΔE ≥ 15.1). A horizontal resultant or
any "total" drawn with the components is `--foreground` at 2 px, never a
fourth hue. `--chart-model` belongs to the "model prediction" family with
the theoretical phase colours and never appears on the same plot as them.
Reference curves such as the Peterson NLNM/NHNM noise models follow the
reference-line style (2.7), not a hue: the free hues are all taken by fixed
meanings, and candidates near `--accent` failed the validator.

### 1.2 Fixed meanings (never reuse a meaning's colour for something else)

| Meaning | Token |
|---|---|
| Waveform | `--trace` (helicorder alternates `--trace` / `--trace-alt`) |
| Picked P / S | `--phase-p` / `--phase-s`, solid, letter label |
| Theoretical P / S | `--phase-p-pred` / `--phase-s-pred`, dashed, label `~P` / `~S` |
| Current selection / focus | `--accent` (only that; not peaks, not data) |
| Health or quality status | `--ok` / `--warn` / `--danger`, always with an icon, shape or word |
| Missing / no data | `--dim` hatch or hollow mark, labelled; never drawn as "good" |

Phase colours fail colour-blind separation on their own (P–S ΔE 3.7 deutan),
so a phase mark is never identified by colour alone: the letter label is
mandatory and theoretical marks are always dashed.

### 1.3 Domain scales (hex allowed, in `lib/intensityScale.ts` only)

CWA / CWA-old / JMA / MMI / LPGM class colours are official and stay as
published. On any surface where a class colour is below 3:1 (e.g. CWA 0
`#202020` on dark, pale MMI levels on light), draw the mark with a 1.5 px
ring in `--foreground` at 60 % so it is still visible; never drop the class.
Spectrogram colormaps keep the user's choice; the default is inferno.

## 2. Anatomy every chart has

1. **Title** (what it is) and a **metadata line** under it in
   `--muted-foreground`: station · channel(s) · filter · window · and the
   event (origin time, M, Δ) when one is selected. Show what was actually
   used; leave out unknown items, never print "undefined".
2. **Axis titles with units**, e.g. `Acceleration (gal)`, `Frequency (Hz)`,
   `Period (s)`, `Time (UTC+8)`. Units: counts, nm/s, cm/s², gal, cm/s,
   cm, Hz, s, dB with its reference (`dB re 1 count²/Hz`,
   `dB re 1 (m/s²)²/Hz`). All titles and units are i18n (4 locales).
3. **Ticks**
   - Linear: nice steps (1, 2, 5 × 10ⁿ), 4–7 ticks, one decimal count per
     axis, from `lib/significant.ts` rules.
   - Log: a tick per decade, plus 2 and 5 when there is room; labels
     `0.01 … 1000` written out, `10⁻⁴` style outside that range; minor
     gridlines at 2–9 in `--chart-grid` at half opacity.
   - Time: round steps (0.1/0.2/0.5/1/2/5/10/15/30 s, 1/2/5/10/15/30 min,
     1/2/3/6/12 h). Labels `HH:MM:SS` (fractions only when the step is below
     1 s). The zone (`UTC+8` / `UTC`, from the app setting) is written once
     at the end of the axis; the date once, at the first tick or where the
     axis crosses midnight.
   - Every set of tick labels goes through one collision filter
     (`keptTickLabels` in `wave/interact.ts`, or its Rust twin); no ad-hoc
     hacks.
4. **Grid**: 1 px solid `--chart-grid`; zero line 1 px `--chart-axis`.
   Never dashed.
5. **Legend** whenever two or more series share a plot: one row above the
   plot area (outside the data), line key 14 × 2 px + label in text colour.
   Never inside the plot over data. One series: no legend, the title names it.
6. **Peaks and key values**: a marker (r = 4, 2 px surface-colour ring)
   with a label `PGA 123.4 gal · 12:34:56.78` placed inside the plot away from
   the edges. Label the extreme or the value the chart is about, not every
   point.
7. **Reference lines** (thresholds, f₀, D5–95 bounds, class boundaries):
   1.5 px dashed (6 on / 4 off) in `--muted-foreground`, ending in a label
   with name and value.
8. **One y scale per plot.** Class bands on a PGA/PGV plot are reference
   regions on the same scale: boundary lines plus a small class chip at the
   right edge inside the plot, band fill ≤ 8 % opacity, no band for class 0.

## 3. Marks

- Lines 1.5 px (waveforms may stay 1 px at high density); a highlighted
  total 2 px.
- Markers ≥ 8 px with a 2 px ring in the surface colour.
- Area fills at ~10 % opacity.
- Text never takes a series colour; identity comes from the swatch or line
  key beside it.

## 4. Numbers

- Significant digits via `lib/significant.ts` (`formatSignificant`); values
  always with their unit.
- Times of day `HH:MM:SS.ss` in the app's zone; durations in s.
- Distances km (one decimal under 100 km), angles in whole degrees.

## 5. Interaction (screen charts)

- Line and area charts: crosshair plus a readout of x and every series' y
  with units; bars and dots: a per-mark tooltip. Keyboard focus shows the
  same.
- Static images (share PNG, report PNG) have no hover: their axes, labels and
  tables carry every value the screen chart shows.

## 6. Checks before a chart change is done

- Render it in both themes and look at it (screenshot, or a test that writes
  a PNG): no label collisions, nothing clipped, axes fully inside the frame.
- Any new categorical set goes through the palette validator for both
  surfaces (`--surface` = the chart's real background).
