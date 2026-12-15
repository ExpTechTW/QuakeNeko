import type {
  MessageView,
  MonitorCommand,
  MonitorLimits,
  MonitorSettings,
} from "@/engine/client.ts"

/**
 * The auto monitor's settings form (docs/DESIGN.md, "Auto monitor"). The
 * engine owns the settings (`ConfigView.monitor`) and the ranges
 * (`ConfigView.limits.monitor`, docs/STATE.md R6); these validators check a
 * typed value against those ranges so the form can say why before anything
 * is sent. The shell checks again and stores only what passes.
 */

/** The association window must hold at least this many cycles. */
export const WINDOW_STEPS = 2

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

function inRange(value: number, [min, max]: [number, number]): boolean {
  return value >= min && value <= max
}

function rangeError([min, max]: [number, number]) {
  return fail("monitor.invalid_range", {
    min: String(min),
    max: String(max),
  })
}

/** 週期: whole seconds within `limits.step_s`. */
export function checkStep(
  text: string,
  limits: MonitorLimits
): Checked<number> {
  const value = parseNumber(text)
  if (value === null) {
    return fail("monitor.invalid_number")
  }
  if (!Number.isInteger(value)) {
    return fail("monitor.invalid_integer")
  }
  if (!inRange(value, limits.step_s)) {
    return rangeError(limits.step_s)
  }
  return { value }
}

/** 關聯視窗: whole seconds within `limits.window_s`, at least `WINDOW_STEPS` cycles. */
export function checkWindow(
  text: string,
  step: number,
  limits: MonitorLimits
): Checked<number> {
  const value = parseNumber(text)
  if (value === null) {
    return fail("monitor.invalid_number")
  }
  if (!Number.isInteger(value)) {
    return fail("monitor.invalid_integer")
  }
  if (!inRange(value, limits.window_s)) {
    return rangeError(limits.window_s)
  }
  if (value < step * WINDOW_STEPS) {
    return fail("monitor.invalid_window_step", {
      min: String(step * WINDOW_STEPS),
    })
  }
  return { value }
}

/** 通知門檻: a magnitude within `limits.notify_magnitude`, kept to one decimal. */
export function checkThreshold(
  text: string,
  limits: MonitorLimits
): Checked<number> {
  const value = parseNumber(text)
  if (value === null) {
    return fail("monitor.invalid_number")
  }
  if (!inRange(value, limits.notify_magnitude)) {
    return rangeError(limits.notify_magnitude)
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
