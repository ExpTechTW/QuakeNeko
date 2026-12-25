import { SpectroCells } from "@/engine/cells.ts"
import type { Frame } from "@/engine/frame.ts"
import { isDocumentVisible, subscribeVisibility } from "@/lib/visibility.ts"

export interface FrameSlot {
  frame: Frame | null
  arrivedAt: number
}

const EMPTY_SLOT: FrameSlot = { frame: null, arrivedAt: 0 }

/** Spectrogram grids by row: a wave row's label, a helicorder line's start. */
type GridsByRow = Map<string, SpectroCells>

/**
 * Writes what `frame` sends of each spectrogram row's grid into the cells
 * `held` keeps for that row, and hands them to the row as `row.cells`. Run on
 * every frame as it arrives, drawn or not, so no patch is lost. Returns the
 * cells of the rows in `frame`: a row that went away drops its own.
 *
 * A whole grid's samples are kept as they came and later patches are written
 * into them, so a frame's sample buffer belongs to the store from here on.
 */
function receiveGrids(held: GridsByRow | undefined, frame: Frame): GridsByRow {
  const lines = frame.helicorder?.lines
  const next: GridsByRow = new Map()
  for (const [index, row] of frame.rows.entries()) {
    if (row.mode !== "spectrogram" || !row.grid) {
      continue
    }
    let key = lines ? String(lines[index]) : row.label
    while (next.has(key)) {
      // A label shown twice: each row has its own grid.
      key += "\u0000"
    }
    // A helicorder line comes without a grid when its channel has no samples.
    // Its start does not say which channel the held grid shows, so that grid
    // goes: it may be the one of the channel shown before.
    const kept = lines && row.grid.cols === 0 ? undefined : held?.get(key)
    const cells = kept ?? new SpectroCells()
    cells.receive(row.grid, row.samples)
    row.cells = cells
    next.set(key, cells)
  }
  return next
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
  /** The spectrogram grids the page holds, by viewport. */
  private readonly grids = new Map<string, GridsByRow>()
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

  /** Nothing to note: a row's cells say what a renderer has not uploaded yet. */
  markSynced(_kind: FrameKind, _frame: Frame): void {}

  set(kind: FrameKind, frame: Frame): void {
    // Grids and kept lines are filled on arrival, hidden or not, so a frame
    // that is never drawn still passes them on to the next one.
    this.grids.set(
      frame.viewport,
      receiveGrids(this.grids.get(frame.viewport), frame)
    )
    const arrivedAt = performance.now()
    if (kind === "wave") {
      this.wave = { frame, arrivedAt }
    } else {
      this.heli = { frame: fillKeptRows(this.heli.frame, frame), arrivedAt }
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
