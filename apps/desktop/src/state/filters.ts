import type { WaveFilter } from "@/engine/client.ts"
import { fill } from "@/i18n/index.ts"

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

/** `不濾波`, `高通 1 Hz`, `帶通 1–10 Hz`, `低通 5 Hz`. */
export function filterLabel(
  filter: WaveFilter,
  t: (key: string) => string
): string {
  switch (filter.kind) {
    case "none":
      return t("filter.none")
    case "highpass":
      return fill(t("filter.highpass_hz"), { low: hz(filter.low_hz) })
    case "lowpass":
      return fill(t("filter.lowpass_hz"), { high: hz(filter.high_hz) })
    case "bandpass":
      return fill(t("filter.bandpass_hz"), {
        low: hz(filter.low_hz),
        high: hz(filter.high_hz),
      })
  }
}
