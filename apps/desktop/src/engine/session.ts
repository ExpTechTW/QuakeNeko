import type {
  CatalogView,
  EngineNotice,
  Nslc,
  RowSpec,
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
    default:
      return state
  }
}

export function sameNslc(a: Nslc, b: Nslc): boolean {
  return a.net === b.net && a.sta === b.sta && a.loc === b.loc && a.cha === b.cha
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
