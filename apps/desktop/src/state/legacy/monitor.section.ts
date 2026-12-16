import {
  DEFAULT_MONITOR_SETTINGS,
  type MonitorLimits,
  type MonitorSettings,
} from "@/engine/client.ts"
import {
  checkExclude,
  checkStep,
  checkThreshold,
  checkWindow,
  WINDOW_STEPS,
  type Checked,
} from "@/monitor/settings.ts"
import type { KeyValueStore } from "../workspace.ts"
import type { LegacySection } from "./index.ts"

/** The page's monitor settings before the engine kept them (docs/STATE.md P11). */
export const MONITOR_SETTINGS_KEY = "qn.monitor.v4"
const LEGACY_V3_KEY = "qn.monitor.v3"
const LEGACY_V2_KEY = "qn.monitor.v2"
const LEGACY_V1_KEY = "qn.monitor.v1"
const LEGACY_DEFAULT_STEP_S = 15
const LEGACY_DEFAULT_WINDOW_S = 240
const LEGACY_V2_DEFAULT_WINDOW_S = 3600

/**
 * The ranges the page accepted when it kept the settings (narrower than the
 * engine's), so a stored value reads back exactly as the page read it.
 */
const PAGE_LIMITS: MonitorLimits = {
  step_s: [5, 300],
  window_s: [60, 3600],
  notify_magnitude: [0, 9],
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value)
}

function readNumber(
  value: unknown,
  check: (text: string) => Checked<number>,
  fallback: number
): number {
  if (typeof value !== "number") {
    return fallback
  }
  const checked = check(String(value))
  return "value" in checked ? checked.value : fallback
}

/** Normalises any value to valid settings; each field falls back on its own. */
export function sanitizeMonitorSettings(raw: unknown): MonitorSettings {
  const base = DEFAULT_MONITOR_SETTINGS
  if (!isRecord(raw)) {
    return { ...base, exclude: [...base.exclude] }
  }
  const step = readNumber(
    raw.step_s,
    (text) => checkStep(text, PAGE_LIMITS),
    base.step_s
  )
  const window = readNumber(
    raw.window_s,
    (text) => checkWindow(text, step, PAGE_LIMITS),
    Math.max(base.window_s, step * WINDOW_STEPS)
  )
  const exclude = Array.isArray(raw.exclude)
    ? checkExclude(
        raw.exclude.filter((code) => typeof code === "string").join(",")
      )
    : null
  return {
    step_s: step,
    window_s: window,
    notify_magnitude: readNumber(
      raw.notify_magnitude,
      (text) => checkThreshold(text, PAGE_LIMITS),
      base.notify_magnitude
    ),
    sound: typeof raw.sound === "boolean" ? raw.sound : base.sound,
    popup: typeof raw.popup === "boolean" ? raw.popup : base.popup,
    autostart:
      typeof raw.autostart === "boolean" ? raw.autostart : base.autostart,
    exclude: exclude && "value" in exclude ? exclude.value : [...base.exclude],
  }
}

/**
 * The saved settings as the page read them: `qn.monitor.v4`, else the
 * newest of v3, v2, v1 with their old defaults moved to the new ones (and
 * autostart turned on), else `DEFAULT_MONITOR_SETTINGS`. Read only: the
 * legacy keys stay until the cleanup (docs/STATE.md C7).
 */
export function readMonitorSettings(
  storage: KeyValueStore | null
): MonitorSettings {
  let raw: unknown = null
  try {
    const text = storage?.getItem(MONITOR_SETTINGS_KEY) ?? null
    if (text !== null) {
      raw = JSON.parse(text) as unknown
    } else {
      const legacyV3 = storage?.getItem(LEGACY_V3_KEY) ?? null
      const legacyV2 =
        legacyV3 === null ? (storage?.getItem(LEGACY_V2_KEY) ?? null) : null
      const legacyV1 =
        legacyV3 === null && legacyV2 === null
          ? (storage?.getItem(LEGACY_V1_KEY) ?? null)
          : null
      const legacy = legacyV3 ?? legacyV2 ?? legacyV1
      if (legacy !== null) {
        const parsed = JSON.parse(legacy) as unknown
        if (isRecord(parsed)) {
          const migrated: Record<string, unknown> = { ...parsed }
          if (migrated.step_s === LEGACY_DEFAULT_STEP_S) {
            migrated.step_s = DEFAULT_MONITOR_SETTINGS.step_s
          }
          if (
            migrated.window_s === LEGACY_DEFAULT_WINDOW_S ||
            (legacyV2 !== null &&
              migrated.window_s === LEGACY_V2_DEFAULT_WINDOW_S)
          ) {
            migrated.window_s = DEFAULT_MONITOR_SETTINGS.window_s
          }
          if (migrated.autostart === false) {
            migrated.autostart = true
          }
          raw = migrated
        }
      }
    }
  } catch {
    raw = null
  }
  return sanitizeMonitorSettings(raw)
}

/** `qn.monitor.v1`–`v4` → the `monitor` section (docs/STATE.md P11). */
const section: LegacySection = {
  section: "monitor",
  keys: [MONITOR_SETTINGS_KEY, LEGACY_V3_KEY, LEGACY_V2_KEY, LEGACY_V1_KEY],
  collect: (storage) => ({ ...readMonitorSettings(storage) }),
}

export default section
