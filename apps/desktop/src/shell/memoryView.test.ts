import { expect, it } from "vitest"

import { fill, translate } from "@/i18n/index.ts"

import {
  formatMemory,
  memoryRows,
  memoryText,
  peakTime,
  stretches,
  type EngineMemory,
  type MemoryBreakdown,
  type MemoryReport,
} from "./memoryView.ts"

const MB = 2 ** 20

const t = (key: string, values?: Record<string, string>) =>
  fill(translate("en", key), values ?? {})

const IDLE: EngineMemory = {
  channels: 0,
  samples: 0,
  waveforms: 0,
  waveforms_spare: 0,
  drawing: { rows: 0, levels: 0, columns: 0, spectra: 0 },
  analysing: false,
  simulations: 0,
  simulating: false,
}

const LOADED: EngineMemory = {
  channels: 1464,
  samples: 167_335_200,
  waveforms: 640 * MB,
  waveforms_spare: 50 * MB,
  drawing: {
    rows: 1464,
    levels: 100 * MB,
    columns: 60 * MB,
    spectra: 40 * MB,
  },
  analysing: false,
  simulations: 0,
  simulating: false,
}

function breakdown(over: Partial<MemoryBreakdown> = {}): MemoryBreakdown {
  return {
    at: 1_798_440_000,
    process: 1800 * MB,
    live: 1100 * MB,
    engines: [
      { window: "main", memory: IDLE },
      { window: "manual-1", memory: LOADED },
    ],
    tables: { stations: 488, held: 2 * MB, mapped: 3900 * MB },
    pages: 300 * MB,
    ...over,
  }
}

function report(over: Partial<MemoryReport> = {}): MemoryReport {
  return {
    now: breakdown(),
    peak: breakdown({ at: 1_798_439_000, process: 2187 * MB }),
    machine: 65536 * MB,
    timeline: [],
    ...over,
  }
}

const sum = (rows: { part: boolean; now: number | null }[]) =>
  rows.filter((r) => !r.part).reduce((all, r) => all + (r.now ?? 0), 0)

it("the counted rows add up to what the app takes", () => {
  const { counted, beside } = memoryRows(report(), t)
  expect(counted.map((r) => r.id)).toEqual([
    // The live window holds nothing, so it has no row.
    "manual-1.all",
    "manual-1.waveforms",
    "manual-1.spare",
    "manual-1.drawing",
    "tables",
    "other",
    "kept",
  ])
  expect(sum(counted)).toBe(1800 * MB)
  const parts = counted.filter((r) => r.part)
  expect(parts.reduce((all, r) => all + (r.now ?? 0), 0)).toBe(890 * MB)
  const by = Object.fromEntries(counted.map((r) => [r.id, r]))
  expect(by["other"]?.now).toBe((1100 - 890 - 2) * MB)
  expect(by["kept"]?.now).toBe(700 * MB)
  expect(by["kept"]?.peak).toBe((2187 - 1100) * MB)
  expect(beside.map((r) => [r.id, r.now])).toEqual([
    ["mapped", 3900 * MB],
    ["pages", 300 * MB],
  ])
})

it("tsunami simulations have a line of their own, counted once", () => {
  const main = { ...IDLE, simulations: 180 * MB, simulating: true }
  const now = breakdown({ engines: [{ window: "main", memory: main }] })
  const peak = breakdown({ engines: [{ window: "main", memory: IDLE }] })
  const { counted } = memoryRows(report({ now, peak }), t)
  expect(counted.find((r) => r.id === "main.simulations")).toMatchObject({
    detail: t("memory.simulations.busy"),
    now: 180 * MB,
    peak: 0,
    part: true,
  })
  expect(counted.find((r) => r.id === "main.all")?.now).toBe(180 * MB)
  expect(sum(counted)).toBe(1800 * MB)
})

it("a window that closed, one that is busy and one that works say so", () => {
  const now = breakdown({
    engines: [
      { window: "main", memory: IDLE },
      { window: "manual-2", memory: null },
      { window: "manual-10", memory: { ...IDLE, analysing: true } },
    ],
  })
  const { counted } = memoryRows(report({ now }), t)
  const windows = counted
    .filter((r) => r.id.endsWith(".all"))
    .map((r) => [r.label, r.detail, r.now, r.peak])
  expect(windows).toEqual([
    ["Review desk 2", t("memory.window.busy"), null, 0],
    ["Review desk 10", t("memory.window.analysing"), 0, 0],
    ["Review desk 1", t("memory.window.closed"), 0, 890 * MB],
  ])
  // The closed window's parts tell what it held at the highest.
  const waveforms = counted.find((r) => r.id === "manual-1.waveforms")
  expect(waveforms).toMatchObject({
    now: 0,
    peak: 640 * MB,
    detail: "1,464 channels, 167,335,200 samples",
  })
})

it("the rows add up while part of the program is not in memory", () => {
  const now = breakdown({ process: 500 * MB })
  const { counted } = memoryRows(report({ now }), t)
  expect(counted.find((r) => r.id === "kept")?.now).toBe(0)
  const absent = counted.find((r) => r.id === "absent")
  expect([absent?.now, absent?.peak]).toEqual([-600 * MB, 0])
  expect(sum(counted)).toBe(500 * MB)
})

it("what a busy window holds is said to be under the other data", () => {
  const busy = { window: "manual-1", memory: null }
  const all = report({ now: breakdown({ engines: [busy] }) })
  const other = memoryRows(all, t).counted.find((r) => r.id === "other")
  expect(other?.detail).toBe(t("memory.other.busy"))
  expect(other?.now).toBe((1100 - 2) * MB)
})

it("the highest names its day when that is not today", () => {
  expect(peakTime(report(), 0)).toBe("06:23:20")
  const peak = breakdown({ at: 1_798_440_000 - 86_400 })
  expect(peakTime(report({ peak }), 0)).toBe("2026-12-27 06:40:00")
  // Today in Taipei, still yesterday in UTC.
  const now = breakdown({ at: 1_798_416_000 + 3600 })
  const night = breakdown({ at: 1_798_416_000 - 3600 })
  expect(peakTime(report({ now, peak: night }), 0)).toMatch(/^2026/)
  expect(peakTime(report({ now, peak: night }), 8 * 3600)).toMatch(/^\d\d:/)
})

it("sizes read as GB from 1 GB on, whole MB below", () => {
  expect(formatMemory(0)).toBe("0 MB")
  expect(formatMemory(1000)).toBe("< 1 MB")
  expect(formatMemory(690.4 * MB)).toBe("690 MB")
  expect(formatMemory(1023.9 * MB)).toBe("1023 MB")
  expect(formatMemory(1024 * MB)).toBe("1.00 GB")
  expect(formatMemory(8155 * MB)).toBe("7.96 GB")
  expect(formatMemory(-80 * MB)).toBe("−80 MB")
})

it("the copied text has every row with both sizes", () => {
  const all = report()
  const lines = memoryText(all, memoryRows(all, t), 8 * 3600, t).split("\n")
  expect(lines[0]).toBe(
    "Item\tNow 2026-12-28 14:40:00 UTC+8\tHighest 2026-12-28 14:23:20 UTC+8"
  )
  expect(lines[1]).toBe("Taken by the app\t1.76 GB\t2.14 GB")
  expect(lines).toContain(
    "  Waveforms\t640 MB\t640 MB\t1,464 channels, 167,335,200 samples"
  )
  expect(lines.at(-1)).toBe("Memory of this computer\t64.00 GB")
  expect(lines).toHaveLength(2 + 7 + 1 + 2 + 1)
})

it("the timeline ends now and is cut where nothing was read", () => {
  const now = breakdown({ at: 1000, process: 9, live: 8 })
  const runs = stretches(
    report({
      now,
      timeline: [
        [0, 1, 1],
        [10, 2, 2],
        // Asleep.
        [500, 3, 3],
        [510, 4, 4],
        // The clock was set back.
        [505, 5, 5],
        [990, 6, 6],
      ],
    })
  )
  expect(runs.map((run) => run.map((p) => p[0]))).toEqual([
    [0, 10],
    [500, 510],
    [505],
    [990, 1000],
  ])
  expect(stretches(report({ now, timeline: [[1000, 5, 5]] }))).toEqual([
    [[1000, 5, 5]],
  ])
})
