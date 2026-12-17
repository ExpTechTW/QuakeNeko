import type { EventView, MonitorPickItem, PickItem } from "@/engine/client.ts"
import type { ThemeName } from "@/lib/tokens.ts"
import type { PickDisplay } from "@/state/workspace.ts"
import { stationOf } from "@/state/workspace.ts"
import { HIT_PX, pickLabel } from "./interact.ts"

/**
 * Pick markers on the wave rows (docs/DESIGN.md, "Workspace", Display). A
 * pick belongs to a station: it shows on every row of that station, with its
 * label filled on the channel it was made on.
 */

/** Whose pick it is: the current event's, another event's, or no event's. */
export type MarkOwner = "current" | "other" | "unassociated"

export interface WaveMark {
  id: string
  /** The channel the pick was made on. */
  nslc: string
  /** `NET.STA`. */
  station: string
  phase: string
  time: number
  polarity: string
  weight: number
  owner: MarkOwner
  eventId: string | null
  /** The display number `#n` of the pick's event; null when unassociated. */
  number: number | null
  method: string
  probability: number | null
}

type Workspace = Pick<
  EventView,
  "picks" | "other_picks" | "events" | "current_id"
>

function markOf(
  pick: PickItem,
  owner: MarkOwner,
  numbers: Map<string, number>
): WaveMark {
  return {
    id: pick.id,
    nslc: pick.nslc,
    station: stationOf(pick.nslc),
    phase: pick.phase,
    time: pick.time,
    polarity: pick.polarity,
    weight: pick.weight,
    owner,
    eventId: pick.event_id,
    number:
      pick.event_id === null ? null : (numbers.get(pick.event_id) ?? null),
    method: pick.method,
    probability: pick.probability,
  }
}

/**
 * Every marker to draw: the current event's picks, then (with `all`) the
 * other events' picks and the unassociated ones. With `current` only the
 * current event's picks are drawn.
 */
export function waveMarks(
  event: Workspace | null,
  display: PickDisplay
): WaveMark[] {
  if (!event) {
    return []
  }
  const numbers = new Map(event.events.map((item) => [item.id, item.number]))
  const marks = event.picks.map((pick) => markOf(pick, "current", numbers))
  if (display === "current") {
    return marks
  }
  for (const pick of event.other_picks) {
    const owner =
      pick.event_id === null
        ? "unassociated"
        : pick.event_id === event.current_id
          ? "current"
          : "other"
    marks.push(markOf(pick, owner, numbers))
  }
  return marks
}

/**
 * A live auto-monitor pick as a marker, drawn by the same rules as the
 * workspace's (docs/DESIGN.md, "Phase colours"): a pick of a monitor event
 * is the current event's (solid, phase colour), one of no event is
 * unassociated (grey dashed, `P?`). The monitor gives no polarity, weight or
 * event number.
 */
export function autoPickMark(
  pick: Pick<
    MonitorPickItem,
    "id" | "nslc" | "phase" | "time" | "probability" | "method" | "auto_id"
  >
): WaveMark {
  return {
    id: pick.id,
    nslc: pick.nslc,
    station: stationOf(pick.nslc),
    phase: pick.phase,
    time: pick.time,
    polarity: "",
    weight: 0,
    owner: pick.auto_id === null ? "unassociated" : "current",
    eventId: pick.auto_id,
    number: null,
    method: pick.method,
    probability: pick.probability,
  }
}

/** Markers grouped by `NET.STA`, so each row finds its station's at once. */
export function marksByStation(marks: WaveMark[]): Map<string, WaveMark[]> {
  const out = new Map<string, WaveMark[]>()
  for (const mark of marks) {
    const list = out.get(mark.station)
    if (list) {
      list.push(mark)
    } else {
      out.set(mark.station, [mark])
    }
  }
  return out
}

/**
 * The label: `P▲2` for the current event (polarity, weight above 0), `P·2`
 * for event #2's pick, `P?` for an unassociated one.
 */
export function markLabel(
  mark: Pick<WaveMark, "phase" | "polarity" | "weight" | "owner" | "number">
): string {
  if (mark.owner === "unassociated") {
    return `${mark.phase}?`
  }
  if (mark.owner === "other") {
    return mark.number === null ? mark.phase : `${mark.phase}·${mark.number}`
  }
  return pickLabel(mark.phase, mark.polarity, mark.weight)
}

/** `0.87`, or an em dash for a pick without a probability. */
export function probabilityText(probability: number | null): string {
  return probability !== null && Number.isFinite(probability)
    ? probability.toFixed(2)
    : "—"
}

function grabbable(mark: WaveMark): boolean {
  return (
    (mark.phase === "P" || mark.phase === "S") && Number.isFinite(mark.time)
  )
}

/**
 * The marker a pointer at `time` grabs: within `maxPixels` on screen, the
 * current event's markers win over the others, and the nearest in time wins
 * after that (docs/DESIGN.md, "Pick selection"). Only P and S markers can be
 * grabbed.
 */
export function hitMark(
  marks: WaveMark[],
  time: number,
  pixelsPerSecond: number,
  maxPixels = HIT_PX
): WaveMark | null {
  if (!(pixelsPerSecond > 0) || !Number.isFinite(time)) {
    return null
  }
  const limit = maxPixels / pixelsPerSecond
  let best: WaveMark | null = null
  let bestRank = Infinity
  let bestDist = Infinity
  for (const mark of marks) {
    if (!grabbable(mark)) {
      continue
    }
    const dist = Math.abs(mark.time - time)
    if (dist > limit) {
      continue
    }
    const rank = mark.owner === "current" ? 0 : 1
    if (rank < bestRank || (rank === bestRank && dist < bestDist)) {
      best = mark
      bestRank = rank
      bestDist = dist
    }
  }
  return best
}

/** Whether the pick with `id` is still in the workspace. */
export function hasPick(
  event: Pick<EventView, "picks" | "other_picks"> | null,
  id: string | null
): boolean {
  if (!event || id === null) {
    return false
  }
  return (
    event.picks.some((pick) => pick.id === id) ||
    event.other_picks.some((pick) => pick.id === id)
  )
}

/** The pick with `id`, wherever it is in the workspace. */
export function findPick(
  event: Pick<EventView, "picks" | "other_picks"> | null,
  id: string | null
): PickItem | null {
  if (!event || id === null) {
    return null
  }
  return (
    event.picks.find((pick) => pick.id === id) ??
    event.other_picks.find((pick) => pick.id === id) ??
    null
  )
}

/** A picked arrival's colour: `--phase-p` (blue) or `--phase-s` (purple). */
export function phaseColor(phase: string): string {
  return phase === "P"
    ? "var(--phase-p)"
    : phase === "S"
      ? "var(--phase-s)"
      : "var(--foreground)"
}

/**
 * A theoretical (predicted) arrival's colour: `--phase-p-pred` (teal) or
 * `--phase-s-pred` (pink), hues of their own, apart from the picked
 * `--phase-p` (blue) and `--phase-s` (purple). Drawn dashed at
 * `ARRIVAL_OPACITY` with a `~P` / `~S` label, the same in the monitor wall
 * and the review desk (docs/DESIGN.md, "Phase colours"; docs/UI_REDESIGN.md
 * section 2, decision 7).
 */
export function arrivalColor(phase: string): string {
  return phase === "P"
    ? "var(--phase-p-pred)"
    : phase === "S"
      ? "var(--phase-s-pred)"
      : "var(--muted-foreground)"
}

/**
 * A theoretical arrival's opacity, dashed in its phase's colour: 60% in the
 * dark theme, 70% in the light one, where 60% gave about 2.6:1 on the plot
 * (`--background`) and 70% reaches 3:1 (`src/lib/contrast.test.ts`).
 */
export const ARRIVAL_OPACITY: Record<ThemeName, number> = {
  dark: 0.6,
  light: 0.7,
}

/** A stale theoretical arrival (the picks changed since the location) fades further. */
export const ARRIVAL_STALE_OPACITY = 0.3

/** Unassociated picks are grey whatever their phase. */
export function markColor(mark: Pick<WaveMark, "phase" | "owner">): string {
  return mark.owner === "unassociated"
    ? "var(--muted-foreground)"
    : phaseColor(mark.phase)
}
