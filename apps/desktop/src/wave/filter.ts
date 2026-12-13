import type { WaveFilter } from "@/engine/client.ts"
import { FILTER_PRESETS } from "@/state/filters.ts"
import { sameFilter } from "@/state/workspace.ts"

export type CustomFilterError = "empty" | "number" | "order"

function corner(text: string): number | null | "bad" {
  const trimmed = text.trim().replace(",", ".")
  if (trimmed === "") {
    return null
  }
  const value = Number(trimmed)
  return Number.isFinite(value) && value > 0 ? value : "bad"
}

/**
 * The 自訂… inputs as a filter: low only is a high-pass, high only a
 * low-pass, both a band-pass (low below high).
 */
export function customFilter(
  lowText: string,
  highText: string
): { filter: WaveFilter } | { error: CustomFilterError } {
  const low = corner(lowText)
  const high = corner(highText)
  if (low === "bad" || high === "bad") {
    return { error: "number" }
  }
  if (low === null && high === null) {
    return { error: "empty" }
  }
  if (low !== null && high !== null) {
    return low < high
      ? { filter: { kind: "bandpass", low_hz: low, high_hz: high } }
      : { error: "order" }
  }
  if (low !== null) {
    return { filter: { kind: "highpass", low_hz: low } }
  }
  return { filter: { kind: "lowpass", high_hz: high ?? 0 } }
}

/** True when the filter is one of the menu's presets. */
export function isPreset(filter: WaveFilter): boolean {
  return FILTER_PRESETS.some((preset) => sameFilter(preset, filter))
}

/** What the 自訂… inputs start with for a filter. */
export function filterInputs(filter: WaveFilter): {
  low: string
  high: string
} {
  switch (filter.kind) {
    case "none":
      return { low: "", high: "" }
    case "highpass":
      return { low: String(filter.low_hz), high: "" }
    case "lowpass":
      return { low: "", high: String(filter.high_hz) }
    case "bandpass":
      return { low: String(filter.low_hz), high: String(filter.high_hz) }
  }
}
