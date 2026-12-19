import type {
  AutoEventItem,
  MessageView,
  MonitorView,
} from "@/engine/client.ts"
import { depthKm, localStamp } from "@/event/format.ts"

/**
 * Text and tones for the auto monitor (docs/DESIGN.md, "Auto monitor", UI).
 * Every number shown comes from the engine; a missing one is an em dash.
 */

const DASH = "—"

export type MonitorState = MonitorView["state"]

/** The LED tone: running ok, stopped off, too few stations warn, error danger. */
export type MonitorTone = "ok" | "off" | "warn" | "danger"

/** Unknown (no `monitor` notice yet) is off. */
export function monitorTone(state: MonitorState | null): MonitorTone {
  switch (state) {
    case "running":
      return "ok"
    case "no_data":
      return "warn"
    case "error":
      return "danger"
    default:
      return "off"
  }
}

/** The i18n key of the state word, or null before the engine reported one. */
export function monitorStateKey(state: MonitorState | null): string | null {
  return state === null ? null : `monitor.state_${state}`
}

/** True when the monitor is on (its button stops it). */
export function monitorActive(state: MonitorState | null): boolean {
  return state === "running" || state === "no_data" || state === "error"
}

function finite(value: number | null | undefined): value is number {
  return typeof value === "number" && Number.isFinite(value)
}

/** `HH:MM:SS` in the display zone, or an em dash. */
export function clockText(epoch: number | null, offsetSeconds: number): string {
  if (!finite(epoch) || !Number.isFinite(offsetSeconds)) {
    return DASH
  }
  return localStamp(epoch, offsetSeconds).slice(11)
}

/** `12 / 18` (live of total). */
export function stationsText(live: number, total: number): string {
  if (!finite(live) || !finite(total)) {
    return DASH
  }
  return `${live} / ${total}`
}

/** `820 ms`, or an em dash. */
export function msText(ms: number | null): string {
  return finite(ms) ? `${Math.round(ms)} ms` : DASH
}

/** `3.2 s`, or an em dash. */
export function secondsText(seconds: number | null): string {
  return finite(seconds) ? `${seconds.toFixed(1)} s` : DASH
}

/** A count, or an em dash when the engine sent no number. */
export function countText(value: number | null): string {
  return finite(value) ? String(Math.round(value)) : DASH
}

/** `03:40:00–03:50:00`: a replay's window in the display zone. */
export function windowText(
  t0: number | null,
  t1: number | null,
  offsetSeconds: number
): string {
  return `${clockText(t0, offsetSeconds)}–${clockText(t1, offsetSeconds)}`
}

/** `≥`, glued to the number of a lower-bound magnitude (`Mw ≥6.6`). */
export const LOWER_BOUND = "\u2265"

/**
 * The one way the page writes a magnitude (monitor wall, event lists,
 * catalogue rows, map tips, event cards): type, a space, one decimal
 * (`ML 3.4`, `Mw 3.0`, `mb 4.2`). A lower bound (`lowerBound`: the method
 * saturates, the true magnitude may be larger) has `≥` glued to the number
 * (`Mw ≥6.6`). A blank type is `M`; a value that rounds to zero is `0.0`,
 * never `-0.0`. An em dash when there is no finite value.
 */
export function magnitudeLabel(
  value: number | null | undefined,
  type: string | null | undefined,
  lowerBound = false
): string {
  if (!finite(value)) {
    return DASH
  }
  const text = value.toFixed(1)
  const kind = type?.trim() || "M"
  const bound = lowerBound ? LOWER_BOUND : ""
  return `${kind} ${bound}${text === "-0.0" ? "0.0" : text}`
}

/** `ML 3.4` (`Mw ≥6.6` for a lower bound), or an em dash without one. */
export function magnitudeBadge(item: Pick<AutoEventItem, "magnitude">): string {
  return magnitudeLabel(
    item.magnitude?.value,
    item.magnitude?.type,
    item.magnitude?.lower_bound === true
  )
}

/** `23.85°N 121.60°E` (south and west as such), or an em dash. */
export function latLonText(lat: number | null, lon: number | null): string {
  if (!finite(lat) || !finite(lon)) {
    return DASH
  }
  const ns = lat < 0 ? "S" : "N"
  const ew = lon < 0 ? "W" : "E"
  return `${Math.abs(lat).toFixed(2)}°${ns} ${Math.abs(lon).toFixed(2)}°${ew}`
}

/** The engine's place name, else the epicentre as lat/lon. */
export function placeText(
  item: Pick<AutoEventItem, "place" | "origin">
): string {
  const place = item.place?.trim()
  if (place) {
    return place
  }
  return latLonText(item.origin.lat, item.origin.lon)
}

/**
 * `12.0 km`, or an em dash: an automatic event's depth (the monitor never
 * holds one fixed; an event's own origin is written with `depthText` in
 * `event/format.ts`).
 */
export function depthText(km: number | null): string {
  return depthKm(km, false, 1)
}

/** `MM-DD HH:MM:SS` of the origin in the display zone. */
export function originStamp(
  epoch: number | null,
  offsetSeconds: number
): string {
  if (!finite(epoch)) {
    return DASH
  }
  return localStamp(epoch, offsetSeconds).slice(5)
}

/** `14/8`: picks and stations. */
export function picksText(
  item: Pick<AutoEventItem, "picks" | "stations">
): string {
  return `${countText(item.picks)}/${countText(item.stations)}`
}

/** The status chip: `更新中 r3`, `定案` or `撤銷`. */
export function statusChip(
  item: Pick<AutoEventItem, "status" | "revision">
): MessageView {
  switch (item.status) {
    case "open":
      return {
        key: "monitor.status_open",
        args: { revision: countText(item.revision) },
      }
    case "final":
      return { key: "monitor.status_final", args: {} }
    case "withdrawn":
      return { key: "monitor.status_withdrawn", args: {} }
  }
}

type Fill = (key: string, args: Record<string, string>) => string

/** `ML 3.4 自動定位`. */
export function alertTitle(
  item: Pick<AutoEventItem, "magnitude">,
  text: Fill
): string {
  return text("monitor.alert_title", { mag: magnitudeBadge(item) })
}

/** `深 12 km`: the alert's depth, whole kilometres. */
export function alertDepth(
  item: Pick<AutoEventItem, "origin">,
  text: Fill
): string {
  const depth = item.origin.depth_km
  return text("monitor.alert_depth", {
    km: finite(depth) ? String(Math.round(depth)) : DASH,
  })
}

/** `23.85°N 121.60°E · 深 12 km · 03:43:20` (the place instead of lat/lon when known). */
export function alertBody(
  item: Pick<AutoEventItem, "place" | "origin">,
  offsetSeconds: number,
  text: Fill
): string {
  return [
    placeText(item),
    alertDepth(item, text),
    clockText(item.origin.time, offsetSeconds),
  ].join(" · ")
}
