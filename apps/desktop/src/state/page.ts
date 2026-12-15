import {
  currentEventItem,
  type EngineNotice,
  type EventView,
  type HistoryView,
  type MseedLoadedView,
  type PickItem,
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
  event: EventView | null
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
    return { ...base, event: workspaceView(notice.event) }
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
        remaining.length === 0
          ? null
          : { ...state.mseed, channels: remaining },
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
    return { ...base, history: notice.history }
  }
  if (notice.type === "sources") {
    return { ...base, sources: notice.sources }
  }
  return base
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
