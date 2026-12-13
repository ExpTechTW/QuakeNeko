import type { ProgressRow, ProgressView } from "@/engine/client.ts"
import { stationOf } from "@/state/workspace.ts"

/**
 * Read heads (docs/DESIGN.md, "Read heads (true scan)"): while a job runs,
 * each wave row shows what the engine reports for its station in
 * `progress.rows`, and nothing else. Positions only change when a new notice
 * arrives; this module only maps that notice onto the plot.
 */

/** `data-row-state` of a row overlay. `untouched`: the job has no row for it. */
export type ReadState = ProgressRow["state"] | "untouched"

/** A span of the plot in percent of its width. */
export interface Span {
  left: number
  width: number
}

export interface ReadRow {
  station: string
  state: ReadState
  /** Parts of the row drawn at 70%: everything the engine has not read. */
  dims: Span[]
  /** The 1 px accent line at the reported `t`, percent; null when none is drawn. */
  head: number | null
  /** The station is running without a position the row can show. */
  spinner: boolean
  /** The failure text (label tooltip) when `state` is `failed`. */
  error: string | null
}

const FULL: Span[] = [{ left: 0, width: 100 }]

function percent(t: number, edges: { left: number; span: number }): number {
  return ((t - edges.left) / edges.span) * 100
}

function clamp(value: number): number {
  return Math.min(100, Math.max(0, value))
}

/** The dimmed parts of `[0, 100]` around the bright span `[from, to]`. */
function around(from: number, to: number): Span[] {
  const a = clamp(from)
  const b = clamp(to)
  if (!(b > a)) {
    return FULL
  }
  const out: Span[] = []
  if (a > 0) {
    out.push({ left: 0, width: a })
  }
  if (b < 100) {
    out.push({ left: b, width: 100 - b })
  }
  return out
}

/**
 * The overlay of one wave row while the event is locked by a job; null when
 * nothing runs (no overlay at all).
 *
 * - no row for the station, `waiting`, `failed`: the whole row dimmed;
 * - `running` with `t` on a time row: bright from the plot's left edge or
 *   `scope.t0`, whichever is later, up to `t`, the rest dimmed, and the head
 *   at `t` when `t` is inside the window;
 * - `running` without `t`, or on a row without a time axis (spectra,
 *   particle motion): bright, with the label spinner;
 * - `done`: bright, no head.
 */
export function readRow(
  label: string,
  timeAxis: boolean,
  locked: boolean,
  progress: ProgressView | null,
  edges: { left: number; span: number },
  scope: { t0: number; t1: number } | null
): ReadRow | null {
  if (!locked) {
    return null
  }
  const station = stationOf(label)
  // `?? []`: an engine built before rows existed sends none.
  const row = (progress?.rows ?? []).find((item) => item.station === station)
  const base = { station, head: null, spinner: false, error: null }
  if (!row) {
    return { ...base, state: "untouched", dims: FULL }
  }
  switch (row.state) {
    case "waiting":
      return { ...base, state: "waiting", dims: FULL }
    case "failed":
      return { ...base, state: "failed", dims: FULL, error: row.error }
    case "done":
      return { ...base, state: "done", dims: [] }
    case "running": {
      const t = row.t
      if (t === null || !Number.isFinite(t) || !timeAxis || !(edges.span > 0)) {
        return { ...base, state: "running", dims: [], spinner: true }
      }
      const x = percent(t, edges)
      const from =
        scope && Number.isFinite(scope.t0) ? percent(scope.t0, edges) : 0
      return {
        ...base,
        state: "running",
        dims: around(Math.max(0, from), x),
        head: x >= 0 && x <= 100 ? x : null,
      }
    }
  }
}
