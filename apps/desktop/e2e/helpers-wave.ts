import { expect, type Locator, type Page } from "@playwright/test"

import {
  emptyEventItem,
  emptyEventView,
  withCurrentEvent,
  type EngineNotice,
  type EventCommand,
  type EventView,
  type MockEngine,
  type ProgressRow,
  type Station,
  type TimeWindow,
  type ViewportSpec,
} from "../src/engine/client.ts"
import { assertLayout } from "./overlap.ts"

/**
 * Helpers for the wave pane specs (wave-*.spec.ts, job, spectro, xy,
 * real-frames). The harness runs the page against `MockEngine`: frames and
 * engine notices are pushed from the test, and what the page asks of the
 * engine is read back from `viewports` and `events`.
 */

/** The eight default rows, in the store's default order. */
export const BHZ = [
  "TW.KMNB..BHZ",
  "TW.NACB..BHZ",
  "TW.SSLB..BHZ",
  "TW.TPUB..BHZ",
  "TW.TWGB..BHZ",
  "TW.YHNB..BHZ",
  "TW.YULB..BHZ",
  "IU.TATO.00.BHZ",
]

/** The wave plot. The helicorder has a `data-plot` of its own. */
export const PLOT = "[data-pane=wave] [data-plot]"

/** Taipei, the default display zone of the harness. */
export const TAIPEI_S = 8 * 3600

export interface OpenOptions {
  theme?: "dark" | "light"
  locale?: string
  /** Extra harness parameters, e.g. `&fixed&span=120`. */
  query?: string
  width?: number
  height?: number
  /**
   * Opens the manual window (`?mode=manual`), the only place picks are
   * edited, with a file loaded over `t0`–`t1` (a `mseed_loaded` notice), so
   * its wave pane shows rows on that fixed window. See `openManual`.
   */
  manual?: ManualFile
}

/** The file `openManual` loads: its window and channels (default `BHZ`). */
export interface ManualFile {
  t0: number
  t1: number
  channels?: string[]
}

/**
 * Opens the harness and waits until the recorded frame it loads is drawn as
 * rows. External hosts are blocked: nothing in these specs may reach a real
 * service (the map tab would otherwise fetch tiles).
 */
export async function openWave(page: Page, options: OpenOptions = {}) {
  await page.setViewportSize({
    width: options.width ?? 1280,
    height: options.height ?? 800,
  })
  await page.route(
    (url) => url.hostname !== "127.0.0.1" && url.hostname !== "localhost",
    (route) => route.abort()
  )
  const theme = options.theme ?? "dark"
  const locale = options.locale ?? "en"
  const mode = options.manual ? "&mode=manual" : ""
  await page.goto(
    `/harness.html?theme=${theme}&locale=${locale}&readback=1${mode}${options.query ?? ""}`
  )
  if (options.manual) {
    await openManual(page, options.manual)
  }
  await expect(page.locator("[data-row='TW.NACB..BHZ']").first()).toBeVisible({
    timeout: 15_000,
  })
  // The pane sends its viewport once the plot has a width.
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (window.__QN_ENGINE as MockEngine).viewports.get("main") !== undefined
      )
    )
    .toBe(true)
  if (options.manual) {
    // Loading a file selects its first row; start with none, as the live
    // window does.
    await page.keyboard.press("Escape")
    await expect(page.locator("[data-row][data-selected='true']")).toHaveCount(
      0
    )
  }
}

/**
 * The manual window's wave pane is empty until a file or a history fetch is
 * loaded. Loads one over `t0`–`t1` (the window becomes that fixed window, and
 * the file's vertical channels the rows a click can select) and opens the
 * right column, the review inspector. It starts folded there and only the
 * user unfolds it (a first pick no longer does), so the plot's width is set
 * here, before any pick.
 */
async function openManual(page: Page, file: ManualFile) {
  await expect(page.locator("[data-manual-empty]")).toBeVisible({
    timeout: 15_000,
  })
  // The page makes a row of each vertical channel of the file: with the
  // default BHZ, the same rows as the live window's default.
  const channels = (file.channels ?? BHZ).map((label) => {
    const [net = "", sta = "", loc = "", cha = ""] = label.split(".")
    return { net, sta, loc, cha }
  })
  await pushNotice(page, {
    type: "mseed_loaded",
    mseed: {
      files: ["e2e.mseed"],
      channels,
      t0: file.t0,
      t1: file.t1,
      traces: channels.length,
    },
  })
  const panel = page.locator("[data-event-panel]")
  await expect(panel).toHaveAttribute("data-panel-collapsed", "true")
  await panel.locator("[data-event-toggle]").click()
  await expect(panel).toHaveAttribute("data-panel-collapsed", "false")
}

/**
 * `assertLayout` for pages with wave rows. The rows scroll by design once
 * they would be shorter than 48 px; their scroller is a `data-scroll` region,
 * so a row below the fold is judged by its part on screen.
 */
export async function assertWaveLayout(page: Page) {
  await assertLayout(page)
}

// ----------------------------------------------------------------- toolbar

/**
 * The wave toolbar's overflow menu `⋯`, opened (docs/UI_REDESIGN.md 3.1:
 * the toolbar is one line; what does not fit waits there).
 */
export async function openToolbarMenu(page: Page): Promise<Locator> {
  const menu = page.locator("[data-toolbar-menu]")
  const more = page.locator("[data-toolbar-more]")
  if ((await more.getAttribute("aria-expanded")) !== "true") {
    // A menu an entry just closed is still in the DOM for its exit
    // transition: let it go before opening a fresh one.
    await expect(menu).toHaveCount(0)
    await more.click()
  }
  await expect(more).toHaveAttribute("aria-expanded", "true")
  await expect(menu).toBeVisible()
  return menu
}

/** Closes `⋯` (and a submenu of it) when it is open. */
export async function closeToolbarMenu(page: Page): Promise<void> {
  const menu = page.locator("[data-toolbar-menu]")
  for (let i = 0; i < 3 && (await menu.count()) > 0; i += 1) {
    await page.keyboard.press("Escape")
  }
  await expect(menu).toHaveCount(0)
}

/** The groups the toolbar moved into `⋯`, in priority order. */
export async function toolbarMoved(page: Page): Promise<string[]> {
  const moved = await page
    .locator("[data-toolbar-more]")
    .getAttribute("data-moved")
  return moved ? moved.split(" ") : []
}

/**
 * A wave toolbar control by its selector: on the line when it fits there,
 * else its entry in `⋯`, which carries the same selector (`⋯` is opened
 * first). Resolve it again after an entry closed the menu.
 */
export async function toolbarControl(
  page: Page,
  selector: string
): Promise<Locator> {
  const onLine = page.locator(`[data-toolbar-line] ${selector}`)
  if ((await onLine.count()) > 0) {
    return onLine
  }
  const menu = await openToolbarMenu(page)
  return menu.locator(selector)
}

// ------------------------------------------------------------------ frames

export interface FrameRow {
  label: string
  mode?: "columns" | "spectrogram" | "xy"
  /** Flat payload floats. Columns rows default to `waveColumns(index)`. */
  samples?: number[]
  /** Float pairs in the payload (a spectrogram's cells count two per pair). */
  count?: number
  rate?: number
  yMin?: number
  yMax?: number
  coverage?: { state: string; t0: number; t1: number }[]
  /**
   * Frame picks have no ids and the page ignores them: pick markers come
   * from the event view (`pushEvent(page, eventView({ picks }))`).
   */
  picks?: { phase: string; time: number; polarity?: string; weight?: number }[]
  arrivals?: { phase: string; time: number }[]
  grid?: Record<string, unknown>
  xy?: Record<string, unknown>
  /** Seconds from the newest sample to the frame's now; null by default. */
  latencyS?: number | null
}

export interface FrameSpec {
  t0: number
  t1: number
  /** Defaults to `t1`. */
  now?: number
  /** Columns per columns row. Defaults to 400. */
  cols?: number
  dt?: number
  k0?: number
  viewport?: string
  rows: (string | FrameRow)[]
  ticks?: { t: number; major: boolean; label: string | null }[]
}

/** A version-1 `QNFR` frame: header, JSON, padding, little-endian f32 payload. */
export function encodeFrame(meta: object, samples: number[]): Buffer {
  const json = Buffer.from(JSON.stringify(meta))
  const pad = (4 - (json.length % 4)) % 4
  const header = Buffer.alloc(12)
  header.write("QNFR", 0, "ascii")
  header.writeUInt16LE(1, 4)
  header.writeUInt32LE(json.length, 8)
  const payload = Buffer.alloc(samples.length * 4)
  const view = new DataView(
    payload.buffer,
    payload.byteOffset,
    payload.byteLength
  )
  for (let i = 0; i < samples.length; i += 1) {
    view.setFloat32(i * 4, samples[i] ?? Number.NaN, true)
  }
  return Buffer.concat([header, json, Buffer.alloc(pad), payload])
}

/** Midpoint of column `col` of the default trace of row `row`. */
export function columnMid(row: number, col: number): number {
  return 40 * Math.sin(col / 9 + row) + 50
}

/** Default columns: a slow sine, 30 counts high, around 50 counts. */
export function waveColumns(row: number, cols: number): number[] {
  const out: number[] = []
  for (let col = 0; col < cols; col += 1) {
    const mid = columnMid(row, col)
    out.push(mid - 15, mid + 15)
  }
  return out
}

/** A frame of rows over `[t0, t1]`. Plain strings are default columns rows. */
export function buildFrame(spec: FrameSpec): Buffer {
  const cols = spec.cols ?? 400
  const dt = spec.dt ?? (spec.t1 - spec.t0) / cols
  const k0 = spec.k0 ?? Math.round(spec.t0 / dt)
  const samples: number[] = []
  const rows = spec.rows.map((item, index) => {
    const row: FrameRow = typeof item === "string" ? { label: item } : item
    const mode = row.mode ?? "columns"
    const data =
      row.samples ?? (mode === "columns" ? waveColumns(index, cols) : [])
    samples.push(...data)
    const count = row.count ?? data.length / 2
    return {
      label: row.label,
      rate: row.rate ?? 20,
      y_min: row.yMin ?? 0,
      y_max: row.yMax ?? 100,
      latency_s: row.latencyS ?? null,
      mode,
      count,
      coverage: row.coverage ?? [],
      picks: (row.picks ?? []).map((pick) => ({
        phase: pick.phase,
        time: pick.time,
        polarity: pick.polarity ?? "unknown",
        weight: pick.weight ?? 0,
      })),
      arrivals: row.arrivals ?? [],
      ...(row.grid ? { grid: row.grid } : {}),
      ...(row.xy ? { xy: row.xy } : {}),
    }
  })
  const span = spec.t1 - spec.t0
  const ticks =
    spec.ticks ??
    [0.25, 0.5, 0.75].map((fraction) => ({
      t: spec.t0 + fraction * span,
      major: true,
      label: `+${Math.round(fraction * span)}s`,
    }))
  return encodeFrame(
    {
      viewport: spec.viewport ?? "main",
      now: spec.now ?? spec.t1,
      t0: spec.t0,
      t1: spec.t1,
      dt,
      k0,
      rows,
      ticks,
    },
    samples
  )
}

export async function pushFrame(page: Page, frame: Buffer) {
  await page.evaluate((encoded) => {
    const binary = atob(encoded)
    const bytes = new Uint8Array(binary.length)
    for (let i = 0; i < binary.length; i += 1) {
      bytes[i] = binary.charCodeAt(i)
    }
    ;(window.__QN_ENGINE as MockEngine).pushFrame(bytes.buffer)
  }, frame.toString("base64"))
}

// ----------------------------------------------------------------- notices

export async function pushNotice(page: Page, notice: EngineNotice) {
  await page.evaluate((value) => {
    ;(window.__QN_ENGINE as MockEngine).pushEvent(value)
  }, notice)
}

export async function pushEvent(page: Page, event: EventView) {
  await pushNotice(page, { type: "event", event })
}

/** Sets the engine clock the page extrapolates from. */
export async function pushClock(page: Page, now: number) {
  await pushNotice(page, {
    type: "stats",
    packets_per_s: 42,
    median_latency_s: 1.2,
    now,
    ntp: { synced: true, offset_s: 0.002, server: "time.exptech.com.tw" },
    latency: [],
  })
}

export async function pushStations(page: Page, stations: Station[]) {
  await pushNotice(page, { type: "stations", stations })
}

type Pick = EventView["picks"][number]
type Origin = NonNullable<EventView["origin"]>

/**
 * The engine's empty event, like `emptyEventView`, with its `events[]` entry
 * brought up to date and the picks given to the current event.
 */
export function eventView(extra: Partial<EventView> = {}): EventView {
  const base = emptyEventView({ revision: 1 })
  const current = extra.current_id ?? base.current_id
  return withCurrentEvent({
    ...base,
    ...extra,
    picks: (extra.picks ?? []).map((item) => ({ ...item, event_id: current })),
    unassociated:
      extra.unassociated ??
      (extra.other_picks ?? []).filter((item) => item.event_id === null).length,
  })
}

/** Another workspace event's `events[]` entry (`#number`). */
export function eventItem(
  id: string,
  number: number,
  extra: Partial<EventView["events"][number]> = {}
): EventView["events"][number] {
  return { ...emptyEventItem(id, number), ...extra }
}

/** The id `pick()` gives a pick, as the page fills one for an older sender. */
export function pickId(nslc: string, phase: string, time: number): string {
  return `${nslc}|${phase}|${time}`
}

export function pick(
  nslc: string,
  phase: string,
  time: number,
  extra: Partial<Pick> = {}
): Pick {
  return {
    id: pickId(nslc, phase, time),
    event_id: "e1",
    nslc,
    phase,
    time,
    uncertainty: null,
    weight: 0,
    polarity: "unknown",
    source: "Manual",
    method: "manual",
    probability: null,
    ...extra,
  }
}

export function origin(extra: Partial<Origin> = {}): Origin {
  return {
    time: 10,
    lat: 24.0,
    lon: 121.6,
    depth_km: 10,
    rms: 0.2,
    erh_km: 1,
    erz_km: 2,
    gap_deg: 90,
    dmin_km: 5,
    quality: "B",
    quality_fit: "B",
    quality_geometry: "B",
    n_stations: 4,
    n_p: 4,
    n_s: 2,
    velocity_model: "taiwan_h14_1d",
    unreliable: false,
    arrivals: [],
    ...extra,
  }
}

const BUSY = { key: "event.busy", args: {} }

/**
 * An event with a job running: `pending`, `progress` and busy prerequisites.
 * The other stages (`magnitudes` too) are auto-pick's; the magnitude run
 * itself is no job (`measuring`).
 */
export function running(
  stage: string,
  done: number,
  total: number,
  extra: Partial<EventView> = {}
): EventView {
  const pending =
    stage === "locating" || stage === "loading" ? stage : "picking"
  return eventView({
    pending,
    progress: { stage, done, total, rows: [] },
    prerequisites: { locate: BUSY, autopick: BUSY, magnitudes: BUSY },
    ...extra,
  })
}

/** One station's row in `progress.rows` (the read heads). */
export function readRow(
  station: string,
  state: ProgressRow["state"],
  t: number | null = null,
  error: string | null = null
): ProgressRow {
  return { station, state, t, error }
}

/** Auto-pick reading stations: `running("picking")` with these rows. */
export function picking(
  done: number,
  total: number,
  rows: ProgressRow[],
  extra: Partial<EventView> = {}
): EventView {
  return running("picking", done, total, {
    progress: { stage: "picking", done, total, rows },
    ...extra,
  })
}

// ------------------------------------------------------------ engine reads

export async function viewportSpec(
  page: Page
): Promise<ViewportSpec | undefined> {
  return page.evaluate(() =>
    (window.__QN_ENGINE as MockEngine).viewports.get("main")
  )
}

export async function shownWindow(page: Page): Promise<TimeWindow | undefined> {
  return (await viewportSpec(page))?.window
}

/** The fixed window the engine was last asked for; fails when it is live. */
export async function fixedWindow(page: Page) {
  const shown = await shownWindow(page)
  if (shown?.kind !== "fixed") {
    throw new Error(`expected a fixed window, got ${JSON.stringify(shown)}`)
  }
  return shown
}

/** Rows the engine was asked for, as `NET.STA.LOC.CHA`. */
export async function rowKeys(page: Page): Promise<string[]> {
  const spec = await viewportSpec(page)
  return (spec?.rows ?? []).map(
    (row) => `${row.nslc.net}.${row.nslc.sta}.${row.nslc.loc}.${row.nslc.cha}`
  )
}

export async function kinds(page: Page): Promise<string[]> {
  const spec = await viewportSpec(page)
  return (spec?.rows ?? []).map((row) => row.kind)
}

/** Every event command the page sent, optionally only of some types. */
export async function sent(
  page: Page,
  ...types: EventCommand["type"][]
): Promise<EventCommand[]> {
  const all = await page.evaluate(
    () => (window.__QN_ENGINE as MockEngine).events
  )
  return types.length === 0
    ? all
    : all.filter((item) => types.includes(item.type))
}

/** Pick edits: the commands a locked event must refuse. */
export const PICK_EDITS: EventCommand["type"][] = [
  "place_pick",
  "move_pick",
  "set_phase",
  "set_polarity",
  "set_weight",
  "delete_pick",
  "associate_pick",
  "unassociate_pick",
  "undo",
  "redo",
]

// ---------------------------------------------------------------- geometry

export interface Box {
  x: number
  y: number
  width: number
  height: number
}

export async function boxOf(page: Page, selector: string): Promise<Box> {
  const box = await page.locator(selector).first().boundingBox()
  if (!box) {
    throw new Error(`no box for ${selector}`)
  }
  return box
}

export async function plotBox(page: Page): Promise<Box> {
  return boxOf(page, PLOT)
}

/** Vertical middle of row `index`, from its label (labels share the rows' y). */
export async function rowMidY(page: Page, index: number): Promise<number> {
  const box = await page.locator("[data-row]").nth(index).boundingBox()
  if (!box) {
    throw new Error(`no row ${index}`)
  }
  return box.y + box.height / 2
}

export function xAt(
  plot: Box,
  window: { t0: number; t1: number },
  t: number
): number {
  return plot.x + ((t - window.t0) / (window.t1 - window.t0)) * plot.width
}

export function timeAt(
  plot: Box,
  window: { t0: number; t1: number },
  x: number
): number {
  return window.t0 + ((x - plot.x) / plot.width) * (window.t1 - window.t0)
}

/** Labels of the selected rows, top to bottom. */
export async function selectedRows(page: Page): Promise<string[]> {
  return page
    .locator("[data-row][data-selected='true']")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getAttribute("data-row") ?? "")
    )
}

/** Moves the pointer from `from` to `to` with the button held. */
export async function drag(
  page: Page,
  from: { x: number; y: number },
  to: { x: number; y: number },
  options: { button?: "left" | "middle"; steps?: number; hold?: string } = {}
) {
  if (options.hold) {
    await page.keyboard.down(options.hold)
  }
  await page.mouse.move(from.x, from.y)
  await page.mouse.down({ button: options.button ?? "left" })
  await page.mouse.move(to.x, to.y, { steps: options.steps ?? 6 })
  await page.mouse.up({ button: options.button ?? "left" })
  if (options.hold) {
    await page.keyboard.up(options.hold)
  }
}

// -------------------------------------------------------------------- time

/** `YYYY-MM-DD HH:MM:SS.mmm` at a fixed offset, what the time field takes. */
export function zoneText(epoch: number, offsetS = TAIPEI_S): string {
  return new Date(Math.round((epoch + offsetS) * 1000))
    .toISOString()
    .replace("T", " ")
    .replace("Z", "")
}

/** `HH:MM:SS.mmm` as the status bar shows it. */
export function clockText(epoch: number, offsetS = TAIPEI_S): string {
  return zoneText(epoch, offsetS).slice(11)
}

/**
 * Puts the wave pane on a fixed window centred on `centre`, through the top
 * bar's 跳到時間 field (`TimeField`, in either window). The span stays what
 * it was.
 */
export async function goToTime(page: Page, centre: number) {
  await page.locator("[data-time-field]").click()
  const input = page.locator("[data-time-picker] [data-time-input]")
  await expect(input).toBeFocused()
  await input.fill(zoneText(centre))
  await input.press("Enter")
  await expect(page.locator("[data-time-picker]")).toHaveCount(0)
}

// ------------------------------------------------------------------ pixels

/** Fraction of each horizontal band of a WebGL canvas that has ink, top first. */
export async function bandInk(
  page: Page,
  selector: string,
  bands: number
): Promise<number[]> {
  return page.evaluate(
    ({ selector, bands }) => {
      const canvas = document.querySelector(selector)
      if (!(canvas instanceof HTMLCanvasElement)) {
        return []
      }
      const gl = (
        canvas as HTMLCanvasElement & { __qnGl?: WebGL2RenderingContext }
      ).__qnGl
      if (!gl || canvas.width < 2 || canvas.height < bands) {
        return []
      }
      const { width, height } = canvas
      const pixels = new Uint8Array(width * height * 4)
      gl.readPixels(0, 0, width, height, gl.RGBA, gl.UNSIGNED_BYTE, pixels)
      const counts = Array.from({ length: bands }, () => 0)
      for (let y = 0; y < height; y += 1) {
        const band = bands - 1 - Math.floor((y / height) * bands)
        for (let x = 0; x < width; x += 1) {
          if ((pixels[(y * width + x) * 4 + 3] ?? 0) > 0) {
            counts[band] = (counts[band] ?? 0) + 1
          }
        }
      }
      return counts.map((count) => count / ((width * height) / bands))
    },
    { selector, bands }
  )
}

/** Every pixel of a WebGL canvas, hashed (FNV-1a over RGBA), with its size. */
export async function canvasHash(
  page: Page,
  selector: string
): Promise<string> {
  return page.evaluate((selector) => {
    const canvas = document.querySelector(selector)
    if (!(canvas instanceof HTMLCanvasElement)) {
      return "no canvas"
    }
    const gl = (
      canvas as HTMLCanvasElement & { __qnGl?: WebGL2RenderingContext }
    ).__qnGl
    if (!gl || canvas.width < 2 || canvas.height < 2) {
      return "no gl"
    }
    const { width, height } = canvas
    const pixels = new Uint8Array(width * height * 4)
    gl.readPixels(0, 0, width, height, gl.RGBA, gl.UNSIGNED_BYTE, pixels)
    let hash = 0x811c9dc5
    for (const byte of pixels) {
      hash = Math.imul(hash ^ byte, 0x01000193) >>> 0
    }
    return `${width}x${height}:${hash.toString(16)}`
  }, selector)
}

interface GridMetaJson {
  k0: number
  dt: number
  cols: number
  bins: number
  has_payload: boolean
  patch_k0?: number
  patch_cols?: number
}

interface FrameMetaRows {
  rows: { count: number; kept?: boolean; mode?: string; grid?: GridMetaJson }[]
}

/** A frame's JSON metadata and each row's payload bytes. */
function frameRows(frame: Buffer): { meta: FrameMetaRows; payloads: Buffer[] } {
  const length = frame.readUInt32LE(8)
  const meta = JSON.parse(
    frame.subarray(12, 12 + length).toString("utf8")
  ) as FrameMetaRows
  let at = 12 + length + ((4 - (length % 4)) % 4)
  const payloads = meta.rows.map((row) => {
    const slice = frame.subarray(at, at + row.count * 8)
    at += row.count * 8
    return slice
  })
  return { meta, payloads }
}

function joinRows(meta: FrameMetaRows, payloads: Buffer[]): Buffer {
  const json = Buffer.from(JSON.stringify(meta))
  const header = Buffer.alloc(12)
  header.write("QNFR", 0, "ascii")
  header.writeUInt16LE(1, 4)
  header.writeUInt32LE(json.length, 8)
  const pad = Buffer.alloc((4 - (json.length % 4)) % 4)
  return Buffer.concat([header, json, pad, ...payloads])
}

/**
 * A whole helicorder frame as the engine sends it to a page that already
 * holds some of its lines: each row `keep` picks is kept, with no samples.
 */
export function keepLines(
  frame: Buffer,
  keep: (index: number) => boolean
): Buffer {
  const { meta, payloads } = frameRows(frame)
  const rows = meta.rows.map((row, index) =>
    keep(index) ? { ...row, count: 0, kept: true } : row
  )
  return joinRows(
    { ...meta, rows },
    payloads.filter((_, index) => !keep(index))
  )
}

/** `frame` with every sample of row `index` mapped through `map`. */
export function mapLine(
  frame: Buffer,
  index: number,
  map: (value: number) => number
): Buffer {
  const { meta, payloads } = frameRows(frame)
  const line = Buffer.from(payloads[index] ?? Buffer.alloc(0))
  for (let at = 0; at + 4 <= line.length; at += 4) {
    line.writeFloatLE(map(line.readFloatLE(at)), at)
  }
  return joinRows(
    meta,
    payloads.map((payload, i) => (i === index ? line : payload))
  )
}

/** Distinct colours in one band, quantised to 5 bits per channel. */
export async function bandColours(
  page: Page,
  selector: string,
  bands: number,
  band: number
): Promise<number> {
  return page.evaluate(
    ({ selector, bands, band }) => {
      const canvas = document.querySelector(selector)
      if (!(canvas instanceof HTMLCanvasElement)) {
        return 0
      }
      const gl = (
        canvas as HTMLCanvasElement & { __qnGl?: WebGL2RenderingContext }
      ).__qnGl
      if (!gl) {
        return 0
      }
      const { width, height } = canvas
      const pixels = new Uint8Array(width * height * 4)
      gl.readPixels(0, 0, width, height, gl.RGBA, gl.UNSIGNED_BYTE, pixels)
      const y0 = Math.floor(height * (1 - (band + 1) / bands))
      const y1 = Math.floor(height * (1 - band / bands))
      const seen = new Set<number>()
      for (let y = y0; y < y1; y += 1) {
        for (let x = 0; x < width; x += 1) {
          const i = (y * width + x) * 4
          if ((pixels[i + 3] ?? 0) > 0) {
            seen.add(
              (((pixels[i] ?? 0) >> 3) << 10) |
                (((pixels[i + 1] ?? 0) >> 3) << 5) |
                ((pixels[i + 2] ?? 0) >> 3)
            )
          }
        }
      }
      return seen.size
    },
    { selector, bands, band }
  )
}

/** The index of a frame's first spectrogram row, and its grid. */
export function spectroGrid(frame: Buffer): {
  row: number
  k0: number
  dt: number
  cols: number
  bins: number
} {
  const { meta } = frameRows(frame)
  const row = meta.rows.findIndex((item) => item.mode === "spectrogram")
  const grid = meta.rows[row]?.grid
  if (!grid) {
    throw new Error("no spectrogram row")
  }
  return { row, k0: grid.k0, dt: grid.dt, cols: grid.cols, bins: grid.bins }
}

/**
 * `frame` with every value of spectrogram row `row` in columns
 * `[first, first + cols)` (counted from the grid's `k0`) mapped through `map`.
 */
export function mapSpectroColumns(
  frame: Buffer,
  row: number,
  first: number,
  cols: number,
  map: (value: number) => number
): Buffer {
  const { meta, payloads } = frameRows(frame)
  const bins = meta.rows[row]?.grid?.bins ?? 0
  const grid = Buffer.from(payloads[row] ?? Buffer.alloc(0))
  for (let at = first * bins * 4; at < (first + cols) * bins * 4; at += 4) {
    grid.writeFloatLE(map(grid.readFloatLE(at)), at)
  }
  return joinRows(
    meta,
    payloads.map((payload, i) => (i === row ? grid : payload))
  )
}

/**
 * A whole frame as the engine sends it to a page that holds the grid
 * before: spectrogram row `row` carries only columns `[first, first + cols)`.
 */
export function spectroPatch(
  frame: Buffer,
  row: number,
  first: number,
  cols: number
): Buffer {
  const { meta, payloads } = frameRows(frame)
  const item = meta.rows[row]
  const grid = item?.grid
  if (!item || !grid) {
    throw new Error("no spectrogram row")
  }
  const bins = grid.bins
  const rows = meta.rows.map((other, i) =>
    i === row
      ? {
          ...other,
          count: (cols * bins) / 2,
          grid: { ...grid, patch_k0: grid.k0 + first, patch_cols: cols },
        }
      : other
  )
  return joinRows(
    { ...meta, rows },
    payloads.map((payload, i) =>
      i === row
        ? payload.subarray(first * bins * 4, (first + cols) * bins * 4)
        : payload
    )
  )
}

/** `frame` with no spectrogram row sending its grid. */
export function withholdGrids(frame: Buffer): Buffer {
  const { meta, payloads } = frameRows(frame)
  const withheld = (index: number) =>
    meta.rows[index]?.mode === "spectrogram" && meta.rows[index]?.grid
  const rows = meta.rows.map((row, index) =>
    withheld(index) && row.grid
      ? { ...row, count: 0, grid: { ...row.grid, has_payload: false } }
      : row
  )
  return joinRows(
    { ...meta, rows },
    payloads.map((payload, index) =>
      withheld(index) ? Buffer.alloc(0) : payload
    )
  )
}

/**
 * Records each `texSubImage2D` on the canvas's WebGL context as
 * `[yoffset, height]`, rows of the texture: one row per spectrogram column.
 */
export async function recordTexUploads(page: Page, selector: string) {
  await page.evaluate((selector) => {
    const canvas = document.querySelector(selector) as
      | (HTMLCanvasElement & {
          __qnGl?: WebGL2RenderingContext
          __qnUploads?: number[][]
        })
      | null
    const gl = canvas?.__qnGl
    if (!canvas || !gl || canvas.__qnUploads) {
      return
    }
    const uploads: number[][] = []
    canvas.__qnUploads = uploads
    const upload = gl.texSubImage2D.bind(gl) as (...args: unknown[]) => void
    ;(gl as unknown as { texSubImage2D: unknown }).texSubImage2D = (
      ...args: unknown[]
    ) => {
      uploads.push([Number(args[3]), Number(args[5])])
      upload(...args)
    }
  }, selector)
}

/** The uploads `recordTexUploads` saw since the last call. */
export async function texUploads(
  page: Page,
  selector: string
): Promise<number[][]> {
  return page.evaluate((selector) => {
    const canvas = document.querySelector(selector) as
      (HTMLCanvasElement & { __qnUploads?: number[][] }) | null
    const uploads = canvas?.__qnUploads ?? []
    return uploads.splice(0, uploads.length)
  }, selector)
}

/** Hides or shows the page the way minimising the window does. */
export async function setPageHidden(page: Page, hidden: boolean) {
  await page.evaluate((value) => {
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      get: () => (value ? "hidden" : "visible"),
    })
    Object.defineProperty(document, "hidden", {
      configurable: true,
      get: () => value,
    })
    document.dispatchEvent(new Event("visibilitychange"))
  }, hidden)
}
