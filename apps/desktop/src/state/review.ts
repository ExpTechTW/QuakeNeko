import { useCallback, useEffect, useState } from "react"

import type { EngineClient, EventView, ReviewRef } from "@/engine/client.ts"
import { stationKey } from "@/engine/nslc.ts"
import type { HistorySourceOption } from "@/engine/sources.ts"
import { noticeHub } from "./hub.ts"

/**
 * The review hand-off (docs/UI_REDESIGN.md 3.2): any event reaches the
 * review desk (the manual window) in one action, `reviewEvent`. The shell
 * focuses an open review desk without unsaved changes and hands it the
 * reference, or opens one with it (src-tauri/src/review.rs). The desk then
 * loads the event's data scope through the History query
 * (src/shell/HistoryQueryBar.tsx).
 */

/** The data scope starts this long before the origin time. */
export const REVIEW_LEAD_S = 30
/** And ends this long after it. */
export const REVIEW_TAIL_S = 150

/** `NET.STA`, as src-tauri/src/review.rs accepts it. */
const STATION_CODE = /^[A-Za-z0-9_-]{1,16}\.[A-Za-z0-9_-]{1,16}$/

/** The `NET.STA` of each pick's station, in first-seen order, once each. */
export function pickStations(picks: readonly { nslc: string }[]): string[] {
  const out: string[] = []
  for (const pick of picks) {
    const code = stationKey(pick.nslc.trim())
    if (STATION_CODE.test(code) && !out.includes(code)) {
      out.push(code)
    }
  }
  return out
}

/** The origin time, else the catalogue time, else the earliest pick time. */
function eventTime(
  view: Pick<EventView, "origin" | "reference" | "picks">
): number | null {
  const origin = view.origin?.time
  if (origin !== null && origin !== undefined && Number.isFinite(origin)) {
    return origin
  }
  const reference = view.reference?.time
  if (reference !== undefined && Number.isFinite(reference)) {
    return reference
  }
  const times = view.picks
    .map((pick) => pick.time)
    .filter((time) => Number.isFinite(time))
  return times.length > 0 ? Math.min(...times) : null
}

/**
 * The reference of the event `view` shows, or null when it names none: a
 * saved event (its file), else an automatic one (its id), else a catalogue
 * earthquake (its id). A saved file comes first: the review desk can open
 * it, picks and all, while an automatic event lives in the live engine
 * only.
 */
export function reviewRefOf(
  view: Pick<EventView, "path" | "auto_id" | "reference" | "origin" | "picks">
): ReviewRef | null {
  const time = eventTime(view)
  const stations = pickStations(view.picks)
  if (view.path) {
    return { kind: "saved", id: view.path, time, stations }
  }
  if (view.auto_id) {
    return { kind: "auto", id: view.auto_id, time, stations }
  }
  if (view.reference) {
    return { kind: "catalog", id: view.reference.catalog_id, time, stations }
  }
  return null
}

/** What the review desk loads for an event. */
export interface ReviewScope {
  /** Origin time − 30 s. */
  t0: number
  /** Origin time + 150 s. */
  t1: number
  /** `NET.STA` of its picks; empty when unknown. */
  stations: string[]
}

/** The data scope of `ref`, or null without an origin time. */
export function reviewScope(ref: ReviewRef): ReviewScope | null {
  if (ref.time === null || !Number.isFinite(ref.time)) {
    return null
  }
  return {
    t0: ref.time - REVIEW_LEAD_S,
    t1: ref.time + REVIEW_TAIL_S,
    stations: [...ref.stations],
  }
}

/**
 * History keys (`<source id>|NET.STA`) for `stations`, a one-off target
 * list for the review fetch (`buildHistoryTargets`): each on the first FDSN
 * archive, which fetches `NET.STA.*.*` and whose fallbacks the engine
 * resolves. Never stored: the saved selection (`stations.history_selection`)
 * stays the user's. Empty when no station is known or no FDSN archive is
 * listed: the fetch then takes the selection, as a catalogue row in the
 * manual window does.
 */
export function scopeKeys(
  sources: readonly HistorySourceOption[],
  stations: readonly string[]
): string[] {
  const fdsn = sources.find((src) => src.protocol === "fdsn")
  if (!fdsn) {
    return []
  }
  return stations.map((code) => `${fdsn.id}|${code}`)
}

/** A reference from init params or a notice, checked; null when malformed. */
export function parseReviewRef(raw: unknown): ReviewRef | null {
  if (typeof raw !== "object" || raw === null) {
    return null
  }
  const value = raw as Record<string, unknown>
  const kind = value.kind
  if (kind !== "auto" && kind !== "catalog" && kind !== "saved") {
    return null
  }
  const id = typeof value.id === "string" ? value.id.trim() : ""
  if (id === "") {
    return null
  }
  const time =
    typeof value.time === "number" && Number.isFinite(value.time)
      ? value.time
      : null
  const stations = Array.isArray(value.stations)
    ? value.stations.filter(
        (code): code is string =>
          typeof code === "string" && STATION_CODE.test(code)
      )
    : []
  return { kind, id, time, stations: [...new Set(stations)] }
}

/**
 * The one review action: shows `ref` on the review desk. An open desk
 * without unsaved changes is focused and handed it; otherwise a new one
 * opens with it.
 */
export function reviewEvent(
  engine: EngineClient,
  ref: ReviewRef
): Promise<void> {
  return engine.openManualWindow({ tab: "history", event: ref })
}

/** One event the review desk was asked to review. */
export interface ReviewRequest {
  /** Grows with each request, so the same event asked again loads again. */
  seq: number
  ref: ReviewRef
}

/**
 * The event this review desk was last asked to review and not yet loaded:
 * the one it opened with (`initial`, from its init params), then each one
 * the shell hands over (a `review` notice). `done(seq)` marks a request
 * loaded, so a History query bar mounted later does not load it again.
 */
export function useReviewRequest(
  engine: EngineClient,
  initial: ReviewRef | null
): { request: ReviewRequest | null; done: (seq: number) => void } {
  const [state, setState] = useState<{
    seq: number
    request: ReviewRequest | null
  }>(() => ({
    seq: initial ? 1 : 0,
    request: initial ? { seq: 1, ref: initial } : null,
  }))
  useEffect(
    () =>
      noticeHub(engine).listen((notice) => {
        if (notice.type !== "review") {
          return
        }
        const ref = parseReviewRef(notice.event)
        if (ref) {
          setState((prev) => ({
            seq: prev.seq + 1,
            request: { seq: prev.seq + 1, ref },
          }))
        }
      }),
    [engine]
  )
  const done = useCallback((seq: number) => {
    setState((prev) =>
      prev.request?.seq === seq ? { ...prev, request: null } : prev
    )
  }, [])
  return { request: state.request, done }
}
