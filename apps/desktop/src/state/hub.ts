import type { EngineClient, EngineNotice } from "@/engine/client.ts"

/** Receives every notice of the webview's engine. */
type NoticeListener = (notice: EngineNotice) => void

/**
 * The notice kinds the engine keeps for a page that subscribes late, in the
 * order it replays them (`RETAINED`, src-tauri/src/notice.rs).
 */
export const RETAINED_NOTICES = [
  "config",
  "responses",
  "status",
  "sources",
  "stations",
  "catalog",
  "saved_events",
  "monitor",
  "auto_events",
  "monitor_picks",
  "monitor_circles",
  "mseed_loaded",
  "history",
  "station_qc",
  "tsunami",
  "problem",
  "event",
] as const satisfies readonly EngineNotice["type"][]

const RETAINED: ReadonlySet<string> = new Set(RETAINED_NOTICES)

/** The notices said once, to the listeners there are then. */
const ONCE: ReadonlySet<string> = new Set([
  "monitor_alert",
  "review",
  "close_requested",
  "tsunami_tab",
] satisfies EngineNotice["type"][])

/**
 * The webview's one `subscribeEvents` call, fanned out to listeners
 * (docs/STATE.md, "The mirror"). A second subscription from the same webview
 * would replace the first in the shell, so everything that needs notices
 * listens here instead.
 *
 * A listener added before `start` gets what the engine sends when the page
 * subscribes. One added later gets what a new subscription would get: the
 * latest notice of each retained kind, in the engine's order, then the last
 * notice when it is another one (never an alert, a review hand-off, a new tab
 * of the tsunami window or the question before closing, which are said once).
 */
export class NoticeHub {
  readonly engine: EngineClient
  private readonly listeners = new Set<NoticeListener>()
  private readonly retained = new Map<string, EngineNotice>()
  private last: EngineNotice | null = null
  private subscription: Promise<void> | null = null

  constructor(engine: EngineClient) {
    this.engine = engine
  }

  /** Subscribes on the first call; every call returns that subscription. */
  start(): Promise<void> {
    this.subscription ??= this.engine.subscribeEvents(this.dispatch)
    return this.subscription
  }

  /** Adds `listener` until the returned function is called. */
  listen(listener: NoticeListener): () => void {
    if (this.subscription !== null) {
      for (const notice of this.replay()) {
        listener(notice)
      }
    }
    this.listeners.add(listener)
    return () => {
      this.listeners.delete(listener)
    }
  }

  /** What a listener added now is given first. */
  replay(): EngineNotice[] {
    const notices: EngineNotice[] = []
    for (const kind of RETAINED_NOTICES) {
      const notice = this.retained.get(kind)
      if (notice) {
        notices.push(notice)
      }
    }
    if (this.last !== null && !notices.includes(this.last)) {
      notices.push(this.last)
    }
    return notices
  }

  /**
   * Kept before it is handed out, so a listener added by another listener
   * gets it once, from the replay. Every listener runs even when one throws;
   * the first error is thrown again afterwards, as it was before the fan-out.
   */
  private readonly dispatch = (notice: EngineNotice): void => {
    if (RETAINED.has(notice.type)) {
      this.retained.set(notice.type, notice)
    }
    // An alert, a review hand-off, a new tab or a question is said once: a
    // listener added later must not raise, load, open or ask it again.
    if (!ONCE.has(notice.type)) {
      this.last = notice
    }
    let failed = false
    let error: unknown = null
    // A copy, so a listener added meanwhile is not called twice; one
    // removed meanwhile is skipped.
    for (const listener of Array.from(this.listeners)) {
      if (!this.listeners.has(listener)) {
        continue
      }
      try {
        listener(notice)
      } catch (caught) {
        if (!failed) {
          failed = true
          error = caught
        }
      }
    }
    if (failed) {
      throw error
    }
  }
}

let hub: NoticeHub | null = null

/**
 * The webview's hub. Each webview makes one engine (src/main.tsx); a
 * different engine gets a new hub, as a reloaded page would.
 */
export function noticeHub(engine: EngineClient): NoticeHub {
  if (hub === null || hub.engine !== engine) {
    hub = new NoticeHub(engine)
  }
  return hub
}
