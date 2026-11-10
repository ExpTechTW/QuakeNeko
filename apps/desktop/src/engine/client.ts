import { Channel, invoke } from "@tauri-apps/api/core"

import type { Frame } from "./frame.ts"

/** One NSLC, in the shape `ViewportSpec` deserializes. */
export interface Nslc {
  net: string
  sta: string
  loc: string
  cha: string
}

export type RowKind = "wave" | "spectrogram" | "spectra" | "particle_motion"

export interface RowSpec {
  nslc: Nslc
  kind: RowKind
}

export type TimeWindow =
  { kind: "live"; span_s: number } | { kind: "fixed"; t0: number; t1: number }

export type WaveFilter = "none" | "highpass" | "bandpass"

export interface ViewportSpec {
  id: string
  rows: RowSpec[]
  window: TimeWindow
  px_width: number
  display: {
    utc_offset_secs: number
    filter?: WaveFilter
    axis_px_width?: number
  }
}

/** `end` of null follows now. `lines` is the line count, capped at 288. */
export interface HelicorderSpec {
  id: string
  nslc: Nslc
  line_s: number
  lines: number
  end: number | null
  px_width: number
  display: {
    utc_offset_secs: number
    filter?: WaveFilter
    axis_px_width?: number
  }
}

export const HELICORDER_ID = "helicorder"

export interface StationChannel {
  loc: string
  cha: string
}

export interface Station {
  id: { net: string; sta: string }
  name: string
  lat?: number
  lon?: number
  channels: StationChannel[]
}

/** Analyze commands. `type` strings match the Rust `EventCommand` serde names. */
export type EventCommand =
  | { type: "analyze_window"; channels: Nslc[]; t0: number; t1: number }
  | { type: "close_event" }
  | { type: "place_pick"; nslc: Nslc; phase: "P" | "S"; time: number }
  | { type: "move_pick"; nslc: Nslc; phase: "P" | "S"; time: number }
  | {
      type: "set_uncertainty"
      nslc: Nslc
      phase: "P" | "S"
      uncertainty: number
    }
  | {
      type: "set_polarity"
      nslc: Nslc
      phase: "P" | "S"
      polarity: "Up" | "Down" | "Unknown"
    }
  | { type: "set_weight"; nslc: Nslc; phase: "P" | "S"; weight: number }
  | { type: "delete_pick"; nslc: Nslc; phase: "P" | "S" }
  | { type: "undo" }
  | { type: "redo" }
  | { type: "auto_pick"; method: string }
  | { type: "locate"; model: string; station_terms: boolean }
  | { type: "compute_magnitudes" }
  | { type: "cancel_job" }
  | { type: "build_tables3d" }
  | { type: "refresh_catalog" }
  | { type: "analyze_catalog_event"; id: string; channels: Nslc[] }

export interface MessageView {
  key: string
  args: Record<string, string>
}

/** Mirrors `ProgressView`. `total` 0 means the bar is indeterminate. */
export interface ProgressView {
  stage: string
  done: number
  total: number
}

/** Mirrors `EventView` in `qn-engine`. Numbers that were not determined are null. */
export interface EventView {
  mode: string
  window: { t0: number; t1: number } | null
  channels: string[]
  picks: {
    nslc: string
    phase: string
    time: number
    uncertainty: number | null
    weight: number
    polarity: string
    source: string
  }[]
  origin: {
    time: number | null
    lat: number | null
    lon: number | null
    depth_km: number | null
    rms: number | null
    erh_km: number | null
    erz_km: number | null
    gap_deg: number | null
    dmin_km: number | null
    quality: string
    quality_fit: string
    quality_geometry: string
    n_stations: number
    n_p: number
    n_s: number
    velocity_model: string
    unreliable: boolean
    arrivals: {
      nslc: string
      phase: string | null
      distance_km: number | null
      azimuth: number | null
      residual: number | null
      weight: number | null
      used: boolean
    }[]
  } | null
  magnitudes: {
    mag_type: string
    value: number | null
    uncertainty: number | null
    n_used: number
  }[]
  start: {
    time: number | null
    lat: number | null
    lon: number | null
    depth_km: number | null
  } | null
  prerequisites: {
    locate: MessageView | null
    autopick: MessageView | null
    magnitudes: MessageView | null
  }
  pending: string | null
  /** Set only while `pending` is set. Null when nothing is running. */
  progress: ProgressView | null
  message: MessageView | null
  rejected: number | null
  associated: number | null
  tables: {
    requested: number
    ready: number
    pending: number
    building: number
    failed: number
  }
  fallback_1d: boolean
}

/** One catalogue earthquake. Missing numbers arrive as JSON null. */
export interface CatalogItem {
  id: string
  time: number
  lat: number
  lon: number
  depth_km: number | null
  magnitude: number | null
  mag_type: string | null
  place: string
}

/** The latest catalogue notice. `items` stay in the order the engine sent. */
export interface CatalogView {
  state: string
  items: CatalogItem[]
  fetched_at: number | null
  message: MessageView | null
}

export type EngineNotice =
  | { type: "status"; source: string; phase: string; detail: string }
  | { type: "stations"; stations: Station[] }
  | { type: "data_changed"; nslcs: Nslc[]; version: number }
  | { type: "coverage_changed" }
  | {
      type: "stats"
      packets_per_s: number
      median_latency_s: number | null
      now: number
      ntp: { synced: boolean; offset_s: number; server: string }
      latency: { nslc: Nslc; latency_s: number }[]
    }
  | { type: "problem"; message: string }
  | { type: "event"; event: EventView }
  | { type: "catalog"; catalog: CatalogView }

export interface DrawReport {
  rows: number
  heldRows: number
}

/**
 * The only door to the engine. The page and the canvas talk to this,
 * never to Tauri directly.
 */
export interface EngineClient {
  setViewport(spec: ViewportSpec): Promise<void>
  setHelicorder(spec: HelicorderSpec): Promise<void>
  removeViewport(id: string): Promise<void>
  connect(): Promise<void>
  disconnect(): Promise<void>
  subscribeFrames(handler: (bytes: ArrayBuffer) => void): Promise<void>
  subscribeEvents(handler: (event: EngineNotice) => void): Promise<void>
  event(cmd: EventCommand): Promise<void>
  frameDrawn(frame: Frame): Promise<void>
  engineInfo(): Promise<string>
  quit(): Promise<void>
  setNtpServer(host: string): Promise<void>
}

/** Tauri commands. Each one forwards to `qn-engine`. */
export class TauriEngine implements EngineClient {
  setViewport(spec: ViewportSpec): Promise<void> {
    return invoke("set_viewport", { spec })
  }

  setHelicorder(spec: HelicorderSpec): Promise<void> {
    return invoke("set_helicorder", { spec })
  }

  removeViewport(id: string): Promise<void> {
    return invoke("remove_viewport", { id })
  }

  connect(): Promise<void> {
    return invoke("connect")
  }

  disconnect(): Promise<void> {
    return invoke("disconnect")
  }

  async subscribeFrames(handler: (bytes: ArrayBuffer) => void): Promise<void> {
    const channel = new Channel<ArrayBuffer>()
    channel.onmessage = handler
    await invoke("subscribe_frames", { channel })
  }

  async subscribeEvents(handler: (event: EngineNotice) => void): Promise<void> {
    const channel = new Channel<EngineNotice>()
    channel.onmessage = handler
    await invoke("subscribe_events", { channel })
  }

  event(cmd: EventCommand): Promise<void> {
    return invoke("event_command", { cmd })
  }

  frameDrawn(frame: Frame): Promise<void> {
    const heldRows = frame.rows.filter((row) =>
      row.coverage.some((span) => span.state === "held" && span.t1 > span.t0)
    ).length
    return invoke("frame_drawn", {
      report: { rows: frame.rows.length, heldRows },
    })
  }

  engineInfo(): Promise<string> {
    return invoke("engine_info")
  }

  quit(): Promise<void> {
    return invoke("quit")
  }

  setNtpServer(host: string): Promise<void> {
    return invoke("set_ntp_server", { host })
  }
}

/** Replays frames from memory. Tests and, later, Playwright use this. */
export class MockEngine implements EngineClient {
  readonly viewports = new Map<string, ViewportSpec>()
  readonly helicorders = new Map<string, HelicorderSpec>()
  readonly removed: string[] = []
  readonly drawn: Frame[] = []
  readonly events: EventCommand[] = []
  readonly ntpServers: string[] = []
  rejectNtp = false
  connected = false
  quitRequested = false
  private frameHandlers: ((bytes: ArrayBuffer) => void)[] = []
  private eventHandlers: ((event: EngineNotice) => void)[] = []
  private lastFrame: ArrayBuffer | null = null
  private notices: EngineNotice[] = []

  setViewport(spec: ViewportSpec): Promise<void> {
    this.viewports.set(spec.id, spec)
    return Promise.resolve()
  }

  setHelicorder(spec: HelicorderSpec): Promise<void> {
    this.helicorders.set(spec.id, spec)
    return Promise.resolve()
  }

  removeViewport(id: string): Promise<void> {
    this.viewports.delete(id)
    this.helicorders.delete(id)
    this.removed.push(id)
    return Promise.resolve()
  }

  connect(): Promise<void> {
    this.connected = true
    return Promise.resolve()
  }

  disconnect(): Promise<void> {
    this.connected = false
    return Promise.resolve()
  }

  frameDrawn(frame: Frame): Promise<void> {
    this.drawn.push(frame)
    return Promise.resolve()
  }

  engineInfo(): Promise<string> {
    return Promise.resolve("0.1.0")
  }

  quit(): Promise<void> {
    this.quitRequested = true
    return Promise.resolve()
  }

  setNtpServer(host: string): Promise<void> {
    this.ntpServers.push(host)
    if (this.rejectNtp) {
      return Promise.reject(new Error("invalid ntp host"))
    }
    return Promise.resolve()
  }

  subscribeFrames(handler: (bytes: ArrayBuffer) => void): Promise<void> {
    this.frameHandlers.push(handler)
    if (this.lastFrame) {
      handler(this.lastFrame)
    }
    return Promise.resolve()
  }

  event(cmd: EventCommand): Promise<void> {
    this.events.push(cmd)
    if (cmd.type === "build_tables3d") {
      let current: Extract<EngineNotice, { type: "event" }> | null = null
      for (let i = this.notices.length - 1; i >= 0; i -= 1) {
        const notice = this.notices[i]
        if (notice?.type === "event") {
          current = notice
          break
        }
      }
      if (current) {
        this.pushEvent({
          type: "event",
          event: {
            ...current.event,
            pending: null,
            progress: null,
            tables: {
              requested: 5,
              ready: 0,
              pending: 5,
              building: 0,
              failed: 0,
            },
          },
        })
      }
    }
    return Promise.resolve()
  }

  subscribeEvents(handler: (event: EngineNotice) => void): Promise<void> {
    this.eventHandlers.push(handler)
    for (const event of this.notices) {
      handler(event)
    }
    return Promise.resolve()
  }

  pushFrame(bytes: ArrayBuffer): void {
    this.lastFrame = bytes
    for (const handler of this.frameHandlers) {
      handler(bytes)
    }
  }

  pushEvent(event: EngineNotice): void {
    this.notices.push(event)
    for (const handler of this.eventHandlers) {
      handler(event)
    }
  }
}

/** The eight Taiwan vertical channels the first view asks for. */
export function taiwanBhzRows(): RowSpec[] {
  const stations = ["KMNB", "NACB", "SSLB", "TPUB", "TWGB", "YHNB", "YULB"]
  const rows = stations.map((sta) => ({
    nslc: { net: "TW", sta, loc: "", cha: "BHZ" },
    kind: "wave" as const,
  }))
  rows.push({
    nslc: { net: "IU", sta: "TATO", loc: "00", cha: "BHZ" },
    kind: "wave",
  })
  return rows
}
