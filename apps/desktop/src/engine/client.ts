import { Channel, invoke } from "@tauri-apps/api/core"

import type { Frame } from "./frame.ts"

/** One NSLC, in the shape `ViewportSpec` deserializes. */
export interface Nslc {
  net: string
  sta: string
  loc: string
  cha: string
}

export interface RowSpec {
  nslc: Nslc
  kind: "wave"
}

export type TimeWindow =
  | { kind: "live"; span_s: number }
  | { kind: "fixed"; t0: number; t1: number }

export type WaveFilter = "none" | "highpass" | "bandpass"

export interface ViewportSpec {
  id: string
  rows: RowSpec[]
  window: TimeWindow
  px_width: number
  display: { utc_offset_secs: number; filter?: WaveFilter; axis_px_width?: number }
}

export interface StationChannel {
  loc: string
  cha: string
}

export interface Station {
  id: { net: string; sta: string }
  name: string
  channels: StationChannel[]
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
  removeViewport(id: string): Promise<void>
  connect(): Promise<void>
  disconnect(): Promise<void>
  subscribeFrames(handler: (bytes: ArrayBuffer) => void): Promise<void>
  subscribeEvents(handler: (event: EngineNotice) => void): Promise<void>
  frameDrawn(frame: Frame): Promise<void>
  engineInfo(): Promise<string>
  quit(): Promise<void>
}

/** Tauri commands. Each one forwards to `qn-engine`. */
export class TauriEngine implements EngineClient {
  setViewport(spec: ViewportSpec): Promise<void> {
    return invoke("set_viewport", { spec })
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

  frameDrawn(frame: Frame): Promise<void> {
    const heldRows = frame.rows.filter((row) =>
      row.coverage.some(
        (span) => span.state === "held" && span.t1 > span.t0
      )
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
}

/** Replays frames from memory. Tests and, later, Playwright use this. */
export class MockEngine implements EngineClient {
  readonly viewports = new Map<string, ViewportSpec>()
  readonly drawn: Frame[] = []
  connected = false
  quitRequested = false
  private frameHandlers: ((bytes: ArrayBuffer) => void)[] = []
  private eventHandlers: ((event: EngineNotice) => void)[] = []
  private lastFrame: ArrayBuffer | null = null
  private events: EngineNotice[] = []

  setViewport(spec: ViewportSpec): Promise<void> {
    this.viewports.set(spec.id, spec)
    return Promise.resolve()
  }

  removeViewport(id: string): Promise<void> {
    this.viewports.delete(id)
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

  subscribeFrames(handler: (bytes: ArrayBuffer) => void): Promise<void> {
    this.frameHandlers.push(handler)
    if (this.lastFrame) {
      handler(this.lastFrame)
    }
    return Promise.resolve()
  }

  subscribeEvents(handler: (event: EngineNotice) => void): Promise<void> {
    this.eventHandlers.push(handler)
    for (const event of this.events) {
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
    this.events.push(event)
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
