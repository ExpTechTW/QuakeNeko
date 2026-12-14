import {
  DEFAULT_MONITOR_SETTINGS,
  type MessageView,
  type MonitorCommand,
  type MonitorSettings,
} from "@/engine/client.ts"

/**
 * The auto monitor's settings as the page keeps them (docs/DESIGN.md, "Auto
 * monitor", Contract): one `localStorage` entry, read back field by field so
 * one broken value does not reset the rest.
 */
export const MONITOR_SETTINGS_KEY = "qn.monitor.v4"
const LEGACY_V3_KEY = "qn.monitor.v3"
const LEGACY_V2_KEY = "qn.monitor.v2"
const LEGACY_MONITOR_SETTINGS_KEY = "qn.monitor.v1"
const LEGACY_DEFAULT_STEP_S = 15
const LEGACY_DEFAULT_WINDOW_S = 240
const LEGACY_V2_DEFAULT_WINDOW_S = 3600

export const STEP_RANGE = { min: 5, max: 300 } as const
export const WINDOW_RANGE = { min: 60, max: 3600 } as const
export const THRESHOLD_RANGE = { min: 0, max: 9 } as const
/** The association window must hold at least this many cycles. */
export const WINDOW_STEPS = 2

type Store = Pick<Storage, "getItem" | "setItem">

function browserStorage(): Store | null {
  try {
    return localStorage
  } catch {
    return null
  }
}

export type Checked<T> = { value: T } | { error: MessageView }

function fail(
  key: string,
  args: Record<string, string> = {}
): {
  error: MessageView
} {
  return { error: { key, args } }
}

function parseNumber(text: string): number | null {
  const trimmed = text.trim()
  if (trimmed === "") {
    return null
  }
  const value = Number(trimmed)
  return Number.isFinite(value) ? value : null
}

function inRange(value: number, range: { min: number; max: number }): boolean {
  return value >= range.min && value <= range.max
}

function rangeError(range: { min: number; max: number }) {
  return fail("monitor.invalid_range", {
    min: String(range.min),
    max: String(range.max),
  })
}

/** 週期: whole seconds within `STEP_RANGE`. */
export function checkStep(text: string): Checked<number> {
  const value = parseNumber(text)
  if (value === null) {
    return fail("monitor.invalid_number")
  }
  if (!Number.isInteger(value)) {
    return fail("monitor.invalid_integer")
  }
  if (!inRange(value, STEP_RANGE)) {
    return rangeError(STEP_RANGE)
  }
  return { value }
}

/** 關聯視窗: whole seconds within `WINDOW_RANGE`, at least `WINDOW_STEPS` cycles. */
export function checkWindow(text: string, step: number): Checked<number> {
  const value = parseNumber(text)
  if (value === null) {
    return fail("monitor.invalid_number")
  }
  if (!Number.isInteger(value)) {
    return fail("monitor.invalid_integer")
  }
  if (!inRange(value, WINDOW_RANGE)) {
    return rangeError(WINDOW_RANGE)
  }
  if (value < step * WINDOW_STEPS) {
    return fail("monitor.invalid_window_step", {
      min: String(step * WINDOW_STEPS),
    })
  }
  return { value }
}

/** 通知門檻: a magnitude within `THRESHOLD_RANGE`, kept to one decimal. */
export function checkThreshold(text: string): Checked<number> {
  const value = parseNumber(text)
  if (value === null) {
    return fail("monitor.invalid_number")
  }
  if (!inRange(value, THRESHOLD_RANGE)) {
    return rangeError(THRESHOLD_RANGE)
  }
  return { value: Math.round(value * 10) / 10 }
}

const STATION_CODE = /^[A-Z0-9]{1,2}\.[A-Z0-9]{1,5}$/

/**
 * 排除測站: `NET.STA` codes separated by commas (spaces and new lines also
 * separate). Upper-cased, duplicates dropped, first-seen order kept.
 */
export function checkExclude(text: string): Checked<string[]> {
  const codes: string[] = []
  for (const part of text.split(/[\s,，、]+/)) {
    const code = part.trim().toUpperCase()
    if (code === "") {
      continue
    }
    if (!STATION_CODE.test(code)) {
      return fail("monitor.invalid_station", { code: part.trim() })
    }
    if (!codes.includes(code)) {
      codes.push(code)
    }
  }
  return { value: codes }
}

/** The text field form of an exclusion list. */
export function excludeText(codes: string[]): string {
  return codes.join(", ")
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
  const step = readNumber(raw.step_s, checkStep, base.step_s)
  const window = readNumber(
    raw.window_s,
    (text) => checkWindow(text, step),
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
      checkThreshold,
      base.notify_magnitude
    ),
    sound: typeof raw.sound === "boolean" ? raw.sound : base.sound,
    popup: typeof raw.popup === "boolean" ? raw.popup : base.popup,
    autostart:
      typeof raw.autostart === "boolean" ? raw.autostart : base.autostart,
    exclude: exclude && "value" in exclude ? exclude.value : [...base.exclude],
  }
}

/** The saved settings, or `DEFAULT_MONITOR_SETTINGS`. */
export function readMonitorSettings(
  storage: Store | null = browserStorage()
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
          ? (storage?.getItem(LEGACY_MONITOR_SETTINGS_KEY) ?? null)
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
          const sanitized = sanitizeMonitorSettings(migrated)
          writeMonitorSettings(sanitized, storage)
          return sanitized
        }
      }
    }
  } catch {
    raw = null
  }
  return sanitizeMonitorSettings(raw)
}

export function writeMonitorSettings(
  settings: MonitorSettings,
  storage: Store | null = browserStorage()
): void {
  if (!storage) {
    return
  }
  try {
    storage.setItem(MONITOR_SETTINGS_KEY, JSON.stringify(settings))
  } catch {
    // Blocked storage keeps the settings for this session only.
  }
}

export function sameMonitorSettings(
  a: MonitorSettings,
  b: MonitorSettings
): boolean {
  return (
    a.step_s === b.step_s &&
    a.window_s === b.window_s &&
    a.notify_magnitude === b.notify_magnitude &&
    a.sound === b.sound &&
    a.popup === b.popup &&
    a.autostart === b.autostart &&
    a.exclude.length === b.exclude.length &&
    a.exclude.every((code, index) => code === b.exclude[index])
  )
}

/** `monitor_configure` with every setting. */
export function configureCommand(settings: MonitorSettings): MonitorCommand {
  return {
    type: "monitor_configure",
    step_s: settings.step_s,
    window_s: settings.window_s,
    notify_magnitude: settings.notify_magnitude,
    sound: settings.sound,
    popup: settings.popup,
    autostart: settings.autostart,
    exclude: [...settings.exclude],
  }
}

/** What the page sends at startup: configure, then start when `autostart` is set. */
export function startupCommands(settings: MonitorSettings): MonitorCommand[] {
  const commands = [configureCommand(settings)]
  if (settings.autostart) {
    commands.push({ type: "monitor_start" })
  }
  return commands
}

const started = new WeakSet<object>()

/**
 * Sends the startup commands once per engine, in order. A rejected command
 * stops the chain (a start must not run on settings the engine refused).
 */
export async function startMonitorOnce(
  engine: { monitor(cmd: MonitorCommand): Promise<void> },
  settings: MonitorSettings
): Promise<void> {
  if (started.has(engine)) {
    return
  }
  started.add(engine)
  for (const command of startupCommands(settings)) {
    await engine.monitor(command)
  }
}
