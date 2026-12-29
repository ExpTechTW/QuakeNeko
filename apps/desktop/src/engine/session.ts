import type {
  AutoEventItem,
  CatalogView,
  EngineNotice,
  MonitorCirclesView,
  MonitorPickItem,
  MonitorScanView,
  MonitorView,
  SavedEvent,
  Station,
} from "./client.ts"
import { liveChannelKey } from "./nslc.ts"

interface NtpStatus {
  server: string
  synced: boolean
  offset_s: number
}

export interface SessionState {
  phase: string
  detail: string
  source: string
  packetsPerS: number
  medianLatencyS: number | null
  now: number | null
  ntp: NtpStatus
  /**
   * Normalized NSLC keys (`NET.STA.LOC.CHA`) with live data within the monitor's
   * live grace window (180 s). Null until the first `stats` notice arrives.
   */
  liveChannels: ReadonlySet<string> | null
  stations: Station[]
  /** The newest problem messages, at most {@link MAX_PROBLEMS}. */
  problems: string[]
  /**
   * Every problem notice this window received, never capped: the unread
   * log dot compares it with the count seen when the log was last opened
   * (`logSeen`), so it keeps lighting after {@link MAX_PROBLEMS}.
   */
  problemCount: number
  catalog: CatalogView | null
  /** The event folder and its files, newest first. Null until the engine lists it. */
  savedEvents: { dir: string; items: SavedEvent[] } | null
  /** The auto monitor's latest state. Null until the engine first reports it. */
  monitor: MonitorView | null
  /** The monitor's events of the last 7 days, newest first, as the engine sent them. */
  autoEvents: AutoEventItem[]
  /**
   * Whether an `auto_events` notice has arrived, including an empty list.
   * The list itself cannot distinguish "not yet reported" from "reported
   * empty", so consumers that must wait for the report track this instead.
   */
  autoEventsSeen: boolean
  /**
   * The ids of the auto_events list at the moment both the monitor and
   * auto_events notices had arrived, in either order (`null` until then).
   * An empty list yields `[]`, a valid baseline. Later lists do not move
   * it: it is the startup baseline that live-new detection is judged
   * against, so a map that mounts late can tell restored events from new
   * ones.
   */
  autoEventsBaseline: readonly string[] | null
  /** Live auto-monitor read-head scan progress (`null` when idle). */
  monitorScan: MonitorScanView | null
  /** Live auto-monitor P/S picks within the rolling window. */
  monitorPicks: MonitorPickItem[]
  /** gdms-eq arrival location circles for the newest active automatic event. */
  monitorCircles: MonitorCirclesView | null
  /** Stations flagged as anomalous by basic waveform QC (`NET.STA` -> issue code). */
  stationQc: Readonly<Record<string, string>>
  /** Individual channels flagged as anomalous by basic waveform QC (`NET.STA.LOC.CHA` -> issue code). */
  channelQc: Readonly<Record<string, string>>
}

export const initialSession: SessionState = {
  phase: "starting",
  detail: "",
  source: "",
  packetsPerS: 0,
  medianLatencyS: null,
  now: null,
  ntp: { server: "", synced: false, offset_s: 0 },
  liveChannels: null,
  stations: [],
  problems: [],
  problemCount: 0,
  catalog: null,
  savedEvents: null,
  monitor: null,
  autoEvents: [],
  autoEventsSeen: false,
  autoEventsBaseline: null,
  monitorScan: null,
  monitorPicks: [],
  monitorCircles: null,
  stationQc: {},
  channelQc: {},
}

/**
 * A channel whose newest sample is older than this is no longer live: it
 * leaves `liveChannels` (the auto monitor's grace window), and its wave row
 * says how long its data has stopped (`stoppedForS` in src/wave/rows.ts).
 */
export const LIVE_CHANNEL_GRACE_S = 180

function sameStringSet(
  a: ReadonlySet<string> | null,
  b: ReadonlySet<string>
): boolean {
  if (a === null || a.size !== b.size) {
    return false
  }
  for (const item of b) {
    if (!a.has(item)) {
      return false
    }
  }
  return true
}

/** How many problem messages a window keeps. */
export const MAX_PROBLEMS = 200

export function reduceNotice(
  state: SessionState,
  event: EngineNotice
): SessionState {
  switch (event.type) {
    case "status":
      return {
        ...state,
        phase: event.phase,
        detail: event.detail,
        source: event.source,
      }
    case "stats": {
      const nextLive = new Set<string>()
      for (const item of event.latency) {
        if (
          Number.isFinite(item.latency_s) &&
          item.latency_s <= LIVE_CHANNEL_GRACE_S
        ) {
          nextLive.add(liveChannelKey(item.nslc))
        }
      }
      const liveChannels = sameStringSet(state.liveChannels, nextLive)
        ? state.liveChannels
        : nextLive
      return {
        ...state,
        packetsPerS: event.packets_per_s,
        medianLatencyS: event.median_latency_s,
        now: event.now,
        ntp: event.ntp,
        liveChannels,
      }
    }
    case "stations":
      return { ...state, stations: event.stations }
    case "problem":
      return {
        ...state,
        problems: [...state.problems, event.message].slice(-MAX_PROBLEMS),
        problemCount: state.problemCount + 1,
      }
    case "catalog":
      return { ...state, catalog: event.catalog }
    case "saved_events":
      return { ...state, savedEvents: { dir: event.dir, items: event.items } }
    case "monitor":
      return {
        ...state,
        monitor: event.monitor,
        // The second of the two startup reports: freeze the baseline at
        // the auto_events list already held, if any was reported.
        autoEventsBaseline:
          state.autoEventsBaseline ??
          (state.autoEventsSeen
            ? state.autoEvents.map((item) => item.id)
            : null),
      }
    case "auto_events":
      return {
        ...state,
        autoEvents: event.items,
        autoEventsSeen: true,
        // The second of the two startup reports: freeze the baseline at
        // this list, including an empty one.
        autoEventsBaseline:
          state.autoEventsBaseline ??
          (state.monitor !== null
            ? event.items.map((item) => item.id)
            : null),
      }
    case "monitor_scan":
      return { ...state, monitorScan: event.scan }
    case "monitor_picks":
      return { ...state, monitorPicks: event.picks }
    case "monitor_circles":
      return { ...state, monitorCircles: event.circles }
    case "station_qc": {
      const next: Record<string, string> = {}
      for (const item of event.issues) {
        next[item.station] = item.reason
      }
      const nextCh: Record<string, string> = {}
      for (const item of event.channels ?? []) {
        nextCh[item.nslc] = item.reason
      }
      return { ...state, stationQc: next, channelQc: nextCh }
    }
    default:
      return state
  }
}

/**
 * The event of a `monitor_alert` notice, else null. Alerts are not state: the
 * page hands them to its alert handler as they arrive (DESIGN.md "Auto
 * monitor", Notification), and `reduceNotice` leaves the state as it was.
 */
export function monitorAlertOf(event: EngineNotice): AutoEventItem | null {
  return event.type === "monitor_alert" ? event.event : null
}

/**
 * Calls `onAlert` once per alerted event id. The engine sends one alert per
 * event; a replayed notice (a late subscriber gets every earlier notice) must
 * not alert twice.
 */
export function alertRouter(
  onAlert: (event: AutoEventItem) => void
): (event: EngineNotice) => void {
  const alerted = new Set<string>()
  return (notice) => {
    const item = monitorAlertOf(notice)
    if (!item || alerted.has(item.id)) {
      return
    }
    alerted.add(item.id)
    onAlert(item)
  }
}
