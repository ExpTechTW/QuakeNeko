import type { Row, SpectroGrid } from "@/engine/frame.ts"
import { placeVerticalRanked } from "@/lib/chartAxis.ts"
import { grownCapacity } from "./grow.ts"
import { evalSpectroColormap } from "./renderer.ts"

/** Available spectrogram colormaps (shared by WebGL shader, dB legend, and Settings). */
export const SPECTRO_PALETTES = [
  "inferno",
  "swarm",
  "viridis",
  "magma",
  "plasma",
  "turbo",
  "grayscale",
] as const

export type SpectroPalette = (typeof SPECTRO_PALETTES)[number]

/** Spectrogram color-scale range in dB: either per-channel automatic or fixed manual bounds. */
export interface SpectroDbRange {
  mode: "auto" | "manual"
  min: number
  max: number
}

export const SPECTRO_DB_MIN_LIMIT = -240
export const SPECTRO_DB_MAX_LIMIT = 240

/**
 * Finite sentinel written into WebGL2 `R32F` spectrogram textures in place of
 * `NaN` / non-finite cells. On Windows (WebView2 / Chromium ANGLE -> D3D11 ->
 * FXC), GLSL `isnan()` is frequently optimized away under relaxed floating-point
 * rules and OpenGL ES 3.0 does not guarantee NaN preservation in textures,
 * causing missing cells to saturate to `t = 0` (dark blue in Swarm/Jet).
 * `-16384` (`-2^14`) is exact in both FP32 and FP16 and far below any valid
 * seismic PSD floor (`>= -200 dB`).
 */
export const SPECTRO_MISSING_SENTINEL = -16384
/** Any texel `<= SPECTRO_MISSING_CUTOFF` is treated as missing data in GLSL. */
export const SPECTRO_MISSING_CUTOFF = -8192

/**
 * Copies `samples` into a GPU-upload buffer with every non-finite value
 * replaced by `SPECTRO_MISSING_SENTINEL`, without mutating `samples` (so CPU
 * crosshair readouts still see `NaN` as missing). Reuses `scratch` when large
 * enough to avoid per-frame allocations, and otherwise grows it (`grownCapacity`).
 */
export function sanitizeSpectroForGpu(
  samples: Float32Array,
  scratch?: Float32Array<ArrayBuffer>
): { upload: Float32Array<ArrayBuffer>; scratch: Float32Array<ArrayBuffer> } {
  const len = samples.length
  const buf: Float32Array<ArrayBuffer> =
    scratch && scratch.length >= len
      ? scratch
      : new Float32Array(grownCapacity(scratch?.length ?? 0, len))
  for (let i = 0; i < len; i += 1) {
    const v = samples[i]!
    // `v > SPECTRO_MISSING_CUTOFF && v < 1e10` rejects NaN, +/-Infinity, and
    // any out-of-range sentinel in one branch without calling Number.isFinite.
    buf[i] =
      v > SPECTRO_MISSING_CUTOFF && v < 1e10 ? v : SPECTRO_MISSING_SENTINEL
  }
  return { upload: buf.length === len ? buf : buf.subarray(0, len), scratch: buf }
}

export const DEFAULT_SPECTRO_DB: SpectroDbRange = {
  mode: "auto",
  min: 0,
  max: 100,
}

/** Default spectrogram STFT window duration (seconds). */
export const DEFAULT_SPECTRO_WINDOW_S = 5
export const MIN_SPECTRO_WINDOW_S = 0.25
export const MAX_SPECTRO_WINDOW_S = 64
export const SPECTRO_WINDOW_PRESETS = [0.5, 1, 2, 5, 10, 20] as const

/** Clamps and rounds a spectrogram window duration (seconds) to 2 decimals. */
export function normalizeSpectroWindowS(
  value: unknown,
  fallback: number = DEFAULT_SPECTRO_WINDOW_S
): number {
  if (typeof value !== "number" || !Number.isFinite(value) || value <= 0) {
    return fallback
  }
  const clamped = Math.max(
    MIN_SPECTRO_WINDOW_S,
    Math.min(MAX_SPECTRO_WINDOW_S, value)
  )
  return Math.round(clamped * 100) / 100
}

/** Compact display label for a window duration, e.g. `0.5s`, `2s`, `16s`. */
export function formatSpectroWindowS(seconds: number): string {
  const clean = normalizeSpectroWindowS(seconds)
  const text = Number.isInteger(clean)
    ? String(clean)
    : String(Number(clean.toFixed(2)))
  return `${text}s`
}

/** Clamps and validates a `SpectroDbRange`; falls back to `fallback` if invalid. */
export function normalizeSpectroDb(
  value: Partial<SpectroDbRange> | null | undefined,
  fallback: SpectroDbRange = DEFAULT_SPECTRO_DB
): SpectroDbRange {
  if (!value || typeof value !== "object") {
    return fallback
  }
  const mode =
    value.mode === "manual" || value.mode === "auto"
      ? value.mode
      : fallback.mode
  const rawMin =
    typeof value.min === "number" && Number.isFinite(value.min)
      ? Math.max(SPECTRO_DB_MIN_LIMIT, Math.min(SPECTRO_DB_MAX_LIMIT, value.min))
      : fallback.min
  const rawMax =
    typeof value.max === "number" && Number.isFinite(value.max)
      ? Math.max(SPECTRO_DB_MIN_LIMIT, Math.min(SPECTRO_DB_MAX_LIMIT, value.max))
      : fallback.max
  if (!(rawMax > rawMin)) {
    return {
      mode,
      min: fallback.min,
      max: fallback.max,
    }
  }
  return { mode, min: rawMin, max: rawMax }
}

/** Resolves effective `[dbMin, dbMax]` for a spectrogram row given the user preference. */
export function resolveSpectroDb(
  autoMin: number,
  autoMax: number,
  range?: SpectroDbRange
): { dbMin: number; dbMax: number } {
  if (
    range?.mode === "manual" &&
    Number.isFinite(range.min) &&
    Number.isFinite(range.max) &&
    range.max > range.min
  ) {
    return { dbMin: range.min, dbMax: range.max }
  }
  return { dbMin: autoMin, dbMax: autoMax }
}

/** Numeric index passed to the WebGL2 `uPalette` uniform. */
export function spectroPaletteIndex(palette: SpectroPalette): number {
  const idx = SPECTRO_PALETTES.indexOf(palette)
  return idx >= 0 ? idx : 0
}

/** CSS `linear-gradient` from low→high (`to right`) or high→low (`to bottom`). */
export function spectroGradient(
  palette: SpectroPalette,
  direction: "to bottom" | "to right" = "to bottom"
): string {
  // Sampled from the colormap the plot itself uses, so the legend shows the
  // same colors as the cells (17 stops follow the polynomial maps closely).
  const stops = Array.from({ length: GRADIENT_STOPS }, (_, i) =>
    hexColor(evalSpectroColormap(palette, i / (GRADIENT_STOPS - 1)))
  )
  const ordered = direction === "to bottom" ? stops.reverse() : stops
  return `linear-gradient(${direction}, ${ordered.join(", ")})`
}

const GRADIENT_STOPS = 17

function hexColor([r, g, b]: [number, number, number]): string {
  const byte = (v: number) =>
    Math.round(Math.min(1, Math.max(0, v)) * 255)
      .toString(16)
      .padStart(2, "0")
  return `#${byte(r)}${byte(g)}${byte(b)}`
}

/**
 * Source rows of the bottom-bin-first spectrogram image (image row 0 is the
 * top bin) that show `[yMin, yMax]` of Nyquist. DC is dropped, so bin j is
 * centered at (j + 1)·df with df = fNyq / bins and spans half a bin either
 * side: the same placement as the WebGL shader and `spectroCell`.
 */
export function spectroSourceRows(
  bins: number,
  yMin: number,
  yMax: number
): { sy: number; sh: number } {
  return {
    sy: (1 - yMax) * bins + 0.5,
    sh: Math.max(1e-6, (yMax - yMin) * bins),
  }
}

/** Last spectrogram payload kept for the crosshair. Later frames may withhold it. */
export interface SpectroCopy {
  label?: string
  k0: number
  dt: number
  cols: number
  bins: number
  fMin?: number
  fMax: number
  fNyq?: number
  /** Column-major, bottom bin first. */
  values: Float32Array
}

/** Buffers `rememberSpectro` allocated: the only ones it writes into again. */
const SPECTRO_STORES = new WeakSet<ArrayBufferLike>()

/**
 * `count` floats for a new payload: the storage of the label's previous copy
 * when `rememberSpectro` made it, it has room and this call has not written
 * it yet; else a new grow-only store.
 */
function spectroStore(
  old: Float32Array | undefined,
  count: number,
  written: ReadonlySet<ArrayBufferLike>
): Float32Array {
  if (old && SPECTRO_STORES.has(old.buffer) && !written.has(old.buffer)) {
    if (old.length === count) {
      return old
    }
    if (old.buffer.byteLength >= count * Float32Array.BYTES_PER_ELEMENT) {
      return new Float32Array(old.buffer, 0, count)
    }
  }
  const store = new Float32Array(grownCapacity(0, count))
  SPECTRO_STORES.add(store.buffer)
  return store.subarray(0, count)
}

/**
 * Keeps a CPU copy of each spectrogram row. A frame with `hasPayload` replaces
 * that row's copy. A frame that withholds the payload keeps it (matched by row
 * label across reorders). A row that is no longer a spectrogram, or that has
 * gone away, drops its copy.
 *
 * Each label keeps one copy whose storage only grows: a new payload is written
 * with `.set()` into the storage of the label's copy in `previous`, which is
 * overwritten. The caller hands back the copies it got last time and keeps no
 * other reference to their values.
 */
export function rememberSpectro(
  previous: readonly (SpectroCopy | null)[],
  rows: readonly Row[]
): (SpectroCopy | null)[] {
  const byLabel = new Map<string, SpectroCopy>()
  for (const copy of previous) {
    if (copy?.label) {
      byLabel.set(copy.label, copy)
    }
  }
  // Buffers this call has written or kept; a repeated label gets its own.
  const written = new Set<ArrayBufferLike>()
  const next: (SpectroCopy | null)[] = []
  for (let index = 0; index < rows.length; index += 1) {
    const row = rows[index]
    const grid = row?.grid
    if (!row || row.mode !== "spectrogram" || !grid) {
      next.push(null)
      continue
    }
    const count = grid.cols * grid.bins
    if (
      grid.hasPayload &&
      grid.cols >= 1 &&
      grid.bins >= 1 &&
      grid.dt > 0 &&
      row.samples.length >= count
    ) {
      const values = spectroStore(
        byLabel.get(row.label)?.values,
        count,
        written
      )
      values.set(row.samples.subarray(0, count))
      written.add(values.buffer)
      next.push({
        label: row.label,
        k0: grid.k0,
        dt: grid.dt,
        cols: grid.cols,
        bins: grid.bins,
        fMin: grid.fMin,
        fMax: grid.fMax,
        fNyq: grid.fNyq,
        values,
      })
      continue
    }
    const prevAtIndex = previous[index] ?? null
    const kept =
      byLabel.get(row.label) ??
      (prevAtIndex && prevAtIndex.label === undefined ? prevAtIndex : null)
    if (kept) {
      written.add(kept.values.buffer)
    }
    next.push(
      kept
        ? {
            ...kept,
            label: row.label,
            fMin: grid.fMin,
            fMax: grid.fMax,
            fNyq: grid.fNyq,
          }
        : null
    )
  }
  return next
}

/**
 * Frequency and power under the pointer. `fraction` is 0 at the bottom of the
 * row and 1 at the top. `db` is null when the time is outside the grid or the
 * nearest cell is not a finite value.
 */
export function spectroCell(
  grid: SpectroCopy,
  time: number,
  fraction: number
): { hz: number; db: number | null } {
  const fMin = grid.fMin ?? 0
  const fNyq = grid.fNyq ?? grid.fMax
  const hz = fMin + fraction * (grid.fMax - fMin)
  if (
    !(grid.dt > 0) ||
    grid.cols < 1 ||
    grid.bins < 1 ||
    !(grid.fMax > fMin) ||
    !(fNyq > 0)
  ) {
    return { hz, db: null }
  }
  const col = Math.floor((time - grid.k0 * grid.dt) / grid.dt)
  if (col < 0 || col >= grid.cols) {
    return { hz, db: null }
  }
  let bin = Math.round((hz * grid.bins) / fNyq) - 1
  if (bin < 0) {
    bin = 0
  } else if (bin >= grid.bins) {
    bin = grid.bins - 1
  }
  const value = grid.values[col * grid.bins + bin]
  if (value === undefined || !Number.isFinite(value)) {
    return { hz, db: null }
  }
  return { hz, db: value }
}

export interface FreqTickInput {
  f: number
  label: string
}

export interface PlacedFreqTick {
  text: string
  /** Fraction from the top of the row. 0 is the top edge. */
  top: number
}

/**
 * Places `ticks` on a row of `rowHeightPx` through the one collision filter
 * (`placeVerticalRanked`, docs/CHARTS.md 2.3): the highest frequency first,
 * then, when filtered, the passband's lower edge, then the rest from the top.
 * A label is kept when its box fits inside the row without covering one
 * already kept. With `unitOnTop` the highest frequency kept carries the
 * unit (`40 Hz`), for a row too short for the axis title.
 */
export function freqTickPlaces(
  ticks: FreqTickInput[],
  fMax: number,
  rowHeightPx: number,
  labelPx = 12,
  fMin = 0,
  unitOnTop = true
): PlacedFreqTick[] {
  const low = Number.isFinite(fMin) && fMin > 0 ? fMin : 0
  const span = fMax - low
  if (!(span > 0) || !(rowHeightPx >= labelPx) || !(labelPx > 0)) {
    return []
  }
  const eps = 1e-6 * Math.max(fMax, 1)
  const ranked: { f: number; label: string; y: number }[] = []
  for (const tick of ticks) {
    if (!Number.isFinite(tick.f) || tick.f < low - eps || tick.f > fMax + eps) {
      continue
    }
    const y = (1 - (tick.f - low) / span) * rowHeightPx
    ranked.push({ f: tick.f, label: tick.label, y })
  }
  ranked.sort((a, b) => b.f - a.f || a.y - b.y)
  // When filtered (`low > 0`), keep both passband edges (`fMax` and `low`)
  // before interior ticks so the bottom edge label is never dropped for a
  // nearby interior tick.
  const order =
    low > 0 && ranked.length >= 2
      ? [ranked[0]!, ranked[ranked.length - 1]!, ...ranked.slice(1, -1)]
      : ranked
  const kept = placeVerticalRanked(
    order.map((tick) => ({ y: tick.y, text: tick.label })),
    { top: 0, bottom: rowHeightPx, heightPx: labelPx }
  )
  // Top to bottom: the first kept is the highest frequency.
  return kept.map((tick, index) => ({
    text: unitOnTop && index === 0 ? `${tick.text} Hz` : tick.text,
    top: tick.center / rowHeightPx,
  }))
}

/** CJK and full-width glyphs, about 1 em wide where a Latin one is 0.6. */
const WIDE =
  /[\u1100-\u115f\u2e80-\u303e\u3041-\ua4cf\uac00-\ud7a3\uf900-\ufaff\ufe30-\ufe4f\uff00-\uff60\uffe0-\uffe6]/

/**
 * About how wide `text` is in a label font whose Latin glyph is `charPx`
 * wide: a CJK or full-width glyph counts 1.55 of them (1 em of a 0.65 em
 * mono digit), so a title is never measured short in Chinese or Japanese.
 */
export function labelWidthPx(text: string, charPx: number): number {
  let width = 0
  for (const char of text) {
    width += WIDE.test(char) ? charPx * 1.55 : charPx
  }
  return width
}

/** The row height handle at the foot of each row label (`data-row-resize-handle`). */
export const ROW_HANDLE_PX = 5

/**
 * How many micro text lines (`microPx`, set solid) fit in a row's colour
 * bar on a row of `rowPx`: the bar spans the label less its bottom border,
 * 3 px above and `ROW_HANDLE_PX` + 1 below, so it never runs into the
 * height handle, and 2 px of padding a side. Three show the top, `dB` and
 * the bottom; two the top and bottom (the unit stays on the plot's `dB re`
 * label and in the tooltip); fewer, the bar alone.
 */
export function colourBarLines(rowPx: number, microPx: number): number {
  if (!(rowPx > 0) || !(microPx > 0)) {
    return 0
  }
  const inner = rowPx - 1 - 3 - (ROW_HANDLE_PX + 1) - 4
  return Math.max(0, Math.floor(inner / microPx))
}

/**
 * Whether the frequency axis title (`Frequency (Hz)`) fits along a row of
 * `rowPx`, written bottom to top at the plot's left edge with 8 px to spare
 * at each end. A shorter row writes the unit on its top tick instead.
 */
export function freqTitleFits(
  title: string,
  rowPx: number,
  charPx: number
): boolean {
  return title !== "" && rowPx >= labelWidthPx(title, charPx) + 16
}

/** The rotated title's left edge, CSS pixels from the plot's. */
const FREQ_TITLE_LEFT_PX = 2
/** The clear gap between the rotated title and the tick labels. */
const FREQ_TITLE_GAP_PX = 4

/**
 * Where the rotated title's centre goes: its box is one label line
 * (`lineHeightPx`) wide once turned, starting 2 px in from the plot's edge.
 */
export function freqTitleCentrePx(lineHeightPx: number): number {
  return FREQ_TITLE_LEFT_PX + lineHeightPx / 2
}

/**
 * Where the frequency tick labels start: past the rotated title and a 4 px
 * gap when it is shown, so the two never touch.
 */
export function freqLabelLeftPx(
  hasTitle: boolean,
  lineHeightPx: number
): number {
  return hasTitle
    ? Math.ceil(FREQ_TITLE_LEFT_PX + lineHeightPx + FREQ_TITLE_GAP_PX)
    : 4
}

/**
 * How far a spectrogram's frequency axis (title and tick labels on their
 * plates, 2 px padding a side) reaches into the plot from its left edge.
 */
export function freqAxisWidthPx(
  texts: readonly string[],
  hasTitle: boolean,
  charPx: number,
  lineHeightPx: number
): number {
  const widest = Math.max(0, ...texts.map((text) => labelWidthPx(text, charPx)))
  return freqLabelLeftPx(hasTitle, lineHeightPx) + (widest > 0 ? widest + 4 : 0)
}

/** Where a spectrogram row's frequency axis goes. */
export interface SpectroAxisLayout {
  /** The rotated title fits the row (else the top tick carries `Hz`). */
  hasTitle: boolean
  places: PlacedFreqTick[]
  /** The tick labels' left edge, CSS pixels from the plot's. */
  labelLeft: number
  /** The rotated title's centre, CSS pixels from the plot's left edge. */
  titleCentre: number
  /** How far the axis reaches into the plot. */
  width: number
}

/**
 * A spectrogram row's frequency axis on a row of `rowPx`: the title
 * (`title`, e.g. `Frequency (Hz)`) when it fits, the tick labels through the
 * collision filter, and how much of the plot's left edge they take (the
 * filter chip moves right of it).
 */
export function spectroAxisLayout(
  grid: Pick<SpectroGrid, "freqTicks" | "fMax" | "fMin">,
  rowPx: number,
  title: string,
  charPx: number,
  labelPx: number
): SpectroAxisLayout {
  // A grid still without its first payload has no ticks: nothing to title.
  const hasTitle =
    grid.freqTicks.length > 0 && freqTitleFits(title, rowPx, charPx)
  const places = freqTickPlaces(
    grid.freqTicks,
    grid.fMax,
    rowPx,
    labelPx,
    grid.fMin,
    !hasTitle
  )
  return {
    hasTitle,
    places,
    labelLeft: freqLabelLeftPx(hasTitle, labelPx),
    titleCentre: freqTitleCentrePx(labelPx),
    width: freqAxisWidthPx(
      places.map((place) => place.text),
      hasTitle,
      charPx,
      labelPx
    ),
  }
}
