import type {
  AvailableServerStation,
  BackupCommand,
  BackupReply,
  CalibrationMode,
  ChannelAnalysisReport,
  ChannelDetailsReport,
  ConfigCommand,
  ConfigView,
  DataSourceConfig,
  DroppedPaths,
  EngineClient,
  EngineNotice,
  EventCommand,
  GlobalStationEntry,
  HelicorderSpec,
  HistoryFetchTarget,
  HistoryRegionProbeParams,
  HistorySourceCatalog,
  IntensityMapView,
  IntensityScaleId,
  ManualWindowOptions,
  MonitorCommand,
  ReportTheme,
  ResponseEpochEntry,
  ResponseInventorySummary,
  SourceTestResult,
  ViewportSpec,
} from "./client.ts"

interface Pending {
  resolve: (value: unknown) => void
  reject: (error: Error) => void
}

interface Reply {
  reply?: number
  ok?: unknown
  err?: string
  notice?: EngineNotice
}

/**
 * `EngineClient` over the desktop bridge WebSocket. Commands use the same
 * names and argument names as `TauriEngine`. Frames arrive as binary
 * messages and notices as `{ notice }`.
 */
export class BridgeEngine implements EngineClient {
  readonly viewports = new Map<string, ViewportSpec>()
  readonly events: EventCommand[] = []
  private readonly socket: WebSocket
  private readonly ready: Promise<void>
  private readonly pending = new Map<number, Pending>()
  private readonly frameHandlers: ((bytes: ArrayBuffer) => void)[] = []
  private readonly eventHandlers: ((event: EngineNotice) => void)[] = []
  private readonly notices: EngineNotice[] = []
  private nextId = 1
  private failed: Error | null = null
  private lastFrame: ArrayBuffer | null = null

  constructor(url: string) {
    const socket = new WebSocket(url)
    socket.binaryType = "arraybuffer"
    this.socket = socket
    this.ready = new Promise((resolve, reject) => {
      socket.addEventListener(
        "open",
        () => {
          resolve()
        },
        { once: true }
      )
      socket.addEventListener(
        "error",
        () => {
          if (socket.readyState === WebSocket.OPEN) {
            return
          }
          const error = new Error("bridge websocket failed")
          this.failed = error
          reject(error)
        },
        { once: true }
      )
    })
    socket.addEventListener("message", (event) => {
      this.onMessage(event)
    })
    socket.addEventListener("close", () => {
      const error = this.failed ?? new Error("bridge websocket closed")
      this.failed = error
      for (const [id, waiter] of this.pending) {
        this.pending.delete(id)
        waiter.reject(error)
      }
    })
  }

  setViewport(spec: ViewportSpec): Promise<void> {
    this.viewports.set(spec.id, spec)
    return this.call("set_viewport", { spec })
  }

  setHelicorder(spec: HelicorderSpec): Promise<void> {
    return this.call("set_helicorder", { spec })
  }

  removeViewport(id: string): Promise<void> {
    this.viewports.delete(id)
    return this.call("remove_viewport", { id })
  }

  async searchAvailableStreams(query: string, limit = 60): Promise<string[]> {
    const value = await this.request("search_available_streams", {
      query,
      limit,
    })
    return Array.isArray(value) ? (value as string[]) : []
  }

  async listAvailableStations(): Promise<AvailableServerStation[]> {
    const value = await this.request("list_available_stations", {})
    return Array.isArray(value) ? (value as AvailableServerStation[]) : []
  }

  subscribeChannels(nslcs: string[]): Promise<void> {
    return this.call("subscribe_channels", { nslcs })
  }

  unsubscribeChannels(nslcs: string[]): Promise<void> {
    return this.call("unsubscribe_channels", { nslcs })
  }

  async testSource(source: DataSourceConfig): Promise<SourceTestResult> {
    const value = await this.request("test_source", { source })
    return value as SourceTestResult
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
    for (const event of this.notices) {
      handler(event)
    }
    return Promise.resolve()
  }

  event(cmd: EventCommand): Promise<void> {
    this.events.push(cmd)
    return this.call("event_command", { cmd })
  }

  frameDrawn(): Promise<void> {
    return this.call("frame_drawn", {})
  }

  async engineInfo(): Promise<string> {
    const value = await this.request("engine_info", {})
    if (typeof value !== "string") {
      throw new Error("engine_info did not return a string")
    }
    return value
  }

  quit(): Promise<void> {
    return this.call("quit", {})
  }

  async config(cmd: ConfigCommand): Promise<ConfigView> {
    const value = await this.request("config_command", { cmd })
    return value as ConfigView
  }

  /** The bridge shows no dialogs: export and preview need a `path`. */
  async backup(cmd: BackupCommand): Promise<BackupReply> {
    const value = await this.request("backup_command", { cmd })
    return value as BackupReply
  }

  monitor(cmd: MonitorCommand): Promise<void> {
    return this.call("monitor_command", { cmd })
  }

  openAutoEventsDir(): Promise<void> {
    return this.call("open_auto_events_dir", {})
  }

  openSavedEventsDir(): Promise<void> {
    return this.call("open_saved_events_dir", {})
  }

  async renderReportPng(
    theme: ReportTheme,
    tzOffsetSecs: number
  ): Promise<string> {
    const value = await this.request("render_report_png", {
      theme,
      tzOffsetSecs,
    })
    return typeof value === "string" ? value : ""
  }

  async saveReportPng(
    theme: ReportTheme,
    tzOffsetSecs: number,
    defaultName?: string
  ): Promise<string | null> {
    const value = await this.request("save_report_png", {
      theme,
      tzOffsetSecs,
      defaultName: defaultName ?? null,
    })
    return typeof value === "string" ? value : null
  }

  async renderIntensityPng(
    theme: ReportTheme,
    tzOffsetSecs: number,
    scale: IntensityScaleId,
    t0: number,
    t1: number
  ): Promise<string> {
    const value = await this.request("render_intensity_png", {
      theme,
      tzOffsetSecs,
      scale,
      t0,
      t1,
    })
    return typeof value === "string" ? value : ""
  }

  async saveIntensityPng(
    theme: ReportTheme,
    tzOffsetSecs: number,
    scale: IntensityScaleId,
    t0: number,
    t1: number,
    defaultName?: string
  ): Promise<string | null> {
    const value = await this.request("save_intensity_png", {
      theme,
      tzOffsetSecs,
      scale,
      t0,
      t1,
      defaultName: defaultName ?? null,
    })
    return typeof value === "string" ? value : null
  }

  async savePngBytes(
    pngBase64: string,
    defaultName?: string
  ): Promise<string | null> {
    const value = await this.request("save_png_bytes", {
      pngBase64,
      defaultName: defaultName ?? null,
    })
    return typeof value === "string" ? value : null
  }

  async logDir(): Promise<string | null> {
    const value = await this.request("log_dir", {})
    return typeof value === "string" ? value : null
  }

  openLogDir(): Promise<void> {
    return this.call("open_log_dir", {})
  }

  openLogWindow(): Promise<void> {
    return this.call("open_log_window", {})
  }

  openHelicorderWindow(nslc?: string): Promise<void> {
    return this.call("open_helicorder_window", { nslc: nslc ?? null })
  }

  openAnalysisWindow(
    nslc: string,
    t0?: number,
    t1?: number
  ): Promise<void> {
    return this.call("open_analysis_window", {
      nslc,
      t0: t0 ?? null,
      t1: t1 ?? null,
    })
  }

  async analyzeChannel(
    nslc: string,
    opts?: { t0?: number; t1?: number; calibration?: CalibrationMode }
  ): Promise<ChannelAnalysisReport> {
    const value = await this.request("analyze_channel", {
      nslc,
      t0: opts?.t0 ?? null,
      t1: opts?.t1 ?? null,
      calibration: opts?.calibration ?? "auto",
    })
    return value as ChannelAnalysisReport
  }

  async intensityMap(t0: number, t1: number): Promise<IntensityMapView> {
    const value = await this.request("intensity_map", { t0, t1 })
    return value as IntensityMapView
  }

  async inspectChannel(
    nslc: string,
    opts?: { t0?: number; t1?: number }
  ): Promise<ChannelDetailsReport> {
    const value = await this.request("inspect_channel", {
      nslc,
      t0: opts?.t0 ?? null,
      t1: opts?.t1 ?? null,
    })
    return value as ChannelDetailsReport
  }

  async getResponsesSummary(): Promise<ResponseInventorySummary> {
    const value = await this.request("get_responses_summary", {})
    return value as ResponseInventorySummary
  }

  async importResponseFiles(
    paths: string[]
  ): Promise<ResponseInventorySummary> {
    const value = await this.request("import_response_files", { paths })
    return value as ResponseInventorySummary
  }

  async pickAndImportResponseFiles(): Promise<ResponseInventorySummary | null> {
    const value = await this.request("pick_and_import_response_files", {})
    return (value as ResponseInventorySummary | null) ?? null
  }

  async pickAndImportResponseFolders(): Promise<ResponseInventorySummary | null> {
    const value = await this.request("pick_and_import_response_folders", {})
    return (value as ResponseInventorySummary | null) ?? null
  }

  async queryResponses(
    filter = "",
    limit = 100
  ): Promise<ResponseEpochEntry[]> {
    const value = await this.request("query_responses", { filter, limit })
    return value as ResponseEpochEntry[]
  }

  async deleteResponseEpoch(
    net: string,
    sta: string,
    loc: string,
    cha: string,
    startMs: number
  ): Promise<ResponseInventorySummary> {
    const value = await this.request("delete_response_epoch", {
      net,
      sta,
      loc,
      cha,
      startMs,
    })
    return value as ResponseInventorySummary
  }

  async clearResponses(): Promise<ResponseInventorySummary> {
    const value = await this.request("clear_responses", {})
    return value as ResponseInventorySummary
  }

  async classifyDroppedPaths(paths: string[]): Promise<DroppedPaths> {
    const value = await this.request("classify_dropped_paths", { paths })
    return value as DroppedPaths
  }

  async importTemporaryResponseFiles(
    paths: string[]
  ): Promise<ResponseInventorySummary> {
    const value = await this.request("import_temporary_response_files", {
      paths,
    })
    return value as ResponseInventorySummary
  }

  async queryTemporaryResponses(
    filter?: string,
    limit?: number
  ): Promise<ResponseEpochEntry[]> {
    const value = await this.request("query_temporary_responses", {
      filter,
      limit,
    })
    return value as ResponseEpochEntry[]
  }

  async deleteTemporaryResponseEpoch(
    net: string,
    sta: string,
    loc: string,
    cha: string,
    startMs: number
  ): Promise<ResponseInventorySummary> {
    const value = await this.request("delete_temporary_response_epoch", {
      net,
      sta,
      loc,
      cha,
      startMs,
    })
    return value as ResponseInventorySummary
  }

  async clearTemporaryResponses(): Promise<ResponseInventorySummary> {
    const value = await this.request("clear_temporary_responses", {})
    return value as ResponseInventorySummary
  }

  async saveTemporaryResponseEpoch(
    net: string,
    sta: string,
    loc: string,
    cha: string,
    startMs: number
  ): Promise<ResponseInventorySummary> {
    const value = await this.request("save_temporary_response_epoch", {
      net,
      sta,
      loc,
      cha,
      startMs,
    })
    return value as ResponseInventorySummary
  }

  async saveTemporaryResponses(): Promise<ResponseInventorySummary> {
    const value = await this.request("save_temporary_responses", {})
    return value as ResponseInventorySummary
  }

  openManualWindow(opts?: ManualWindowOptions): Promise<void> {
    return this.call("open_manual_window", {
      tab: opts?.tab ?? null,
      t0: opts?.t0 ?? null,
      t1: opts?.t1 ?? null,
      event: opts?.event ?? null,
    })
  }

  async probeHistoryRegion(
    params: HistoryRegionProbeParams
  ): Promise<HistorySourceCatalog[]> {
    const value = await this.request("probe_history_region", {
      sourceIds: params.sourceIds,
      minLat: params.minLat,
      maxLat: params.maxLat,
      minLon: params.minLon,
      maxLon: params.maxLon,
      t0: params.t0,
      t1: params.t1,
    })
    return Array.isArray(value) ? (value as HistorySourceCatalog[]) : []
  }

  async searchGlobalStations(
    query: string,
    limit = 40
  ): Promise<GlobalStationEntry[]> {
    const value = await this.request("search_global_stations", { query, limit })
    return Array.isArray(value) ? (value as GlobalStationEntry[]) : []
  }

  fetchHistory(
    t0: number,
    t1: number,
    targets: HistoryFetchTarget[]
  ): Promise<void> {
    return this.call("fetch_history", { t0, t1, targets })
  }

  async pickMseedFiles(append = false): Promise<number> {
    const value = await this.request("pick_mseed_files", { append })
    return typeof value === "number" ? value : 0
  }

  async importMseedPaths(paths: string[], append = false): Promise<number> {
    const value = await this.request("import_mseed_paths", { paths, append })
    return typeof value === "number" ? value : 0
  }

  private call(cmd: string, args: Record<string, unknown>): Promise<void> {
    return this.request(cmd, args).then(() => undefined)
  }

  private request(
    cmd: string,
    args: Record<string, unknown>
  ): Promise<unknown> {
    if (this.failed) {
      return Promise.reject(this.failed)
    }
    const id = this.nextId
    this.nextId += 1
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject })
      this.ready
        .then(() => {
          if (this.socket.readyState !== WebSocket.OPEN) {
            throw new Error("bridge websocket closed")
          }
          this.socket.send(JSON.stringify({ id, cmd, args }))
        })
        .catch((error: unknown) => {
          if (!this.pending.delete(id)) {
            return
          }
          reject(error instanceof Error ? error : new Error(String(error)))
        })
    })
  }

  private onMessage(event: MessageEvent): void {
    if (event.data instanceof ArrayBuffer) {
      this.onFrame(event.data)
      return
    }
    if (typeof event.data === "string") {
      this.onText(event.data)
    }
  }

  private onFrame(bytes: ArrayBuffer): void {
    this.lastFrame = bytes
    for (const handler of this.frameHandlers) {
      handler(bytes)
    }
  }

  private onText(text: string): void {
    let message: Reply
    try {
      message = JSON.parse(text) as Reply
    } catch {
      return
    }
    if (typeof message.reply === "number") {
      const waiter = this.pending.get(message.reply)
      if (!waiter) {
        return
      }
      this.pending.delete(message.reply)
      if (typeof message.err === "string") {
        waiter.reject(new Error(message.err))
      } else {
        waiter.resolve(message.ok)
      }
      return
    }
    if (message.notice) {
      this.notices.push(message.notice)
      if (this.notices.length > 500) {
        this.notices.splice(0, this.notices.length - 500)
      }
      for (const handler of this.eventHandlers) {
        handler(message.notice)
      }
    }
  }
}
