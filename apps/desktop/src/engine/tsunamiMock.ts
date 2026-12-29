import type {
  TsunamiDataView,
  TsunamiField,
  TsunamiOutcome,
  TsunamiPrefill,
  TsunamiRequest,
  TsunamiResolution,
  TsunamiRunView,
  TsunamiSetup,
  TsunamiStage,
} from "./tsunami.ts"
import type { TsunamiClient } from "./tsunamiClient.ts"
import { MOCK_CATALOG } from "./tsunamiMockCatalog.ts"
import { mockResolve } from "./tsunamiMockResolve.ts"
import { MockWave, mockCoast, mockGauges } from "./tsunamiMockSea.ts"

/** An event as the engine hands it over: a W phase solution with two planes. */
export function mockEventRequest(): TsunamiRequest {
  const from = "w_phase"
  return {
    source: {
      name: { value: "Hualien offshore", from: "hypocentre" },
      time: { value: 1_712_102_289, from: "hypocentre" },
      lat: { value: 23.8361, from: "hypocentre" },
      lon: { value: 121.9034, from: "hypocentre" },
      depth_km: { value: 22.5, from: "hypocentre" },
      mw: { value: 7.42, from },
      mag_type: "Mww",
      strike: { value: 57, from },
      dip: { value: 61, from },
      rake: { value: 104, from },
      other_plane: [211, 32, 66],
      length_km: null,
      width_km: null,
      slip_m: null,
      reference: null,
      scaling: null,
      rigidity_gpa: null,
      rise_s: null,
      horizontal: null,
      kajiura: null,
      faults: [],
    },
    run: {
      model: null,
      detail: null,
      area: null,
      coast: null,
      hours: null,
      step_s: null,
      courant: null,
      manning: null,
      coriolis: null,
      min_depth_m: null,
      edge: null,
      sea_level_m: null,
      arrival_m: null,
      gauges: [],
    },
  }
}

/** The stages of a run with their totals and the ticks each takes. */
const STAGES: readonly { stage: TsunamiStage; total: number; ticks: number }[] =
  [
    { stage: "bathymetry", total: 42_600_000, ticks: 6 },
    { stage: "source", total: 3, ticks: 3 },
    { stage: "solve", total: 0, ticks: 30 },
    { stage: "results", total: 0, ticks: 2 },
  ]

const FRAME_S = 300

interface MockRun {
  view: TsunamiRunView
  request: TsunamiRequest
  setup: TsunamiSetup
  wave: MockWave
  stage: number
  tick: number
}

interface TsunamiNotice {
  type: "tsunami"
  runs: TsunamiRunView[]
  data: TsunamiDataView
}

/**
 * The tsunami commands over a made-up sea. A run waits for the one before it,
 * goes through the engine's stages in `tickMs` steps and ends with a full
 * outcome; `paused` holds it where it is. While `data` loads runs wait for it,
 * and a start after it failed loads it again.
 */
export class MockTsunami implements TsunamiClient {
  tickMs = 100
  paused = false
  /** The most columns a field has. */
  columns = 420
  /** Every command that changes something, in order. */
  readonly calls: { command: string; argument: unknown }[] = []
  /** What `resolve` was asked, in order. */
  readonly resolved: TsunamiRequest[] = []
  /** Set to make `open` reject. */
  openError: string | null = null
  data: TsunamiDataView = { state: "ready", done: 0, total: 0, error: null }
  private readonly runs: MockRun[] = []
  private readonly notify: (notice: TsunamiNotice) => void
  private timer: ReturnType<typeof setInterval> | null = null
  private nextId = 1
  private measured = false

  constructor(notify: (notice: TsunamiNotice) => void) {
    this.notify = notify
  }

  open(prefill?: TsunamiPrefill): Promise<void> {
    this.calls.push({ command: "open", argument: prefill ?? null })
    return this.openError === null
      ? Promise.resolve()
      : Promise.reject(new Error(this.openError))
  }

  catalog() {
    return Promise.resolve(MOCK_CATALOG)
  }

  resolve(request: TsunamiRequest): Promise<TsunamiResolution> {
    this.resolved.push(request)
    return Promise.resolve(mockResolve(request, this.measured ? 4e-9 : null))
  }

  start(request: TsunamiRequest): Promise<{ id: number }> {
    this.calls.push({ command: "start", argument: request })
    const { setup, error } = mockResolve(request, null)
    if (setup === null) {
      return Promise.reject(new Error(error?.message ?? "not usable"))
    }
    if (this.data.state === "failed") {
      this.data = { state: "loading", done: 0, total: 0, error: null }
    }
    const id = this.nextId
    this.nextId += 1
    this.runs.push({
      request,
      setup,
      wave: new MockWave(setup),
      stage: -1,
      tick: 0,
      view: {
        id,
        state: "queued",
        error: null,
        name: setup.name,
        model: setup.model,
        stage: null,
        done: 0,
        total: 0,
        simulated_s: 0,
        elapsed_s: 0,
        eta_s: null,
        eta_of: "stage",
        frame: 0,
      },
    })
    this.publish()
    this.timer ??= setInterval(() => this.advance(), this.tickMs)
    return Promise.resolve({ id })
  }

  request(id: number): Promise<TsunamiRequest | null> {
    return Promise.resolve(this.find(id)?.request ?? null)
  }

  cancel(id: number): Promise<void> {
    this.calls.push({ command: "cancel", argument: id })
    const run = this.find(id)
    if (run && (run.view.state === "queued" || run.view.state === "running")) {
      this.end(run, "cancelled")
    }
    return Promise.resolve()
  }

  close(id: number): Promise<void> {
    this.calls.push({ command: "close", argument: id })
    const at = this.runs.findIndex((run) => run.view.id === id)
    if (at >= 0) {
      this.runs.splice(at, 1)
      this.publish()
    }
    return Promise.resolve()
  }

  /** Ends the run that goes on as a failure. */
  fail(key: string, message: string) {
    const run = this.runs.find((other) => other.view.state === "running")
    if (run) {
      run.view = { ...run.view, error: { key, what: null, message } }
      this.end(run, "failed")
    }
  }

  outcome(id: number): Promise<TsunamiOutcome> {
    const run = this.find(id)
    if (run?.view.state !== "done") {
      return Promise.reject(new Error(run ? "not_ready" : "unknown_run"))
    }
    const { setup, wave } = run
    const { coast, zones } = mockCoast(setup, wave)
    const highest = Math.max(...coast.map((p) => p.height_m))
    const gauges = mockGauges(setup, wave)
    const rising = gauges.filter(
      (g) => g.max_m >= 0.05 && g.max_time_s >= (g.eta.length - 1) * g.step_s
    ).length
    return Promise.resolve({
      id,
      setup:
        rising === 0
          ? setup
          : {
              ...setup,
              cautions: [
                ...setup.cautions,
                { key: "still_rising", values: [rising] },
              ],
            },
      diagnostics: {
        steps: this.steps(run),
        step_s: 9.25,
        courant: 0.68,
        displaced_m3: 4.1e9,
        energy_j: 2.6e13,
        cells: setup.grids.reduce((sum, grid) => sum + grid.nx * grid.ny, 0),
        elapsed_s: 74,
      },
      grids: setup.grids.map(({ area, nx, ny, cells_per_degree }) => ({
        ...area,
        nx,
        ny,
        cells_per_degree,
        source: {
          name: "GEBCO 2026",
          cells_per_degree: 240,
          wanted_cells_per_degree: 240,
          problem: null,
        },
      })),
      frames: this.frames(setup),
      gauges,
      zones,
      coast,
      limits: {
        max_eta: Math.max(highest, wave.height),
        min_eta: -0.7 * highest,
        max_speed: 1.4,
        uplift_min: -0.4 * wave.height,
        uplift_max: wave.height,
      },
    })
  }

  field(
    id: number,
    field: TsunamiField,
    grid: number,
    frame?: number
  ): Promise<ArrayBuffer> {
    const run = this.find(id)
    const plan = run?.setup.grids[grid]
    const live = run?.view.state === "running"
    if (!run || !plan || (live && (field !== "surface" || grid !== 0))) {
      return Promise.reject(new Error("no such field"))
    }
    const { setup, wave, view } = run
    const seconds = live
      ? view.simulated_s
      : (this.frames(setup)[frame ?? 0] ?? 0)
    return Promise.resolve(
      wave.picture(
        field,
        plan.area,
        Math.min(this.columns, plan.nx),
        seconds,
        setup.duration_s
      )
    )
  }

  renderPng(id: number, theme: "dark" | "light"): Promise<string> {
    this.calls.push({ command: "render", argument: { id, theme } })
    // One pixel.
    return Promise.resolve(
      "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
    )
  }

  savePng(
    id: number,
    theme: "dark" | "light",
    _tzOffsetSecs: number,
    defaultName?: string
  ): Promise<string | null> {
    this.calls.push({ command: "save", argument: { id, theme, defaultName } })
    return Promise.resolve(`/mock/${defaultName ?? "tsunami.png"}`)
  }

  /** Sends the runs again, as the shell does to a page that subscribes. */
  publish() {
    this.notify({
      type: "tsunami",
      runs: this.runs.map(({ view }) => ({ ...view })),
      data: this.data,
    })
  }

  private find(id: number): MockRun | undefined {
    return this.runs.find((run) => run.view.id === id)
  }

  private frames(setup: TsunamiSetup): number[] {
    return Array.from(
      { length: Math.floor(setup.duration_s / FRAME_S) + 1 },
      (_, i) => i * FRAME_S
    )
  }

  private steps({ setup }: MockRun): number {
    return Math.ceil(setup.duration_s / 9.25)
  }

  private end(run: MockRun, state: "done" | "cancelled" | "failed") {
    run.view = { ...run.view, state, stage: null, eta_s: null }
    this.publish()
  }

  private advance() {
    if (this.paused || this.data.state === "loading") {
      return
    }
    const run =
      this.runs.find(({ view }) => view.state === "running") ??
      this.runs.find(({ view }) => view.state === "queued")
    if (run === undefined) {
      clearInterval(this.timer ?? undefined)
      this.timer = null
      return
    }
    if (run.view.state === "queued") {
      run.stage = 0
      run.tick = 0
    } else {
      run.tick += 1
    }
    let step = STAGES[run.stage]!
    if (run.tick >= step.ticks) {
      run.stage += 1
      run.tick = 0
      const next = STAGES[run.stage]
      if (next === undefined) {
        this.measured = true
        this.end(run, "done")
        return
      }
      step = next
    }
    const { stage } = step
    const total = stage === "solve" ? this.steps(run) : step.total
    const part = run.tick / step.ticks
    const solving = stage === "solve"
    const seconds = solving ? part * run.setup.duration_s : run.view.simulated_s
    run.view = {
      ...run.view,
      state: "running",
      stage,
      total,
      done: Math.floor(part * total),
      simulated_s: seconds,
      elapsed_s: run.view.elapsed_s + this.tickMs / 1000,
      eta_s:
        run.tick === 0 ? null : ((step.ticks - run.tick) * this.tickMs) / 1000,
      eta_of: solving ? "run" : "stage",
      frame: solving
        ? Math.floor(seconds / FRAME_S) + 1
        : stage === "results"
          ? run.view.frame
          : 0,
    }
    this.publish()
  }
}
