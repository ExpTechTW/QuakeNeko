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
