import type {
  AutoEventItem,
  CatalogView,
  EngineNotice,
  MonitorCirclesView,
  MonitorPickItem,
  MonitorScanView,
  MonitorView,
  Nslc,
  RowSpec,
  SavedEvent,
  Station,
} from "./client.ts"

export interface NtpStatus {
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
  stations: Station[]
  problems: string[]
  catalog: CatalogView | null
  /** The event folder and its files, newest first. Null until the engine lists it. */
  savedEvents: { dir: string; items: SavedEvent[] } | null
  /** The auto monitor's latest state. Null until the engine first reports it. */
  monitor: MonitorView | null
  /** The monitor's events of the last 7 days, newest first, as the engine sent them. */
  autoEvents: AutoEventItem[]
  /** Live auto-monitor read-head scan progress (`null` when idle). */
  monitorScan: MonitorScanView | null
  /** Live auto-monitor P/S picks within the rolling window. */
  monitorPicks: MonitorPickItem[]
  /** gdms-eq arrival location circles for the newest active automatic event. */
  monitorCircles: MonitorCirclesView | null
}

export const initialSession: SessionState = {
  phase: "starting",
  detail: "",
  source: "",
  packetsPerS: 0,
  medianLatencyS: null,
  now: null,
  ntp: { server: "", synced: false, offset_s: 0 },
  stations: [],
  problems: [],
  catalog: null,
  savedEvents: null,
  monitor: null,
  autoEvents: [],
  monitorScan: null,
  monitorPicks: [],
  monitorCircles: null,
}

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
    case "stats":
      return {
        ...state,
        packetsPerS: event.packets_per_s,
        medianLatencyS: event.median_latency_s,
        now: event.now,
        ntp: event.ntp,
      }
    case "stations":
      return { ...state, stations: event.stations }
    case "problem":
      return {
        ...state,
        problems: [...state.problems, event.message].slice(-200),
      }
    case "catalog":
      return { ...state, catalog: event.catalog }
    case "saved_events":
      return { ...state, savedEvents: { dir: event.dir, items: event.items } }
    case "monitor":
      return { ...state, monitor: event.monitor }
    case "auto_events":
      return { ...state, autoEvents: event.items }
    case "monitor_scan":
      return { ...state, monitorScan: event.scan }
    case "monitor_picks":
      return { ...state, monitorPicks: event.picks }
    case "monitor_circles":
      return { ...state, monitorCircles: event.circles }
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

export function sameNslc(a: Nslc, b: Nslc): boolean {
  return (
    a.net === b.net && a.sta === b.sta && a.loc === b.loc && a.cha === b.cha
  )
}

/** Adds a wave row unless that channel is already in the view. */
export function addRow(rows: RowSpec[], nslc: Nslc): RowSpec[] {
  if (rows.some((row) => sameNslc(row.nslc, nslc))) {
    return rows
  }
  return [...rows, { nslc, kind: "wave" }]
}

/** Drops the matching row. An unknown channel leaves the list as it was. */
export function removeRow(rows: RowSpec[], nslc: Nslc): RowSpec[] {
  const next = rows.filter((row) => !sameNslc(row.nslc, nslc))
  return next.length === rows.length ? rows : next
}
