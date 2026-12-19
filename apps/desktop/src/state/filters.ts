import type { WaveFilter } from "@/engine/client.ts"
import { fill } from "@/i18n/index.ts"

export const DEFAULT_FILTER_ORDER = 4
export const MIN_FILTER_ORDER = 1
export const MAX_FILTER_ORDER = 20
export const FILTER_ORDER_PRESETS = [2, 4, 6, 8] as const

/** The filter menu's presets, in menu order (docs/DESIGN.md, wave toolbar). */
export const FILTER_PRESETS: WaveFilter[] = [
  { kind: "none" },
  { kind: "highpass", low_hz: 1 },
  { kind: "highpass", low_hz: 2 },
  { kind: "bandpass", low_hz: 1, high_hz: 10 },
  { kind: "bandpass", low_hz: 2, high_hz: 8 },
  { kind: "bandpass", low_hz: 0.5, high_hz: 5 },
  { kind: "lowpass", high_hz: 5 },
]

function hz(value: number): string {
  return Number.isInteger(value)
    ? String(value)
    : String(Number(value.toFixed(2)))
}

/** The kind and corners: `高通 1 Hz`, `帶通 1–10 Hz`, `低通 5 Hz`. */
function filterCorners(
  filter: Exclude<WaveFilter, { kind: "none" }>,
  t: (key: string) => string
): string {
  return filter.kind === "highpass"
    ? fill(t("filter.highpass_hz"), { low: hz(filter.low_hz) })
    : filter.kind === "lowpass"
      ? fill(t("filter.lowpass_hz"), { high: hz(filter.high_hz) })
      : fill(t("filter.bandpass_hz"), {
          low: hz(filter.low_hz),
          high: hz(filter.high_hz),
        })
}

/** `不濾波`, `高通 1 Hz`, `帶通 1–10 Hz`, `低通 5 Hz` (with order / zero-phase suffix when customised). */
export function filterLabel(
  filter: WaveFilter,
  t: (key: string) => string
): string {
  if (filter.kind === "none") {
    return t("filter.none")
  }
  const parts = [filterCorners(filter, t)]
  const order = filter.order ?? DEFAULT_FILTER_ORDER
  if (order !== DEFAULT_FILTER_ORDER) {
    parts.push(fill(t("filter.order_short"), { n: String(order) }))
  }
  if (filter.zero_phase) {
    parts.push(t("filter.zero_phase_short"))
  }
  return parts.join(" · ")
}

/**
 * The filter as the plot is drawn with it, for the chip on the wave plot
 * (docs/CHARTS.md 2.1): the corners, the Butterworth order and the direction
 * always written (`帶通 1–10 Hz · 4 階 · 單向`), or `不濾波`. Where two-way
 * filtering is off (`allowZeroPhase` false: live windows) a two-way filter
 * runs one-way, and the chip says so.
 */
export function filterChipText(
  filter: WaveFilter,
  t: (key: string) => string,
  allowZeroPhase = true
): string {
  if (filter.kind === "none") {
    return t("filter.none")
  }
  const order = filter.order ?? DEFAULT_FILTER_ORDER
  const twoWay = allowZeroPhase && filter.zero_phase === true
  return [
    filterCorners(filter, t),
    fill(t("filter.order_short"), { n: String(order) }),
    t(twoWay ? "filter.zero_phase_short" : "filter.causal_short"),
  ].join(" · ")
}
