import { zoneLabel } from "@/event/format.ts"
import { clockLabel, dateLabel } from "@/lib/chartAxis.ts"

/**
 * The memory page's numbers (docs/ARCHITECTURE.md, "Memory"): the shell's
 * report as rows that add up to what the system counts for the app, for the
 * table and for the text that is copied.
 */

/** What one engine holds, in bytes (`EngineMemory` in `qn-engine`). */
export interface EngineMemory {
  channels: number
  samples: number
  waveforms: number
  waveforms_spare: number
  drawing: {
    rows: number
    levels: number
    columns: number
    spectra: number
  }
  analysing: boolean
  /** The fields of the tsunami simulations whose tabs are open. */
  simulations: number
  /** One goes on: its own arrays are not counted. */
  simulating: boolean
}

/** What the memory goes to at one moment, in bytes. */
export interface MemoryBreakdown {
  /** Unix time. */
  at: number
  /** What the system counts for the process. */
  process: number
  /** What the program holds, everything named below included. */
  live: number
  /** `main`, then `manual-<n>`; `memory` is null while an engine is busy. */
  engines: { window: string; memory: EngineMemory | null }[]
  tables: { stations: number; held: number; mapped: number }
  /** The processes that draw the pages, beside the app's own. */
  pages: number
}

export interface MemoryReport {
  now: MemoryBreakdown
  peak: MemoryBreakdown
  machine: number | null
  /** `[Unix time, process, live]`, oldest first. */
  timeline: [number, number, number][]
}

const MB = 2 ** 20
const GB = 2 ** 30

/** A size as the page shows it: `2.14 GB`, `690 MB`, `< 1 MB`, `−80 MB`. */
export function formatMemory(bytes: number): string {
  if (bytes < 0) {
    return `−${formatMemory(-bytes)}`
  }
  if (bytes >= GB) {
    return `${(bytes / GB).toFixed(2)} GB`
  }
  if (bytes > 0 && bytes < MB) {
    return "< 1 MB"
  }
  // 1023.6 MB would read as 1024 MB.
  return `${Math.min(1023, Math.round(bytes / MB))} MB`
}

/** A line of the table. `null` is unknown: that engine did not answer. */
export interface MemoryRow {
  id: string
  label: string
  /** What is in it, in a few words. */
  detail: string
  now: number | null
  peak: number | null
  /** A window's parts are set in under the window. */
  part: boolean
}

export interface MemoryRows {
  /** They add up to what the system counts for the app. */
  counted: MemoryRow[]
  /** Not part of that number. */
  beside: MemoryRow[]
}

type Texts = (key: string, values?: Record<string, string>) => string

function drawingBytes({ drawing }: EngineMemory): number {
  return drawing.levels + drawing.columns + drawing.spectra
}

function engineBytes(memory: EngineMemory): number {
  return (
    memory.waveforms +
    memory.waveforms_spare +
    drawingBytes(memory) +
    memory.simulations
  )
}

/** What the program holds that no other row names. */
function otherBytes(at: MemoryBreakdown): number {
  const named = at.engines.reduce(
    (sum, { memory }) => sum + (memory ? engineBytes(memory) : 0),
    at.tables.held
  )
  return Math.max(0, at.live - named)
}

/** Freed memory the allocator keeps, and what the system's libraries use. */
function keptBytes(at: MemoryBreakdown): number {
  return Math.max(0, at.process - at.live)
}

/**
 * What the rows above count that the system does not, negative: memory asked
 * for and not written yet, or moved out to disk.
 */
function absentBytes(at: MemoryBreakdown): number {
  return Math.min(0, at.process - at.live)
}

/** `main` or `manual-<n>` as the page names the window. */
function windowLabel(window: string, t: Texts): string {
  const number = /^manual-(\d+)$/.exec(window)?.[1]
  return number === undefined
    ? t("memory.window.live")
    : t("memory.window.manual", { n: number })
}

function count(value: number): string {
  return value.toLocaleString("en-US")
}

export function memoryRows(report: MemoryReport, t: Texts): MemoryRows {
  const { now, peak } = report
  const counted: MemoryRow[] = []
  const windows = [...now.engines, ...peak.engines].map((e) => e.window)
  for (const window of new Set(windows)) {
    const find = (at: MemoryBreakdown) =>
      at.engines.find((engine) => engine.window === window)
    /** Bytes of a window that is closed are none; a busy one's are unknown. */
    const read = (at: MemoryBreakdown, of: (m: EngineMemory) => number) => {
      const engine = find(at)
      return engine === undefined
        ? 0
        : engine.memory === null
          ? null
          : of(engine.memory)
    }
    const row = (
      id: string,
      label: string,
      detail: string,
      of: (m: EngineMemory) => number,
      part = true
    ) => ({
      id: `${window}.${id}`,
      label,
      detail,
      now: read(now, of),
      peak: read(peak, of),
      part,
    })
    const open = find(now)
    // A closed window's details are those it had at the highest.
    const memory = open === undefined ? find(peak)?.memory : open.memory
    const state =
      open === undefined
        ? t("memory.window.closed")
        : open.memory === null
          ? t("memory.window.busy")
          : open.memory.analysing
            ? t("memory.window.analysing")
            : ""
    const total = row("all", windowLabel(window, t), state, engineBytes, false)
    if (total.now === 0 && total.peak === 0 && state === "") {
      continue
    }
    counted.push(
      total,
      row(
        "waveforms",
        t("memory.waveforms"),
        memory
          ? t("memory.waveforms.detail", {
              channels: count(memory.channels),
              samples: count(memory.samples),
            })
          : "",
        (m) => m.waveforms
      ),
      row(
        "spare",
        t("memory.spare"),
        t("memory.spare.detail"),
        (m) => m.waveforms_spare
      ),
      row(
        "drawing",
        t("memory.drawing"),
        memory
          ? t("memory.drawing.detail", {
              rows: count(memory.drawing.rows),
              levels: formatMemory(memory.drawing.levels),
              columns: formatMemory(memory.drawing.columns),
              spectra: formatMemory(memory.drawing.spectra),
            })
          : "",
        drawingBytes
      )
    )
    const simulations = row(
      "simulations",
      t("memory.simulations"),
      memory?.simulating
        ? t("memory.simulations.busy")
        : t("memory.simulations.detail"),
      (m) => m.simulations
    )
    if ((simulations.now ?? 0) + (simulations.peak ?? 0) > 0) {
      counted.push(simulations)
    }
  }
  const single = (
    id: string,
    label: string,
    detail: string,
    of: (at: MemoryBreakdown) => number
  ): MemoryRow => ({
    id,
    label,
    detail,
    now: of(now),
    peak: of(peak),
    part: false,
  })
  // What a busy engine holds is known to be there, not what it is for.
  const busy = now.engines.some((engine) => engine.memory === null)
  counted.push(
    single(
      "tables",
      t("memory.tables"),
      t("memory.tables.detail"),
      (at) => at.tables.held
    ),
    single(
      "other",
      t("memory.other"),
      t(busy ? "memory.other.busy" : "memory.other.detail"),
      otherBytes
    ),
    single("kept", t("memory.kept"), t("memory.kept.detail"), keptBytes)
  )
  const absent = single(
    "absent",
    t("memory.absent"),
    t("memory.absent.detail"),
    absentBytes
  )
  if (absent.now !== 0 || absent.peak !== 0) {
    counted.push(absent)
  }
  const stations = count(now.tables.stations)
  const beside = [
    single(
      "mapped",
      t("memory.mapped"),
      t("memory.mapped.detail", { stations }),
      (at) => at.tables.mapped
    ),
    single(
      "pages",
      t("memory.pages"),
      t("memory.pages.detail"),
      (at) => at.pages
    ),
  ]
  return { counted, beside: beside.filter((r) => r.now !== 0 || r.peak !== 0) }
}

/** When the highest was, with the day when that is not today. */
export function peakTime(report: MemoryReport, offsetSeconds: number): string {
  const day = (epoch: number) => dateLabel(epoch, offsetSeconds)
  const { at } = report.peak
  const clock = clockLabel(at, offsetSeconds, 1)
  return day(at) === day(report.now.at) ? clock : `${day(at)} ${clock}`
}

/** The page as text, to send with a report of a problem. */
export function memoryText(
  report: MemoryReport,
  rows: MemoryRows,
  offsetSeconds: number,
  t: Texts
): string {
  const clock = (epoch: number) =>
    `${dateLabel(epoch, offsetSeconds)} ${clockLabel(epoch, offsetSeconds, 1)} ${zoneLabel(offsetSeconds)}`
  const size = (bytes: number | null) =>
    bytes === null ? "?" : formatMemory(bytes)
  const line = (row: MemoryRow) =>
    `${row.part ? "  " : ""}${row.label}\t${size(row.now)}\t${size(row.peak)}` +
    (row.detail ? `\t${row.detail}` : "")
  const machine =
    report.machine === null
      ? []
      : [`${t("memory.machine")}\t${formatMemory(report.machine)}`]
  return [
    `${t("memory.column.item")}\t${t("memory.now")} ${clock(report.now.at)}\t${t("memory.peak")} ${clock(report.peak.at)}`,
    `${t("memory.process")}\t${size(report.now.process)}\t${size(report.peak.process)}`,
    ...rows.counted.map(line),
    t("memory.beside"),
    ...rows.beside.map(line),
    ...machine,
  ].join("\n")
}

/** A stretch of the timeline without a hole: `[Unix time, process, live]`. */
export type Stretch = [number, number, number][]

/**
 * The timeline with the reading of now at its end, cut where the machine
 * slept: a line across that time would say what nobody read.
 */
export function stretches(report: MemoryReport): Stretch[] {
  const HOLE_S = 60
  const points = [...report.timeline]
  const { at, process, live } = report.now
  const last = points[points.length - 1]
  if (last === undefined || at > last[0]) {
    points.push([at, process, live])
  }
  const found: Stretch[] = []
  let previous: number | null = null
  for (const point of points) {
    const run = found[found.length - 1]
    // A clock set back starts anew too.
    if (
      run === undefined ||
      previous === null ||
      point[0] <= previous ||
      point[0] - previous > HOLE_S
    ) {
      found.push([point])
    } else {
      run.push(point)
    }
    previous = point[0]
  }
  return found
}
