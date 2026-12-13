import { expect, it } from "vitest"

import type { ProgressRow, ProgressView } from "@/engine/client.ts"
import { readRow } from "./heads.ts"

// A 120 s window from t = 1000; the scope is the same window.
const edges = { left: 1000, span: 120 }
const scope = { t0: 1000, t1: 1120 }

function progress(rows: ProgressRow[]): ProgressView {
  return { stage: "picking", done: 0, total: rows.length, rows }
}

function row(
  station: string,
  state: ProgressRow["state"],
  t: number | null = null,
  error: string | null = null
): ProgressRow {
  return { station, state, t, error }
}

it("draws nothing while no job holds the event", () => {
  const running = progress([row("TW.NACB", "running", 1030)])
  expect(readRow("TW.NACB..BHZ", true, false, running, edges, scope)).toBe(null)
})

it("dims waiting, failed and untouched rows whole", () => {
  const rows = progress([
    row("TW.NACB", "waiting"),
    row("TW.SSLB", "failed", null, "unsupported sample rate 10 Hz"),
  ])
  const full = [{ left: 0, width: 100 }]
  expect(readRow("TW.NACB..BHZ", true, true, rows, edges, scope)).toEqual({
    station: "TW.NACB",
    state: "waiting",
    dims: full,
    head: null,
    spinner: false,
    error: null,
  })
  expect(readRow("TW.SSLB..BHN", true, true, rows, edges, scope)).toEqual({
    station: "TW.SSLB",
    state: "failed",
    dims: full,
    head: null,
    spinner: false,
    error: "unsupported sample rate 10 Hz",
  })
  // A station the job does not read, and stages that read none.
  for (const shown of [rows, progress([]), null]) {
    const other = readRow("IU.TATO.00.BHZ", true, true, shown, edges, scope)
    expect(other?.state).toBe("untouched")
    expect(other?.dims).toEqual(full)
    expect(other?.head).toBe(null)
  }
})

it("puts the head at the reported t and dims only what is not read", () => {
  const rows = progress([row("TW.NACB", "running", 1030)])
  const read = readRow("TW.NACB..BHZ", true, true, rows, edges, scope)
  expect(read?.state).toBe("running")
  expect(read?.head).toBeCloseTo(25, 9)
  expect(read?.spinner).toBe(false)
  expect(read?.dims).toHaveLength(1)
  expect(read?.dims[0]?.left).toBeCloseTo(25, 9)
  expect(read?.dims[0]?.width).toBeCloseTo(75, 9)
  // Every component of the station gets the same head.
  expect(readRow("TW.NACB..BHE", true, true, rows, edges, scope)).toEqual(read)
})

it("starts the bright part at scope.t0 when it is inside the window", () => {
  const rows = progress([row("TW.NACB", "running", 1060)])
  const read = readRow("TW.NACB..BHZ", true, true, rows, edges, {
    t0: 1030,
    t1: 1090,
  })
  expect(read?.head).toBeCloseTo(50, 9)
  expect(read?.dims.map((span) => [span.left, span.width])).toEqual([
    [0, 25],
    [50, 50],
  ])
})

it("draws no head outside the window, and only the part that is shown", () => {
  // Panned past the reported position: all of the shown part is read.
  const ahead = readRow(
    "TW.NACB..BHZ",
    true,
    true,
    progress([row("TW.NACB", "running", 1200)]),
    edges,
    scope
  )
  expect(ahead?.head).toBe(null)
  expect(ahead?.dims).toEqual([])
  // The window shows only time the picker has not reached yet.
  const behind = readRow(
    "TW.NACB..BHZ",
    true,
    true,
    progress([row("TW.NACB", "running", 1030)]),
    { left: 1050, span: 60 },
    scope
  )
  expect(behind?.head).toBe(null)
  expect(behind?.dims).toEqual([{ left: 0, width: 100 }])
  // At the very edges the head is still drawn.
  const edge = readRow(
    "TW.NACB..BHZ",
    true,
    true,
    progress([row("TW.NACB", "running", 1120)]),
    edges,
    scope
  )
  expect(edge?.head).toBe(100)
  expect(edge?.dims).toEqual([])
})

it("shows running without a position, or on a row without time, as bright with a spinner", () => {
  const rows = progress([
    row("TW.NACB", "running"),
    row("TW.SSLB", "running", 1030),
  ])
  for (const [label, timeAxis] of [
    ["TW.NACB..BHZ", true],
    ["TW.SSLB..BHZ", false],
  ] as const) {
    const read = readRow(label, timeAxis, true, rows, edges, scope)
    expect(read?.state).toBe("running")
    expect(read?.dims).toEqual([])
    expect(read?.head).toBe(null)
    expect(read?.spinner).toBe(true)
  }
})

it("leaves done rows bright with no head", () => {
  const rows = progress([row("TW.NACB", "done", 1119.99)])
  const read = readRow("TW.NACB..BHZ", true, true, rows, edges, scope)
  expect(read).toEqual({
    station: "TW.NACB",
    state: "done",
    dims: [],
    head: null,
    spinner: false,
    error: null,
  })
})
