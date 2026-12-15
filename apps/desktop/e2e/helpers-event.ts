import { readFileSync } from "node:fs"

import { expect, type Page } from "@playwright/test"

import {
  emptyEventItem,
  emptyEventView,
  withCurrentEvent,
  type CatalogItem,
  type EngineNotice,
  type EventCommand,
  type EventView,
  type MockEngine,
  type Station,
  type TimeWindow,
  type WaveFilter,
} from "../src/engine/client.ts"

/**
 * Helpers for the top pane (helicorder, map) and event panel specs. The page
 * runs the browser harness with `MockEngine`; tests push notices and frames
 * into it and read back the commands and viewport specs it received.
 */

export interface OpenOptions {
  locale?: "zh-TW" | "en"
  theme?: "dark" | "light"
  size?: { width: number; height: number }
  /** Extra harness query, e.g. `span=120`, `fixed&span=120` or `rows=0`. */
  query?: string
}

export const SIZES = [
  { width: 1280, height: 800, theme: "dark" },
  { width: 1280, height: 800, theme: "light" },
  { width: 1920, height: 1080, theme: "dark" },
  { width: 1920, height: 1080, theme: "light" },
] as const

export function shotsDir(name: string): string {
  return `${process.env.QN_SHOTS_DIR ?? "test-results/shots"}/${name}`
}

/**
 * Answers every request that leaves the dev server with an empty body, so no
 * production service is reached (the ExpTech tiles at static.lb.exptech.dev
 * included).
 */
export async function blockExternal(page: Page) {
  await page.route(
    (url) => url.hostname !== "127.0.0.1" && url.hostname !== "localhost",
    (route) =>
      route.fulfill({
        status: 200,
        body: "",
        contentType: "application/octet-stream",
      })
  )
}

/** Opens the harness and waits until it has pushed its own clock and frame. */
export async function openApp(page: Page, options: OpenOptions = {}) {
  await blockExternal(page)
  await page.setViewportSize(options.size ?? { width: 1280, height: 800 })
  const query = [
    `theme=${options.theme ?? "dark"}`,
    `locale=${options.locale ?? "zh-TW"}`,
    "frame=live",
    "readback=1",
    ...(options.query ? [options.query] : []),
  ].join("&")
  await page.goto(`/harness.html?${query}`)
  await page.waitForFunction(
    () => {
      const engine = window.__QN_ENGINE as MockEngine | undefined
      return (
        engine !== undefined &&
        engine["lastFrame"] !== null &&
        engine["notices"].some((notice) => notice.type === "stats")
      )
    },
    null,
    { timeout: 20_000 }
  )
  await expect(page.locator("[data-event-panel]")).toBeVisible()
}

export async function notice(page: Page, value: EngineNotice) {
  await page.evaluate((next) => {
    const engine = window.__QN_ENGINE as MockEngine | undefined
    engine?.pushEvent(next)
  }, value)
}

export async function pushEvent(page: Page, event: EventView) {
  await notice(page, { type: "event", event })
}

/** Sets the engine clock (a `stats` notice). */
export async function setClock(page: Page, now: number) {
  await notice(page, {
    type: "stats",
    packets_per_s: 42,
    median_latency_s: 1.2,
    now,
    ntp: { synced: true, offset_s: 0.002, server: "time.exptech.com.tw" },
    latency: [],
  })
}

export async function pushFrame(page: Page, bytes: Buffer) {
  await page.evaluate((encoded) => {
    const binary = atob(encoded)
    const out = new Uint8Array(binary.length)
    for (let i = 0; i < binary.length; i += 1) {
      out[i] = binary.charCodeAt(i)
    }
    const engine = window.__QN_ENGINE as MockEngine | undefined
    engine?.pushFrame(out.buffer)
  }, bytes.toString("base64"))
}

// ------------------------------------------------------------- frames

export interface FrameParts {
  meta: Record<string, unknown> & {
    now: number
    t0: number
    t1: number
    rows: (Record<string, unknown> & { label: string })[]
  }
  payload: Buffer
}

export function splitFrame(file: Buffer): FrameParts {
  const length = file.readUInt32LE(8)
  const meta = JSON.parse(
    file.subarray(12, 12 + length).toString("utf8")
  ) as FrameParts["meta"]
  const pad = (4 - (length % 4)) % 4
  return { meta, payload: file.subarray(12 + length + pad) }
}

export function joinFrame(meta: object, payload: Buffer): Buffer {
  const json = Buffer.from(JSON.stringify(meta), "utf8")
  const pad = (4 - (json.length % 4)) % 4
  const header = Buffer.alloc(12)
  header.write("QNFR", 0, "ascii")
  header.writeUInt16LE(1, 4)
  header.writeUInt32LE(json.length, 8)
  return Buffer.concat([header, json, Buffer.alloc(pad), payload])
}

/** A frame with `f32` samples (min/max pairs for column rows). */
export function encodeFrame(meta: object, samples: number[]): Buffer {
  const payload = Buffer.alloc(samples.length * 4)
  for (let i = 0; i < samples.length; i += 1) {
    payload.writeFloatLE(samples[i] ?? Number.NaN, i * 4)
  }
  return joinFrame(meta, payload)
}

/** `live-120s.bin`: the eight BHZ rows on a fixed 120 s window. */
export const LIVE = splitFrame(
  readFileSync(new URL("./fixtures/live-120s.bin", import.meta.url))
)
export const LIVE_T0 = LIVE.meta.t0
export const LIVE_T1 = LIVE.meta.t1
/** The clock the harness starts with (the live frame's `now`). */
export const LIVE_NOW = LIVE.meta.now

export const DEFAULT_ROWS = [
  "TW.KMNB..BHZ",
  "TW.NACB..BHZ",
  "TW.SSLB..BHZ",
  "TW.TPUB..BHZ",
  "TW.TWGB..BHZ",
  "TW.YHNB..BHZ",
  "TW.YULB..BHZ",
  "IU.TATO.00.BHZ",
]

/** The live frame with these picks (and theoretical arrivals) on each station's row. */
export function liveFrameWithPicks(
  picks: EventView["picks"],
  arrivals: { nslc: string; phase: string; time: number }[] = []
): Buffer {
  const meta = structuredClone(LIVE.meta)
  for (const row of meta.rows) {
    const station = row.label.split(".").slice(0, 2).join(".")
    row.picks = picks
      .filter((pick) => pick.nslc.startsWith(`${station}.`))
      .map((pick) => ({
        phase: pick.phase,
        time: pick.time,
        polarity: pick.polarity,
        weight: pick.weight,
      }))
    row.arrivals = arrivals
      .filter((item) => item.nslc.startsWith(`${station}.`))
      .map((item) => ({ phase: item.phase, time: item.time }))
  }
  return joinFrame(meta, LIVE.payload)
}

// ----------------------------------------------------------- stations

export interface StationSpot {
  net: string
  sta: string
  loc: string
  lat: number
  lon: number
  name: string
}

/** The eight row stations, then three without rows (outlined on the map). */
export const SPOTS: StationSpot[] = [
  {
    net: "TW",
    sta: "KMNB",
    loc: "",
    lat: 24.464,
    lon: 118.388,
    name: "Kinmen",
  },
  { net: "TW", sta: "NACB", loc: "", lat: 24.173, lon: 121.595, name: "Nanao" },
  {
    net: "TW",
    sta: "SSLB",
    loc: "",
    lat: 23.787,
    lon: 120.954,
    name: "Shuili",
  },
  { net: "TW", sta: "TPUB", loc: "", lat: 23.3, lon: 120.63, name: "Taipu" },
  { net: "TW", sta: "TWGB", loc: "", lat: 22.817, lon: 121.079, name: "Taiwu" },
  {
    net: "TW",
    sta: "YHNB",
    loc: "",
    lat: 24.67,
    lon: 121.371,
    name: "Yuanshan",
  },
  { net: "TW", sta: "YULB", loc: "", lat: 23.392, lon: 121.298, name: "Yuli" },
  {
    net: "IU",
    sta: "TATO",
    loc: "00",
    lat: 24.975,
    lon: 121.497,
    name: "Taipei",
  },
  {
    net: "TW",
    sta: "HWAB",
    loc: "",
    lat: 23.975,
    lon: 121.613,
    name: "Hualien",
  },
  {
    net: "TW",
    sta: "CHGB",
    loc: "",
    lat: 23.097,
    lon: 121.374,
    name: "Chenggong",
  },
  { net: "TW", sta: "LYUB", loc: "", lat: 22.037, lon: 121.558, name: "Lanyu" },
]

export function spot(sta: string): StationSpot {
  const found = SPOTS.find((item) => item.sta === sta)
  if (!found) {
    throw new Error(`unknown station ${sta}`)
  }
  return found
}

export function nslcOf(sta: string, component = "Z"): string {
  const item = spot(sta)
  return `${item.net}.${item.sta}.${item.loc}.BH${component}`
}

export function stationList(spots: StationSpot[] = SPOTS): Station[] {
  return spots.map((item) => ({
    id: { net: item.net, sta: item.sta },
    name: item.name,
    lat: item.lat,
    lon: item.lon,
    channels: ["BHZ", "BHN", "BHE"].map((cha) => ({ loc: item.loc, cha })),
  }))
}

export async function pushStations(page: Page, spots: StationSpot[] = SPOTS) {
  await notice(page, { type: "stations", stations: stationList(spots) })
}

export async function pushCatalog(page: Page, items: CatalogItem[]) {
  await notice(page, {
    type: "catalog",
    catalog: {
      state: "ready",
      items,
      fetched_at: items[0]?.time ?? null,
      message: null,
    },
  })
}

/** Great-circle distance in km, as the page sorts by it. */
export function distanceKm(
  lat1: number,
  lon1: number,
  lat2: number,
  lon2: number
): number {
  const rad = Math.PI / 180
  const dLat = (lat2 - lat1) * rad
  const dLon = (lon2 - lon1) * rad
  const a =
    Math.sin(dLat / 2) ** 2 +
    Math.cos(lat1 * rad) * Math.cos(lat2 * rad) * Math.sin(dLon / 2) ** 2
  return 2 * 6371 * Math.asin(Math.min(1, Math.sqrt(a)))
}

// -------------------------------------------------------------- events

type Pick = EventView["picks"][number]
type Origin = NonNullable<EventView["origin"]>
type Reference = NonNullable<EventView["reference"]>

/**
 * An event view as the engine sends it. Like `EventSession::view`, the locate
 * prerequisite names how many picks and stations there are.
 */
export function event(extra: Partial<EventView> = {}): EventView {
  const base = emptyEventView({ revision: 1 })
  const current = extra.current_id ?? base.current_id
  const picks = (extra.picks ?? []).map((item) => ({
    ...item,
    event_id: current,
  }))
  const stations = new Set(
    picks.map((item) => item.nslc.split(".").slice(0, 2).join("."))
  ).size
  return withCurrentEvent({
    ...base,
    ...extra,
    picks,
    unassociated:
      extra.unassociated ??
      (extra.other_picks ?? []).filter((item) => item.event_id === null).length,
    prerequisites: extra.prerequisites ?? {
      ...base.prerequisites,
      locate:
        picks.length >= 4 && stations >= 3
          ? null
          : {
              key: "event.need_picks",
              args: { picks: String(picks.length), stations: String(stations) },
            },
      magnitudes: extra.origin ? null : base.prerequisites.magnitudes,
    },
  })
}

/**
 * Another workspace event's `events[]` entry (`#number`). Put it in `events`
 * next to the current one; `event()` keeps it as it is.
 */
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

/**
 * A pick of the current event. `event()` sets `event_id` to the view's
 * current event; picks for `other_picks` set it themselves (null =
 * unassociated).
 */
export function pick(
  nslc: string,
  phase: "P" | "S",
  time: number,
  extra: Partial<Pick> = {}
): Pick {
  return {
    id: pickId(nslc, phase, time),
    event_id: "e1",
    nslc,
    phase,
    time,
    uncertainty: 0.05,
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
    time: LIVE_T0 + 20,
    lat: 23.952,
    lon: 121.604,
    depth_km: 14.6,
    rms: 0.14,
    erh_km: 1.8,
    erz_km: 2.6,
    gap_deg: 142,
    dmin_km: 9.1,
    quality: "B",
    quality_fit: "A",
    quality_geometry: "B",
    n_stations: 7,
    n_p: 7,
    n_s: 5,
    velocity_model: "taiwan_h14_1d",
    unreliable: false,
    arrivals: [],
    ...extra,
  }
}

export function reference(extra: Partial<Reference> = {}): Reference {
  return {
    catalog_id: "us7000qn1a",
    time: LIVE_T0 + 19.2,
    lat: 23.96,
    lon: 121.61,
    depth_km: 13.8,
    magnitude: 4.6,
    mag_type: "mb",
    place: "13 km SSE of Hualien City, Taiwan",
    ...extra,
  }
}

export const READY = { locate: null, autopick: null, magnitudes: null }
export const BUSY = { key: "event.busy", args: {} }

// ------------------------------------------------------------ readback

export async function commands(page: Page): Promise<EventCommand[]> {
  return page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine | undefined
    return [...(engine?.events ?? [])]
  })
}

export async function commandsOf<T extends EventCommand["type"]>(
  page: Page,
  type: T
): Promise<Extract<EventCommand, { type: T }>[]> {
  const all = await commands(page)
  return all.filter(
    (item): item is Extract<EventCommand, { type: T }> => item.type === type
  )
}

export interface MainView {
  rows: string[]
  kinds: string[]
  window: TimeWindow
  filter: WaveFilter | null
}

/** The `main` wave viewport the page last sent. */
export async function mainView(page: Page): Promise<MainView | null> {
  return page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine | undefined
    const spec = engine?.viewports.get("main")
    if (!spec) {
      return null
    }
    return {
      rows: spec.rows.map(
        (row) =>
          `${row.nslc.net}.${row.nslc.sta}.${row.nslc.loc}.${row.nslc.cha}`
      ),
      kinds: spec.rows.map((row) => row.kind),
      window: spec.window,
      filter: spec.display.filter ?? null,
    }
  })
}

export interface HeliView {
  nslc: string
  line_s: number
  lines: number
  end: number | null
  filter: WaveFilter | null
  px_width: number
  axis_px_width: number
}

/** The helicorder spec the page last sent, or null when there is none. */
export async function heliView(page: Page): Promise<HeliView | null> {
  return page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine | undefined
    const spec = engine?.helicorders.get("helicorder")
    if (!spec) {
      return null
    }
    const { net, sta, loc, cha } = spec.nslc
    return {
      nslc: `${net}.${sta}.${loc}.${cha}`,
      line_s: spec.line_s,
      lines: spec.lines,
      end: spec.end,
      filter: spec.display.filter ?? null,
      px_width: spec.px_width,
      axis_px_width: spec.display.axis_px_width ?? 0,
    }
  })
}

export interface Persisted {
  rows?: { nslc: string; kind: string }[]
  heli?: {
    nslc: string | null
    follow: boolean
    line_s: number
    span_h: number
    filter: WaveFilter
  }
  map?: { base: string; showCatalog: boolean; showLabels: boolean }
  /** The pick method, model and display are the engine's (docs/STATE.md P12). */
  prefs?: {
    runInBackground?: boolean
    hardwareAcceleration?: boolean
  }
  eventPanel?: {
    collapsed: boolean
    open: {
      events?: boolean
      picks: boolean
      locate: boolean
      magnitude: boolean
    }
  }
}

/** The persisted workspace (`qn.workspace.v2`). */
export async function persisted(page: Page): Promise<Persisted> {
  const text = await page.evaluate(() =>
    localStorage.getItem("qn.workspace.v2")
  )
  return text ? (JSON.parse(text) as Persisted) : {}
}

/** `HH:MM:SS.sss` at an offset from UTC, as the page writes times. */
export function clock(epoch: number, offsetSeconds = 8 * 3600): string {
  const day = 86_400_000
  let millis = Math.round((epoch + offsetSeconds) * 1000) % day
  if (millis < 0) {
    millis += day
  }
  const pad = (n: number, width = 2) => String(n).padStart(width, "0")
  const secs = Math.floor(millis / 1000)
  return `${pad(Math.floor(secs / 3600))}:${pad(Math.floor(secs / 60) % 60)}:${pad(secs % 60)}.${pad(millis % 1000, 3)}`
}

/** Seconds of the day from `HH:MM:SS.sss`. */
export function secondsOfDay(text: string): number {
  const match = /(\d\d):(\d\d):(\d\d(?:\.\d+)?)/.exec(text)
  if (!match) {
    return Number.NaN
  }
  return Number(match[1]) * 3600 + Number(match[2]) * 60 + Number(match[3])
}

/** The one solid accent button in the event panel, by its `data-action`. */
export async function primaryActions(page: Page): Promise<string[]> {
  return page
    .locator("[data-event-panel] [data-primary]")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getAttribute("data-action") ?? "")
    )
}
