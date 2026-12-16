import type { Row } from "@/engine/frame.ts"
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
 * Places `ticks` on a row of `rowHeightPx`. A label is kept when its box
 * fits inside the row without covering one already kept. The highest
 * frequency kept gains a single `Hz` suffix.
 */
export function freqTickPlaces(
  ticks: FreqTickInput[],
  fMax: number,
  rowHeightPx: number,
  labelPx = 12,
  fMin = 0
): PlacedFreqTick[] {
  const low = Number.isFinite(fMin) && fMin > 0 ? fMin : 0
  const span = fMax - low
  if (!(span > 0) || !(rowHeightPx >= labelPx) || !(labelPx > 0)) {
    return []
  }
  const half = labelPx / 2
  const eps = 1e-6 * Math.max(fMax, 1)
  const ranked: { f: number; label: string; center: number }[] = []
  for (const tick of ticks) {
    if (!Number.isFinite(tick.f) || tick.f < low - eps || tick.f > fMax + eps) {
      continue
    }
    const natural = (1 - (tick.f - low) / span) * rowHeightPx
    const center = Math.min(rowHeightPx - half, Math.max(half, natural))
    ranked.push({ f: tick.f, label: tick.label, center })
  }
  ranked.sort((a, b) => b.f - a.f || a.center - b.center)
  // When filtered (`low > 0`), keep both passband edges (`fMax` and `low`)
  // before interior ticks so the bottom edge label is never dropped for a
  // nearby interior tick.
  const order =
    low > 0 && ranked.length >= 2
      ? [ranked[0]!, ranked[ranked.length - 1]!, ...ranked.slice(1, -1)]
      : ranked
  const kept: { f: number; label: string; center: number }[] = []
  for (const tick of order) {
    const crowded = kept.some(
      (other) => Math.abs(other.center - tick.center) < labelPx
    )
    if (!crowded) {
      kept.push(tick)
    }
  }
  kept.sort((a, b) => a.center - b.center)
  const top = kept.reduce<(typeof kept)[number] | null>((best, tick) => {
    if (!best || tick.f > best.f) {
      return tick
    }
    return best
  }, null)
  return kept.map((tick) => ({
    text: tick === top ? `${tick.label} Hz` : tick.label,
    top: tick.center / rowHeightPx,
  }))
}
