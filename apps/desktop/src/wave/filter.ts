import type { WaveFilter } from "@/engine/client.ts"
import {
  DEFAULT_FILTER_ORDER,
  FILTER_PRESETS,
  MAX_FILTER_ORDER,
  MIN_FILTER_ORDER,
} from "@/state/filters.ts"
import { sameFilter } from "@/state/workspace.ts"

export type CustomFilterKind = "highpass" | "lowpass" | "bandpass"
export type CustomFilterError = "empty" | "number" | "order" | "filter_order"

export interface CustomFilterOptions {
  /** Explicit filter kind; omitted preserves legacy auto-detect from low/high inputs. */
  kind?: CustomFilterKind
  orderText?: string
  zeroPhase?: boolean
}

function corner(text: string): number | null | "bad" {
  const trimmed = text.trim().replace(",", ".")
  if (trimmed === "") {
    return null
  }
  const value = Number(trimmed)
  return Number.isFinite(value) && value > 0 ? value : "bad"
}

function parseOrder(text: string | undefined): number | "bad" {
  if (text === undefined || text.trim() === "") {
    return DEFAULT_FILTER_ORDER
  }
  const value = Number(text.trim())
  return Number.isInteger(value) &&
    value >= MIN_FILTER_ORDER &&
    value <= MAX_FILTER_ORDER
    ? value
    : "bad"
}

function attachOptions<T extends Exclude<WaveFilter, { kind: "none" }>>(
  base: T,
  order: number,
  zeroPhase: boolean
): T {
  const out = { ...base }
  if (order !== DEFAULT_FILTER_ORDER) {
    out.order = order
  }
  if (zeroPhase) {
    out.zero_phase = true
  }
  return out
}

/**
 * Parses the custom filter form inputs into a `WaveFilter`. Supports explicit
 * `kind` (`highpass` / `lowpass` / `bandpass`), Butterworth order (`1–12`),
 * and zero-phase (two-way) mode.
 */
export function customFilter(
  lowText: string,
  highText: string,
  options: CustomFilterOptions = {}
): { filter: WaveFilter } | { error: CustomFilterError } {
  const order = parseOrder(options.orderText)
  if (order === "bad") {
    return { error: "filter_order" }
  }
  const zeroPhase = Boolean(options.zeroPhase)
  const low = corner(lowText)
  const high = corner(highText)

  if (options.kind === "highpass") {
    if (low === "bad") {
      return { error: "number" }
    }
    if (low === null) {
      return { error: "empty" }
    }
    return {
      filter: attachOptions({ kind: "highpass", low_hz: low }, order, zeroPhase),
    }
  }
  if (options.kind === "lowpass") {
    if (high === "bad") {
      return { error: "number" }
    }
    if (high === null) {
      return { error: "empty" }
    }
    return {
      filter: attachOptions({ kind: "lowpass", high_hz: high }, order, zeroPhase),
    }
  }
  if (options.kind === "bandpass") {
    if (low === "bad" || high === "bad") {
      return { error: "number" }
    }
    if (low === null || high === null) {
      return { error: "empty" }
    }
    return low < high
      ? {
          filter: attachOptions(
            { kind: "bandpass", low_hz: low, high_hz: high },
            order,
            zeroPhase
          ),
        }
      : { error: "order" }
  }

  if (low === "bad" || high === "bad") {
    return { error: "number" }
  }
  if (low === null && high === null) {
    return { error: "empty" }
  }
  if (low !== null && high !== null) {
    return low < high
      ? {
          filter: attachOptions(
            { kind: "bandpass", low_hz: low, high_hz: high },
            order,
            zeroPhase
          ),
        }
      : { error: "order" }
  }
  if (low !== null) {
    return {
      filter: attachOptions({ kind: "highpass", low_hz: low }, order, zeroPhase),
    }
  }
  return {
    filter: attachOptions({ kind: "lowpass", high_hz: high ?? 0 }, order, zeroPhase),
  }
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

/** Full custom-form seed derived from the active `WaveFilter`. */
export function filterFormState(filter: WaveFilter): {
  kind: CustomFilterKind
  low: string
  high: string
  order: string
  zeroPhase: boolean
} {
  switch (filter.kind) {
    case "none":
      return {
        kind: "bandpass",
        low: "1",
        high: "10",
        order: String(DEFAULT_FILTER_ORDER),
        zeroPhase: false,
      }
    case "highpass":
      return {
        kind: "highpass",
        low: String(filter.low_hz),
        high: "10",
        order: String(filter.order ?? DEFAULT_FILTER_ORDER),
        zeroPhase: Boolean(filter.zero_phase),
      }
    case "lowpass":
      return {
        kind: "lowpass",
        low: "1",
        high: String(filter.high_hz),
        order: String(filter.order ?? DEFAULT_FILTER_ORDER),
        zeroPhase: Boolean(filter.zero_phase),
      }
    case "bandpass":
      return {
        kind: "bandpass",
        low: String(filter.low_hz),
        high: String(filter.high_hz),
        order: String(filter.order ?? DEFAULT_FILTER_ORDER),
        zeroPhase: Boolean(filter.zero_phase),
      }
  }
}
