import type { FaultReference, TsunamiFault } from "@/engine/tsunami.ts"

/**
 * A source model of several rectangles from pasted text: a row per rectangle,
 * columns parted by tabs, commas, semicolons or spaces. A first row with names
 * gives the order of the columns; without one it is {@link FAULT_COLUMNS}.
 */

export const FAULT_COLUMNS = [
  "lon",
  "lat",
  "depth_km",
  "strike",
  "dip",
  "rake",
  "length_km",
  "width_km",
  "slip_m",
  "start_s",
  "rise_s",
] as const
type Column = (typeof FAULT_COLUMNS)[number]

/** The last two may be left out: the whole fault slips at once. */
const REQUIRED = FAULT_COLUMNS.slice(0, 9)

const LIMITS: Partial<Record<Column, readonly [number, number]>> = {
  lon: [-180, 360],
  lat: [-90, 90],
  depth_km: [0, 800],
  dip: [0, 90],
  length_km: [0.001, 5000],
  width_km: [0.001, 1000],
  start_s: [0, 7200],
  rise_s: [0, 7200],
}

/** Other names of the columns, as files of finite faults write them. */
const ALIASES: Record<string, Column> = {
  longitude: "lon",
  x: "lon",
  latitude: "lat",
  y: "lat",
  depth: "depth_km",
  z: "depth_km",
  length: "length_km",
  l: "length_km",
  width: "width_km",
  w: "width_km",
  slip: "slip_m",
  start: "start_s",
  t: "start_s",
  rise: "rise_s",
}

export type FaultTextError =
  | { kind: "empty" }
  /** A column that the first row does not name. */
  | { kind: "column"; column: Column }
  /** Too few values, or one that is not a number, in a line (from 1). */
  | { kind: "row"; line: number }
  /** A value outside what it can be. */
  | { kind: "range"; line: number; column: Column }

function columnOf(name: string): Column | null {
  const plain = name
    .toLowerCase()
    .replace(/\(.*\)$/, "")
    .trim()
  return (FAULT_COLUMNS as readonly string[]).includes(plain)
    ? (plain as Column)
    : (ALIASES[plain] ?? null)
}

export function parseFaults(
  text: string,
  reference: FaultReference
): { faults: TsunamiFault[] } | { error: FaultTextError } {
  let columns: (Column | null)[] | null = null
  const faults: TsunamiFault[] = []
  const lines = text.split(/\r?\n/)
  for (const [index, raw] of lines.entries()) {
    const line = raw.trim()
    if (line === "" || line.startsWith("#")) {
      continue
    }
    const cells = line.split(/\s*[\t,;]\s*|\s+/).filter((cell) => cell !== "")
    if (columns === null) {
      if (cells.some((cell) => Number.isNaN(Number(cell)))) {
        columns = cells.map(columnOf)
        const missing = REQUIRED.find((column) => !columns!.includes(column))
        if (missing !== undefined) {
          return { error: { kind: "column", column: missing } }
        }
        continue
      }
      columns = [...FAULT_COLUMNS]
    }
    const values: Partial<Record<Column, number>> = {}
    columns.forEach((column, i) => {
      if (column !== null && cells[i] !== undefined) {
        values[column] = Number(cells[i])
      }
    })
    if (
      REQUIRED.some((column) => values[column] === undefined) ||
      Object.values(values).some((value) => !Number.isFinite(value))
    ) {
      return { error: { kind: "row", line: index + 1 } }
    }
    for (const column of FAULT_COLUMNS) {
      const limits = LIMITS[column]
      const value = values[column]
      if (
        limits !== undefined &&
        value !== undefined &&
        (value < limits[0] || value > limits[1])
      ) {
        return { error: { kind: "range", line: index + 1, column } }
      }
    }
    faults.push({
      ...(values as Omit<TsunamiFault, "reference" | "start_s" | "rise_s">),
      reference,
      start_s: values.start_s ?? 0,
      rise_s: values.rise_s ?? 0,
    })
  }
  return faults.length === 0 ? { error: { kind: "empty" } } : { faults }
}

/** The moment magnitude of rectangles for a rigidity in GPa. */
export function faultsMw(
  faults: readonly TsunamiFault[],
  rigidityGpa: number
): number {
  const m0 = faults.reduce(
    (sum, f) =>
      sum + rigidityGpa * 1e9 * f.length_km * 1e3 * f.width_km * 1e3 * f.slip_m,
    0
  )
  return (Math.log10(m0) - 9.1) / 1.5
}
