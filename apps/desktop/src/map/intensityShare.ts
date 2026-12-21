import type { IntensityMapView } from "@/engine/client.ts"
import { civilFromDays } from "@/event/format.ts"

/**
 * Sharing the 震度 map as an image: when the toolbar's button may open the
 * dialog, and the file name the dialog offers. The engine draws the image
 * (`renderIntensityPng`); this only decides when and under which name.
 */

/**
 * Whether the shown map can be shared: `ready` once the reading it shows
 * measured a station, else why not: `reading` while a reading runs, or
 * before the first one answered (a fixed window settles first), with none
 * measured yet; `empty` when the shown reading measured none, or the
 * request failed before any answered.
 */
export type IntensityShareState = "ready" | "reading" | "empty"

export function intensityShareState(
  view: Pick<IntensityMapView, "measured"> | null,
  pending: boolean,
  error: string | null
): IntensityShareState {
  if (view && view.measured > 0) {
    return "ready"
  }
  if (pending || (view === null && error === null)) {
    return "reading"
  }
  return "empty"
}

/** The name when the window's end is not a time. */
const FALLBACK_NAME = "quakeneko-intensity.png"

function pad(value: number, width = 2): string {
  return String(value).padStart(width, "0")
}

/**
 * `quakeneko-intensity-YYYYMMDD-HHMMSS.png`, stamped with the end of the
 * window `t1` (the time the map is as of) in the display time zone,
 * `offsetSeconds` east of UTC; whole seconds, rounded down.
 */
export function intensityShareFileName(
  t1: number,
  offsetSeconds: number
): string {
  const seconds = Math.floor(t1 + offsetSeconds)
  if (!Number.isFinite(seconds)) {
    return FALLBACK_NAME
  }
  const days = Math.floor(seconds / 86_400)
  const sod = seconds - days * 86_400
  const date = civilFromDays(days)
  if (date.y < 0 || date.y > 9999) {
    return FALLBACK_NAME
  }
  const day = `${pad(date.y, 4)}${pad(date.m)}${pad(date.d)}`
  const time = `${pad(Math.floor(sod / 3600))}${pad(Math.floor(sod / 60) % 60)}${pad(sod % 60)}`
  return `quakeneko-intensity-${day}-${time}.png`
}
