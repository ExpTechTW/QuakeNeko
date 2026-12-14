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

/** `不濾波`, `高通 1 Hz`, `帶通 1–10 Hz`, `低通 5 Hz` (with order / zero-phase suffix when customised). */
export function filterLabel(
  filter: WaveFilter,
  t: (key: string) => string
): string {
  if (filter.kind === "none") {
    return t("filter.none")
  }
  const base =
    filter.kind === "highpass"
      ? fill(t("filter.highpass_hz"), { low: hz(filter.low_hz) })
      : filter.kind === "lowpass"
        ? fill(t("filter.lowpass_hz"), { high: hz(filter.high_hz) })
        : fill(t("filter.bandpass_hz"), {
            low: hz(filter.low_hz),
            high: hz(filter.high_hz),
          })
  const parts = [base]
  const order = filter.order ?? DEFAULT_FILTER_ORDER
  if (order !== DEFAULT_FILTER_ORDER) {
    parts.push(fill(t("filter.order_short"), { n: String(order) }))
  }
  if (filter.zero_phase) {
    parts.push(t("filter.zero_phase_short"))
  }
  return parts.join(" · ")
}
