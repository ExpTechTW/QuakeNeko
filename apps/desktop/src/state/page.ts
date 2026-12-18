import {
  currentEventItem,
  type EngineNotice,
  type EventView,
  type HistoryView,
  type MseedLoadedView,
  type PickItem,
  type ProgressView,
  type SavedEvent,
  type SourceStatusView,
} from "@/engine/client.ts"
import {
  initialSession,
  reduceNotice,
  type SessionState,
} from "@/engine/session.ts"

export interface SavedEventsView {
  dir: string
  items: SavedEvent[]
}

/** Engine notices folded into one value, plus what the page adds to them. */
export type PageSession = SessionState & {
  /**
   * The engine's event view, shared with the previous one (`shareEqual`):
   * unchanged parts keep their identity, and a notice that changes only
   * `progress` keeps the whole view, so its `progress` can lag. Read the
   * running job's progress from `jobProgress`.
   */
  event: EventView | null
  /**
   * `progress` of the last event notice, shared like `event`: what the job
   * bar and the read heads draw, without redrawing what reads the event.
   */
  jobProgress: ProgressView | null
  /** `performance.now()` when the last stats notice (and its `now`) arrived. */
  clockAt: number
  savedEvents: SavedEventsView | null
  mseed: MseedLoadedView | null
  history: HistoryView | null
  sources: SourceStatusView[]
  version: string
}

export const initialPage: PageSession = {
  ...initialSession,
  event: null,
  jobProgress: null,
  clockAt: 0,
  savedEvents: null,
  mseed: null,
  history: null,
  sources: [],
  version: "",
}

/**
 * `reduceNotice` plus the event, and `saved_events` until the engine's own
 * reducer handles it (it then sets `savedEvents` itself).
 */
export function reducePage(
  state: PageSession,
  notice: EngineNotice
): PageSession {
  const base = reduceNotice(state, notice) as PageSession
  if (notice.type === "event") {
    const view = workspaceView(notice.event)
    const event = shareEvent(state.event, view)
    const jobProgress = shareEqual(state.jobProgress, view.progress ?? null)
    if (
      base === state &&
      event === state.event &&
      jobProgress === state.jobProgress
    ) {
      return state
    }
    return { ...base, event, jobProgress }
  }
  if (notice.type === "saved_events" && base === state) {
    return { ...base, savedEvents: { dir: notice.dir, items: notice.items } }
  }
  if (notice.type === "stations" && state.mseed !== null) {
    const remaining = notice.stations.flatMap((st) =>
      st.channels.map((ch) => ({
        net: st.id.net,
        sta: st.id.sta,
        loc: ch.loc,
        cha: ch.cha,
      }))
    )
    return {
      ...base,
      mseed:
        remaining.length === 0 ? null : { ...state.mseed, channels: remaining },
    }
  }
  if (notice.type === "mseed_loaded") {
    return {
      ...base,
      mseed: notice.mseed,
      history: base.history?.state === "error" ? null : base.history,
    }
  }
  if (notice.type === "history") {
    // A fetch that replaced the data drops the files' view; one that filled
    // their gaps keeps it.
    const replaced =
      notice.history.state === "ready" && notice.history.merged !== true
    return {
      ...base,
      history: notice.history,
      mseed: replaced ? null : base.mseed,
    }
  }
  if (notice.type === "sources") {
    return { ...base, sources: notice.sources }
  }
  return base
}

/**
 * `next` with every part that deep-equals the same part of `prev` replaced by
 * `prev`'s, so what did not change keeps its identity; `prev` itself when the
 * two are equal. For JSON values: anything but arrays and plain objects is
 * compared with `Object.is`.
 */
export function shareEqual<T>(prev: T, next: T): T {
  if (Object.is(prev, next)) {
    return prev
  }
  if (Array.isArray(prev) && Array.isArray(next)) {
    return shareArray(prev, next) as T
  }
  if (isPlainObject(prev) && isPlainObject(next)) {
    return shareObject(prev, next) as T
  }
  return next
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return false
  }
  const proto = Object.getPrototypeOf(value) as unknown
  return proto === Object.prototype || proto === null
}

function shareArray(prev: unknown[], next: unknown[]): unknown[] {
  let out: unknown[] | null = prev.length === next.length ? null : []
  for (let i = 0; i < next.length; i += 1) {
    const kept = i < prev.length ? shareEqual(prev[i], next[i]) : next[i]
    if (out === null && kept !== prev[i]) {
      out = prev.slice(0, i)
    }
    if (out !== null) {
      out.push(kept)
    }
  }
  return out ?? prev
}

function shareObject(
  prev: Record<string, unknown>,
  next: Record<string, unknown>
): Record<string, unknown> {
  const keys = Object.keys(next)
  let out: Record<string, unknown> | null =
    keys.length === Object.keys(prev).length ? null : {}
  for (let i = 0; i < keys.length; i += 1) {
    const key = keys[i]
    const had = Object.hasOwn(prev, key)
    const kept = had ? shareEqual(prev[key], next[key]) : next[key]
    if (out === null && (!had || kept !== prev[key])) {
      out = {}
      for (const earlier of keys.slice(0, i)) {
        out[earlier] = prev[earlier]
      }
    }
    if (out !== null) {
      out[key] = kept
    }
  }
  return out ?? prev
}

/**
 * The next event view shared with the previous one, or the previous one
 * itself when only `progress` differs: during a job the engine resends the
 * whole view with each progress step, up to 10 Hz.
 */
function shareEvent(prev: EventView | null, next: EventView): EventView {
  if (prev === null) {
    return next
  }
  const shared = shareEqual(prev, next)
  if (shared === prev) {
    return prev
  }
  const before = prev as unknown as Record<string, unknown>
  const after = shared as unknown as Record<string, unknown>
  const keys = Object.keys(after)
  const onlyProgress =
    keys.length === Object.keys(before).length &&
    keys.every(
      (key) =>
        key === "progress" ||
        (Object.hasOwn(before, key) && after[key] === before[key])
    )
  return onlyProgress ? prev : shared
}

function withIds(
  picks: PickItem[] | undefined,
  eventId: string | null
): PickItem[] {
  return (picks ?? []).map((pick) =>
    typeof pick.id === "string" && pick.event_id !== undefined
      ? pick
      : {
          ...pick,
          id: pick.id ?? `${pick.nslc}|${pick.phase}|${pick.time}`,
          event_id: pick.event_id === undefined ? eventId : pick.event_id,
        }
  )
}

/**
 * The event view with the workspace fields filled in when a sender left them
 * out (an engine or a test from before the workspace): no other picks, one
 * event summarised from the view, ids made from channel, phase and time.
 * A complete view is returned as it is.
 */
export function workspaceView(event: EventView): EventView {
  const partial = event as Partial<EventView> & EventView
  const complete =
    Array.isArray(partial.other_picks) &&
    Array.isArray(partial.events) &&
    partial.events.length > 0 &&
    typeof partial.current_id === "string" &&
    typeof partial.unassociated === "number" &&
    partial.picks.every(
      (pick) => typeof pick.id === "string" && pick.event_id !== undefined
    ) &&
    partial.other_picks.every(
      (pick) => typeof pick.id === "string" && pick.event_id !== undefined
    )
  if (complete) {
    return event
  }
  const current =
    typeof partial.current_id === "string"
      ? partial.current_id
      : (partial.events?.[0]?.id ?? "current")
  const other = withIds(partial.other_picks, null)
  const filled: EventView = {
    ...event,
    auto_id: partial.auto_id ?? null,
    picks: withIds(partial.picks, current),
    other_picks: other,
    current_id: current,
    unassociated:
      typeof partial.unassociated === "number"
        ? partial.unassociated
        : other.filter((pick) => pick.event_id === null).length,
    events: partial.events ?? [],
  }
  return filled.events.length > 0
    ? filled
    : { ...filled, events: [currentEventItem(filled)] }
}

/** Reads `savedEvents` defensively: the engine side may not send it yet. */
export function savedEventsOf(session: PageSession): SavedEventsView | null {
  const value = (session as { savedEvents?: unknown }).savedEvents
  if (
    typeof value === "object" &&
    value !== null &&
    Array.isArray((value as SavedEventsView).items)
  ) {
    return value as SavedEventsView
  }
  return null
}
