import { useCallback, useEffect, useSyncExternalStore } from "react"

import type {
  CatalogItem,
  EngineClient,
  EventView,
  ReviewRef,
} from "@/engine/client.ts"
import { stationKey } from "@/engine/nslc.ts"
import type { HistorySourceOption } from "@/engine/sources.ts"
import { noticeHub } from "./hub.ts"
import type { OpenAction } from "./workspace.ts"

/**
 * The review hand-off (docs/DESIGN.md, "Review hand-off"): any event reaches
 * the review desk (the manual window) in one action, `reviewEvent`. The shell
 * focuses an open review desk without unsaved changes and hands it the
 * reference, or opens one with it (src-tauri/src/review.rs). The desk then
 * loads the event's data scope through the History query
 * (src/shell/HistoryQueryBar.tsx), and the event's own picks and origin on
 * it (`loadReview`).
 */

/**
 * The review window, one pair for every path that opens a review or reads
 * an event's time (a hand-off, a catalogue row in the review desk, a desk
 * opened on an origin's range, an opened event's wave window): it starts
 * this long before the origin time…
 */
export const REVIEW_LEAD_S = 30
/** …and ends this long after it. */
export const REVIEW_TAIL_S = 150

/** The review window around an origin time: − 30 s … + 150 s. */
export function reviewWindow(time: number): { t0: number; t1: number } {
  return { t0: time - REVIEW_LEAD_S, t1: time + REVIEW_TAIL_S }
}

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
 * earthquake (its id). A saved file comes first: it holds the edits made
 * since, while an automatic event's file holds the automatic result.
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
interface ReviewScope {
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
  return { ...reviewWindow(ref.time), stations: [...ref.stations] }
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

/**
 * A hand-off's scope as the history query shows it, until the user changes
 * the query: its real range (the start in whole seconds and the span, which
 * need not be one of the listed spans) and its targets, the event's
 * stations (`scopeKeys`), or null when the fetch takes the user's own
 * selection. 撈取 then fetches the scope again: the same window, the same
 * targets. The stored selection is never written for it.
 */
export interface ScopeQuery {
  /** The hand-off it shows. */
  ref: ReviewRef
  /** The scope's window, as fetched. */
  t0: number
  t1: number
  /** The query's start, whole seconds. */
  start: number
  /** The query's span, seconds. */
  span: number
  /** The event's stations as history keys; null: the user's selection. */
  keys: string[] | null
}

/** What the history query shows for `ref`; null without an origin time. */
export function scopeQuery(
  ref: ReviewRef,
  sources: readonly HistorySourceOption[]
): ScopeQuery | null {
  const scope = reviewScope(ref)
  if (scope === null) {
    return null
  }
  const keys = scopeKeys(sources, scope.stations)
  return {
    ref,
    t0: scope.t0,
    t1: scope.t1,
    start: Math.floor(scope.t0),
    span: Math.round(scope.t1 - scope.t0),
    keys: keys.length > 0 ? keys : null,
  }
}

/** The catalogue's earthquake, as the review desk keeps it. */
type ReferenceOrigin = Pick<
  CatalogItem,
  "time" | "lat" | "lon" | "depth_km" | "magnitude" | "mag_type"
>

/**
 * A catalogue hand-off's earthquake, which the review desk keeps as a
 * reference: the epicentre 測站 sorts by and the magnitude the role chip
 * shows while the desk has none of its own. Never a located origin, and it
 * creates no event. `origin` comes from the catalogue the desk mirrors
 * (null until it lists `id`); `time` is the hand-off's.
 */
interface DeskReference {
  id: string
  time: number | null
  origin: ReferenceOrigin | null
}

/**
 * What loads `ref`'s own picks and origin on the review desk: an automatic
 * event by id (a manual engine reads the file the live engine wrote,
 * qn-engine `open_auto_event`), a saved event by file. Null for a
 * catalogue earthquake: its data scope is all there is to load.
 */
export function reviewOpen(ref: ReviewRef): OpenAction | null {
  switch (ref.kind) {
    case "auto":
      return { kind: "open_auto_event", id: ref.id }
    case "saved":
      return { kind: "open_event", path: ref.id }
    case "catalog":
      return null
  }
}

/** The scope fetch a hand-off starts. */
export interface ScopeFetch {
  t0: number
  t1: number
  /** Starts it (`fetchHistory`); rejected when the shell refuses it. */
  run: () => Promise<void>
}

/** The open each engine's last hand-off still waits to send: its cancel. */
const waitingOpens = new WeakMap<EngineClient, () => void>()

/**
 * Loads a hand-off on the review desk: starts its scope `fetch`, then opens
 * the event's own picks and origin (`reviewOpen`) through `open` once that
 * fetch has settled. The open waits because a fetch that lands replaces the
 * manual engine's workspace (qn-engine `on_history_fetch`): an event opened
 * before would be cleared. Settled: the engine reported the scope's window
 * `loading`, then `ready` or `error`, or `error` at once. A failed fetch
 * still opens the event, without waveforms; so does a fetch the shell
 * refuses, and no fetch at all opens it at once. The engine runs fetches in
 * order and drops a superseded one unanswered, so another window loading
 * before this one is an earlier fetch and is ignored, while one loading
 * after it drops the open: that fetch replaces the workspace. So does the
 * engine's next hand-off. Only the engine's notices move it on; it outlives
 * the query bar that started it. Returns the fetch, so its caller reports
 * a refusal.
 */
export function loadReview(
  engine: EngineClient,
  ref: ReviewRef,
  open: (action: OpenAction) => void,
  fetch: ScopeFetch | null
): Promise<void> {
  waitingOpens.get(engine)?.()
  const action = reviewOpen(ref)
  if (fetch === null) {
    if (action !== null) {
      open(action)
    }
    return Promise.resolve()
  }
  if (action === null) {
    return fetch.run()
  }
  let settled = false
  let loading = false
  // What the hub replays to a new listener was sent before this fetch.
  let replaying = true
  const finish = (opens: boolean) => {
    if (settled) {
      return
    }
    settled = true
    stop()
    if (waitingOpens.get(engine) === cancel) {
      waitingOpens.delete(engine)
    }
    if (opens) {
      open(action)
    }
  }
  const cancel = () => finish(false)
  const stop = noticeHub(engine).listen((notice) => {
    if (replaying || notice.type !== "history") {
      return
    }
    const { state, t0, t1 } = notice.history
    const scope = t0 === fetch.t0 && t1 === fetch.t1
    if (state === "loading") {
      if (scope) {
        loading = true
      } else if (loading) {
        finish(false)
      }
    } else if (scope && (state === "error" || (state === "ready" && loading))) {
      finish(true)
    }
  })
  replaying = false
  waitingOpens.set(engine, cancel)
  return fetch.run().catch((error: unknown) => {
    finish(true)
    throw error
  })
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
 * What a review desk loaded, for its data scope chip: a handed-off event's
 * scope (`kind` and `id` from its reference), a history query, or files.
 * `stations` is how many stations the fetch asked for.
 */
export type DeskScope =
  | {
      kind: ReviewRef["kind"]
      id: string
      t0: number
      t1: number
      stations: number
    }
  | { kind: "query"; t0: number; t1: number; stations: number }
  | { kind: "file" }

/** The 資料 tab's sources: the history query or file import. */
export type DeskSource = "history" | "file"

/** What the review desk opened with (`open_manual_window`'s init params). */
interface DeskParams {
  source: DeskSource
  /** The range to fetch at once (`t0`, `t1`), or null. */
  range: { t0: number; t1: number } | null
  /** The event handed over (`event`), or null. */
  event: ReviewRef | null
  /** The window's label (`manual-N`), or null when unknown. */
  label: string | null
}

/**
 * The review desk's own state, which its top bar (the scope chip), its 資料
 * tab and the hand-off share. It outlives the 資料 tab, which mounts only
 * while it shows, so a hand-off or a catalogue row's time that comes while
 * the tab is folded or on 測站 waits here, and nothing loads twice when it
 * mounts again.
 */
interface DeskState {
  source: DeskSource
  /** The opening range: the query's first window. */
  range: { t0: number; t1: number } | null
  /** `range` was fetched (or its station picker opened): once per window. */
  rangeDone: boolean
  /** The latest hand-off's number; 0 before any. */
  seq: number
  /** The hand-off not loaded yet. */
  request: ReviewRequest | null
  /** A catalogue row's time for the query, not applied yet. */
  pickTime: { seq: number; t0: number; t1: number } | null
  /** What the desk loaded last; null before anything. */
  scope: DeskScope | null
  /**
   * The latest hand-off's scope, which the history query shows until the
   * user changes the query; null otherwise.
   */
  query: ScopeQuery | null
  /**
   * The latest hand-off's catalogue earthquake, when it was one: kept until
   * the next hand-off, or a history query over a window without its time.
   */
  reference: DeskReference | null
  /** The window's label (`manual-N`). */
  label: string | null
}

interface InjectedDeskParams {
  mode?: string | null
  tab?: string | null
  t0?: number | null
  t1?: number | null
  event?: unknown
  label?: unknown
}

/** The Tauri window's label, without importing the API (null outside it). */
function tauriLabel(): string | null {
  const internals = (
    window as Window & {
      __TAURI_INTERNALS__?: {
        metadata?: { currentWindow?: { label?: unknown } }
      }
    }
  ).__TAURI_INTERNALS__
  const label = internals?.metadata?.currentWindow?.label
  return typeof label === "string" ? label : null
}

/**
 * The review desk's init params (`window.__QN_WINDOW_PARAMS__`, else the
 * URL's `mode`, `tab`, `t0`, `t1`): an event to review shows the history
 * source.
 */
function readDeskParams(): DeskParams {
  if (typeof window === "undefined") {
    return { source: "history", range: null, event: null, label: null }
  }
  const injected = (
    window as Window & { __QN_WINDOW_PARAMS__?: InjectedDeskParams }
  ).__QN_WINDOW_PARAMS__
  const params = new URLSearchParams(window.location.search)
  const modeParam = injected?.mode ?? params.get("mode")
  const tabParam = injected?.tab ?? params.get("tab")
  const rawT0 =
    typeof injected?.t0 === "number" ? injected.t0 : Number(params.get("t0"))
  const rawT1 =
    typeof injected?.t1 === "number" ? injected.t1 : Number(params.get("t1"))
  const validRange =
    Number.isFinite(rawT0) && Number.isFinite(rawT1) && rawT1 > rawT0
  const event = parseReviewRef(injected?.event ?? null)
  const file = tabParam === "file" || modeParam === "file"
  const label =
    tauriLabel() ??
    (typeof injected?.label === "string" ? injected.label : null)
  return {
    source: event || !file ? "history" : "file",
    range: validRange ? { t0: rawT0, t1: rawT1 } : null,
    event,
    label,
  }
}

/** A new desk's state: its opening event is its first hand-off. */
export function initialDesk(params: DeskParams): DeskState {
  return {
    source: params.source,
    range: params.range,
    rangeDone: false,
    seq: params.event ? 1 : 0,
    request: params.event ? { seq: 1, ref: params.event } : null,
    pickTime: null,
    scope: null,
    query: null,
    reference: referenceOf(params.event, null),
    label: params.label,
  }
}

/**
 * The reference a hand-off of `ref` keeps: a catalogue earthquake's id and
 * time, with the origin already known when `current` names the same one;
 * null for any other event.
 */
function referenceOf(
  ref: ReviewRef | null,
  current: DeskReference | null
): DeskReference | null {
  if (ref === null || ref.kind !== "catalog") {
    return null
  }
  if (current !== null && current.id === ref.id) {
    return current
  }
  return { id: ref.id, time: ref.time, origin: null }
}

/** The catalogue item's origin, as `ReferenceOrigin`; null when unusable. */
function originOf(item: CatalogItem): ReferenceOrigin | null {
  if (!Number.isFinite(item.lat) || !Number.isFinite(item.lon)) {
    return null
  }
  return {
    time: item.time,
    lat: item.lat,
    lon: item.lon,
    depth_km: item.depth_km,
    magnitude: item.magnitude,
    mag_type: item.mag_type,
  }
}

/** The review desk's state, as a store; see `DeskState`. */
export class ReviewDesk {
  private state: DeskState
  private readonly listeners = new Set<() => void>()

  constructor(params: DeskParams) {
    this.state = initialDesk(params)
  }

  readonly getState = (): DeskState => this.state

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener)
    return () => {
      this.listeners.delete(listener)
    }
  }

  private update(patch: Partial<DeskState>): void {
    const next = { ...this.state, ...patch }
    const changed = (Object.keys(patch) as (keyof DeskState)[]).some(
      (key) => !Object.is(next[key], this.state[key])
    )
    if (!changed) {
      return
    }
    this.state = next
    for (const listener of Array.from(this.listeners)) {
      listener()
    }
  }

  /**
   * A hand-off: the next request, on the history source. It replaces the
   * last hand-off's query and catalogue reference.
   */
  request(ref: ReviewRef): void {
    const seq = this.state.seq + 1
    this.update({
      seq,
      request: { seq, ref },
      source: "history",
      query: null,
      reference: referenceOf(ref, this.state.reference),
    })
  }

  /** Request `seq` was loaded: a 資料 tab mounted later skips it. */
  done(seq: number): void {
    if (this.state.request?.seq === seq) {
      this.update({ request: null })
    }
  }

  /** A catalogue row's time for the query (`qn:history-pick-time`). */
  pickTime(t0: number, t1: number): void {
    const seq = (this.state.pickTime?.seq ?? 0) + 1
    this.update({ pickTime: { seq, t0, t1 } })
  }

  /** The time `seq` was applied. */
  pickTimeDone(seq: number): void {
    if (this.state.pickTime?.seq === seq) {
      this.update({ pickTime: null })
    }
  }

  setSource(source: DeskSource): void {
    this.update({ source })
  }

  /**
   * What the desk loads now. A history query over a window without the
   * catalogue reference's time drops the reference: that earthquake is no
   * longer what the desk shows.
   */
  setScope(scope: DeskScope | null): void {
    const { reference } = this.state
    const time = reference?.origin?.time ?? reference?.time ?? null
    const elsewhere =
      scope !== null &&
      scope.kind === "query" &&
      (time === null || time < scope.t0 || time > scope.t1)
    this.update(elsewhere ? { scope, reference: null } : { scope })
  }

  /** The hand-off's scope the history query shows; null ends it. */
  setQuery(query: ScopeQuery | null): void {
    this.update({ query })
  }

  /**
   * The catalogue the desk mirrors listed `items`: the reference waiting
   * for its earthquake takes that earthquake's origin.
   */
  resolveReference(items: readonly CatalogItem[]): void {
    const { reference } = this.state
    if (reference === null || reference.origin !== null) {
      return
    }
    const item = items.find((entry) => entry.id === reference.id)
    const origin = item ? originOf(item) : null
    if (origin !== null) {
      this.update({ reference: { ...reference, origin } })
    }
  }

  /** The opening range was fetched, or its picker asked for stations. */
  rangeFetched(): void {
    this.update({ rangeDone: true })
  }
}

const desks = new WeakMap<EngineClient, ReviewDesk>()

/**
 * The review desk of `engine`'s window, made on first use from the window's
 * init params (`params`).
 */
export function reviewDesk(
  engine: EngineClient,
  params: () => DeskParams = readDeskParams
): ReviewDesk {
  let desk = desks.get(engine)
  if (desk === undefined) {
    desk = new ReviewDesk(params())
    desks.set(engine, desk)
  }
  return desk
}

const noSubscribe = () => () => undefined

/**
 * The review desk's catalogue reference origin (`DeskState.reference`), or
 * null without one. `enabled` false (any window but a review desk) reads
 * nothing and makes no desk.
 */
export function useReferenceOrigin(
  engine: EngineClient,
  enabled: boolean
): ReferenceOrigin | null {
  const desk = enabled ? reviewDesk(engine) : null
  return useSyncExternalStore(
    desk ? desk.subscribe : noSubscribe,
    () => desk?.getState().reference?.origin ?? null
  )
}

/** A slice of the review desk's state; re-renders when it changes. */
export function useDesk<T>(
  engine: EngineClient,
  selector: (state: DeskState) => T
): T {
  const desk = reviewDesk(engine)
  return useSyncExternalStore(desk.subscribe, () => selector(desk.getState()))
}

/**
 * Hands each `review` notice to the desk (`ReviewDesk.request`). Mounted
 * once per review desk, for as long as it is open: the notice is said once.
 */
export function useReviewNotices(engine: EngineClient): void {
  useEffect(
    () =>
      noticeHub(engine).listen((notice) => {
        if (notice.type !== "review") {
          return
        }
        const ref = parseReviewRef(notice.event)
        if (ref) {
          reviewDesk(engine).request(ref)
        }
      }),
    [engine]
  )
}

/**
 * Calls `ask` when the shell asks whether this desk may close with unsaved
 * events (docs/DESIGN.md, "Modals"): the dialog it opens gives the answer.
 * Mounted once per review desk.
 */
export function useCloseRequests(engine: EngineClient, ask: () => void): void {
  useEffect(
    () =>
      noticeHub(engine).listen((notice) => {
        if (notice.type === "close_requested") {
          void engine.answerClose(null).catch(() => undefined)
          ask()
        }
      }),
    [ask, engine]
  )
}

/**
 * The desk's pending hand-off and its `done`, for the history query that
 * loads it.
 */
export function useReviewRequest(engine: EngineClient): {
  request: ReviewRequest | null
  done: (seq: number) => void
} {
  const request = useDesk(engine, (state) => state.request)
  const done = useCallback(
    (seq: number) => reviewDesk(engine).done(seq),
    [engine]
  )
  return { request, done }
}
