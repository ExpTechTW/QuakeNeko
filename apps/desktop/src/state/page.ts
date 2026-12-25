import type {
  EngineNotice,
  EventView,
  HistoryView,
  MseedLoadedView,
  ProgressView,
  SourceStatusView,
} from "@/engine/client.ts"
import {
  initialSession,
  reduceNotice,
  type SessionState,
} from "@/engine/session.ts"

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
  mseed: null,
  history: null,
  sources: [],
  version: "",
}

/**
 * The session after `notice`, shared with the one before (`shareEqual`): a
 * notice that repeats what the page holds changes nothing, so nothing
 * renders for it.
 */
export function reducePage(
  state: PageSession,
  notice: EngineNotice
): PageSession {
  return shareEqual(state, fold(state, notice))
}

function fold(state: PageSession, notice: EngineNotice): PageSession {
  const base = reduceNotice(state, notice) as PageSession
  switch (notice.type) {
    case "event":
      return {
        ...base,
        event: shareEvent(state.event, notice.event),
        jobProgress: notice.event.progress,
      }
    case "stations": {
      if (state.mseed === null) {
        return base
      }
      const channels = notice.stations.flatMap((st) =>
        st.channels.map((ch) => ({
          net: st.id.net,
          sta: st.id.sta,
          loc: ch.loc,
          cha: ch.cha,
        }))
      )
      return {
        ...base,
        mseed: channels.length === 0 ? null : { ...state.mseed, channels },
      }
    }
    case "mseed_loaded":
      return {
        ...base,
        mseed: notice.mseed,
        history: base.history?.state === "error" ? null : base.history,
      }
    case "history": {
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
    case "sources":
      return { ...base, sources: notice.sources }
    default:
      return base
  }
}

/** The span of the loaded data: a finished history fetch's, else the files'. */
export function loadedSpan({
  history,
  mseed,
}: Pick<PageSession, "history" | "mseed">): { t0: number; t1: number } | null {
  if (
    history?.state === "ready" &&
    history.t0 !== null &&
    history.t1 !== null
  ) {
    return { t0: history.t0, t1: history.t1 }
  }
  return mseed && mseed.t0 !== null && mseed.t1 !== null ? mseed : null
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
  const shared = shareEqual(prev, { ...next, progress: prev.progress })
  return shared === prev ? prev : { ...shared, progress: next.progress }
}
