import type { Row } from "@/engine/frame.ts"

/** Last spectrogram payload kept for the crosshair. Later frames may withhold it. */
export interface SpectroCopy {
  k0: number
  dt: number
  cols: number
  bins: number
  fMax: number
  /** Column-major, bottom bin first. */
  values: Float32Array
}

/**
 * Keeps a CPU copy of each spectrogram row. A frame with `hasPayload` replaces
 * that row's copy. A frame that withholds the payload keeps it. A row that is
 * no longer a spectrogram, or that has gone away, drops its copy.
 */
export function rememberSpectro(
  previous: readonly (SpectroCopy | null)[],
  rows: readonly Row[]
): (SpectroCopy | null)[] {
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
      next.push({
        k0: grid.k0,
        dt: grid.dt,
        cols: grid.cols,
        bins: grid.bins,
        fMax: grid.fMax,
        values: Float32Array.from(row.samples.subarray(0, count)),
      })
      continue
    }
    next.push(previous[index] ?? null)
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
  const hz = fraction * grid.fMax
  if (!(grid.dt > 0) || grid.cols < 1 || grid.bins < 1 || !(grid.fMax > 0)) {
    return { hz, db: null }
  }
  const col = Math.floor((time - grid.k0 * grid.dt) / grid.dt)
  if (col < 0 || col >= grid.cols) {
    return { hz, db: null }
  }
  let bin = Math.round((hz * grid.bins) / grid.fMax) - 1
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
  labelPx = 12
): PlacedFreqTick[] {
  if (!(fMax > 0) || !(rowHeightPx >= labelPx) || !(labelPx > 0)) {
    return []
  }
  const half = labelPx / 2
  const ranked: { f: number; label: string; center: number }[] = []
  for (const tick of ticks) {
    if (!Number.isFinite(tick.f) || tick.f < 0 || tick.f > fMax) {
      continue
    }
    const natural = (1 - tick.f / fMax) * rowHeightPx
    const center = Math.min(rowHeightPx - half, Math.max(half, natural))
    ranked.push({ f: tick.f, label: tick.label, center })
  }
  ranked.sort((a, b) => b.f - a.f || a.center - b.center)
  const kept: { f: number; label: string; center: number }[] = []
  for (const tick of ranked) {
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
