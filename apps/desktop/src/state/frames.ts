import type { Frame, Row, SpectroGrid } from "@/engine/frame.ts"
import { isDocumentVisible, subscribeVisibility } from "@/lib/visibility.ts"

export interface FrameSlot {
  frame: Frame | null
  arrivedAt: number
}

const EMPTY_SLOT: FrameSlot = { frame: null, arrivedAt: 0 }

type GridLayout = Pick<SpectroGrid, "k0" | "cols" | "bins" | "dt">

/** Where a grid sits. A patch or a carried payload needs the same four. */
function sameLayout(a: GridLayout, b: GridLayout): boolean {
  return (
    a.k0 === b.k0 && a.cols === b.cols && a.bins === b.bins && a.dt === b.dt
  )
}

/** `grid` without the patch fields: its payload is the whole grid. */
function wholeGrid(grid: SpectroGrid): SpectroGrid {
  const whole = { ...grid }
  delete whole.patchK0
  delete whole.patchCols
  delete whole.patchBase
  return whole
}

/** The patch fields of `grid`, to carry with its samples. */
function patchOf(grid: SpectroGrid): Partial<SpectroGrid> {
  return grid.patchK0 === undefined
    ? {}
    : {
        patchK0: grid.patchK0,
        patchCols: grid.patchCols,
        patchBase: grid.patchBase,
      }
}

/** One spectrogram row's whole grid, as the page last had it. */
interface HeldGrid extends GridLayout {
  samples: Float32Array
}

/** Whole grids by viewport, then by `label`, with a count for a label shown twice. */
export type HeldGrids = Map<string, Map<string, HeldGrid>>

/**
 * `frame` with every spectrogram patch written over the whole grid `held`
 * keeps for its row, so each reader (renderers, hit tests, the CPU copy) sees
 * the whole grid. Run on every wave frame as it arrives, drawn or not: then
 * no patch is lost. A patched row keeps `patchK0` and `patchCols` and gets
 * `patchBase`, the grid the patch was written over, so a renderer that holds
 * exactly that grid may upload just those columns.
 *
 * The engine patches only a grid the page holds, of the same layout. A patch
 * with no such grid (none held yet, or another layout) becomes a row without
 * a payload: the row keeps what it drew until a whole grid comes, as one does
 * for the `setViewport` each page sends when it opens.
 */
export function applySpectroPatches(held: HeldGrids, frame: Frame): Frame {
  if (frame.helicorder) {
    return frame
  }
  let grids = held.get(frame.viewport)
  const seen = new Map<string, number>()
  const keys = new Set<string>()
  let changed = false
  const rows = frame.rows.map((row) => {
    const grid = row.grid
    if (row.mode !== "spectrogram" || !grid) {
      return row
    }
    const nth = seen.get(row.label) ?? 0
    seen.set(row.label, nth + 1)
    const key = `${row.label}\u0000${nth}`
    keys.add(key)
    if (!grid.hasPayload) {
      return row
    }
    const whole = grid.cols * grid.bins
    if (grid.patchK0 === undefined || grid.patchCols === undefined) {
      if (whole > 0 && row.samples.length >= whole) {
        if (!grids) {
          grids = new Map()
          held.set(frame.viewport, grids)
        }
        grids.set(key, {
          samples: row.samples,
          k0: grid.k0,
          cols: grid.cols,
          bins: grid.bins,
          dt: grid.dt,
        })
      } else {
        grids?.delete(key)
      }
      return row
    }
    changed = true
    const base = grids?.get(key)
    const at = (grid.patchK0 - grid.k0) * grid.bins
    const length = grid.patchCols * grid.bins
    if (
      !grids ||
      !base ||
      !sameLayout(base, grid) ||
      !Number.isInteger(at) ||
      at < 0 ||
      length < 1 ||
      at + length > whole ||
      row.samples.length < length
    ) {
      grids?.delete(key)
      return {
        ...row,
        count: 0,
        samples: new Float32Array(0),
        grid: { ...wholeGrid(grid), hasPayload: false },
      }
    }
    const samples = new Float32Array(whole)
    samples.set(base.samples.subarray(0, whole))
    samples.set(row.samples.subarray(0, length), at)
    grids.set(key, { ...base, samples })
    return {
      ...row,
      count: whole / 2,
      samples,
      grid: { ...grid, patchBase: base.samples },
    }
  })
  if (grids) {
    // Deleting the entry just visited does not disturb a Map's iteration.
    for (const key of grids.keys()) {
      if (!keys.has(key)) {
        grids.delete(key)
      }
    }
  }
  return changed ? { ...frame, rows } : frame
}

/**
 * When a newly arrived frame overwrites a frame no renderer has drawn (the
 * page is hidden, or two frames land between paints), carry forward each
 * spectrogram payload that frame had and `next` does not, so the renderer
 * never misses an upload.
 *
 * Wave rows match by label, with the same grid layout. A patch in `next`
 * over the grid of the frame it overwrites grows to cover both patches, over
 * the grid before them; over a whole grid nobody drew, it is uploaded whole.
 *
 * Helicorder rows match by index, on the same line start and grid layout:
 * every line whose payload changed in any of the coalesced frames is
 * uploaded.
 */
export function mergeCoalescedSpectroPayloads(prev: Frame, next: Frame): Frame {
  if (prev.viewport !== next.viewport) {
    return next
  }
  if (prev.helicorder || next.helicorder) {
    return mergeCoalescedLines(prev, next)
  }
  let prevByLabel: Map<string, Row> | null = null
  for (const row of prev.rows) {
    if (
      row.mode === "spectrogram" &&
      row.grid?.hasPayload &&
      row.grid.cols > 0 &&
      row.grid.bins > 0 &&
      row.samples.length >= row.grid.cols * row.grid.bins
    ) {
      if (!prevByLabel) {
        prevByLabel = new Map()
      }
      prevByLabel.set(row.label, row)
    }
  }
  if (!prevByLabel) {
    return next
  }
  let changed = false
  const rows = next.rows.map((row) => {
    const grid = row.grid
    if (row.mode !== "spectrogram" || !grid) {
      return row
    }
    const carry = prevByLabel.get(row.label)
    const cg = carry?.grid
    if (!carry || !cg) {
      return row
    }
    if (grid.hasPayload) {
      if (grid.patchK0 === undefined || grid.patchCols === undefined) {
        return row
      }
      changed = true
      const k0 = cg.patchK0
      const cols = cg.patchCols
      if (
        grid.patchBase !== carry.samples ||
        k0 === undefined ||
        cols === undefined ||
        !sameLayout(cg, grid)
      ) {
        // Written over a grid no renderer has: this payload goes whole.
        return { ...row, grid: wholeGrid(grid) }
      }
      const lo = Math.min(k0, grid.patchK0)
      const hi = Math.max(k0 + cols, grid.patchK0 + grid.patchCols)
      return {
        ...row,
        grid: {
          ...grid,
          patchK0: lo,
          patchCols: hi - lo,
          patchBase: cg.patchBase,
        },
      }
    }
    if (!sameLayout(cg, grid)) {
      return row
    }
    changed = true
    return {
      ...row,
      count: carry.count,
      samples: carry.samples,
      grid: { ...wholeGrid(grid), ...patchOf(cg), hasPayload: true },
    }
  })
  return changed ? { ...next, rows } : next
}

/** The helicorder half of {@link mergeCoalescedSpectroPayloads}. */
function mergeCoalescedLines(prev: Frame, next: Frame): Frame {
  const prevLines = prev.helicorder?.lines
  const lines = next.helicorder?.lines
  if (!prevLines || !lines) {
    return next
  }
  let changed = false
  const rows = next.rows.map((row, index) => {
    const grid = row.grid
    const old = prev.rows[index]
    const og = old?.grid
    if (
      row.mode !== "spectrogram" ||
      !grid ||
      grid.hasPayload ||
      !old ||
      old.mode !== "spectrogram" ||
      !og?.hasPayload ||
      prevLines[index] !== lines[index] ||
      !sameLayout(og, grid) ||
      old.samples.length < og.cols * og.bins
    ) {
      return row
    }
    changed = true
    return {
      ...row,
      count: old.count,
      samples: old.samples,
      grid: { ...grid, hasPayload: true },
    }
  })
  return changed ? { ...next, rows } : next
}

/**
 * `next` with each kept helicorder line (`row.kept`, sent with no samples)
 * given the samples and count it had in `prev`, so the WebGL buffers, the
 * canvas 2D fallback and any other reader see every line whole. Such a row
 * keeps `kept` and the very samples array of `prev`, which is what lets
 * `WaveResources.sync` skip its upload. The engine keeps a line only when
 * the frame before had the same line in the same row; a row `prev` cannot
 * fill (no previous frame, another viewport or other lines) stays empty.
 */
export function fillKeptRows(prev: Frame | null, next: Frame): Frame {
  const lines = next.helicorder?.lines
  if (!lines || !next.rows.some((row) => row.kept)) {
    return next
  }
  const prevLines = prev?.helicorder?.lines
  if (
    !prev ||
    !prevLines ||
    prev.viewport !== next.viewport ||
    prev.rows.length !== next.rows.length
  ) {
    return next
  }
  let changed = false
  const rows = next.rows.map((row, index) => {
    const old = prev.rows[index]
    if (
      !row.kept ||
      !old ||
      old.mode !== row.mode ||
      prevLines[index] !== lines[index]
    ) {
      return row
    }
    changed = true
    return { ...row, count: old.count, samples: old.samples }
  })
  return changed ? { ...next, rows } : next
}

type FrameKind = "wave" | "heli"

/**
 * Latest wave and helicorder frames, outside React state so only panes
 * re-render. While the page is hidden nothing is drawn, so frames are stored
 * without telling the panes; showing the page tells each kind that changed
 * once.
 */
export class FrameStore {
  wave: FrameSlot = EMPTY_SLOT
  heli: FrameSlot = EMPTY_SLOT
  private waveSynced = true
  private heliSynced = true
  /** Whole spectrogram grids the wave frames' patches are written over. */
  private readonly held: HeldGrids = new Map()
  private readonly waveListeners = new Set<() => void>()
  private readonly heliListeners = new Set<() => void>()
  /** Kinds stored while hidden and not told yet. */
  private readonly unseen = new Set<FrameKind>()
  /** Set while `unseen` waits for the page to show. */
  private stopWaiting: (() => void) | null = null

  subscribeWave = (listener: () => void): (() => void) => {
    this.waveListeners.add(listener)
    return () => {
      this.waveListeners.delete(listener)
    }
  }

  subscribeHeli = (listener: () => void): (() => void) => {
    this.heliListeners.add(listener)
    return () => {
      this.heliListeners.delete(listener)
    }
  }

  /** A renderer took `frame`: the next frame need not carry its payloads. */
  markSynced(kind: FrameKind, frame: Frame): void {
    if (kind === "wave" && this.wave.frame === frame) {
      this.waveSynced = true
    }
    if (kind === "heli" && this.heli.frame === frame) {
      this.heliSynced = true
    }
  }

  set(kind: FrameKind, frame: Frame): void {
    if (kind === "wave") {
      // Patched on arrival, hidden or not, so a frame that is never drawn
      // still passes its columns on to the next one.
      const whole = applySpectroPatches(this.held, frame)
      const merged =
        !this.waveSynced && this.wave.frame
          ? mergeCoalescedSpectroPayloads(this.wave.frame, whole)
          : whole
      this.wave = { frame: merged, arrivedAt: performance.now() }
      this.waveSynced = false
    } else {
      // Filled on arrival, hidden or not, so a frame that is never drawn
      // still passes its lines on to the next one.
      const filled = fillKeptRows(this.heli.frame, frame)
      const merged =
        !this.heliSynced && this.heli.frame
          ? mergeCoalescedSpectroPayloads(this.heli.frame, filled)
          : filled
      this.heli = { frame: merged, arrivedAt: performance.now() }
      this.heliSynced = false
    }
    if (isDocumentVisible()) {
      this.notify(kind)
      return
    }
    this.unseen.add(kind)
    this.stopWaiting ??= subscribeVisibility(this.onVisibility)
  }

  private readonly onVisibility = (): void => {
    if (!isDocumentVisible()) {
      return
    }
    this.stopWaiting?.()
    this.stopWaiting = null
    const kinds = [...this.unseen]
    this.unseen.clear()
    for (const kind of kinds) {
      this.notify(kind)
    }
  }

  private notify(kind: FrameKind): void {
    for (const listener of kind === "wave"
      ? this.waveListeners
      : this.heliListeners) {
      listener()
    }
  }
}
