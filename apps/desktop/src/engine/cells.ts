import type { SpectroGrid } from "./frame.ts"

/** The band a grid shows, as fractions of Nyquist, and its colour scale. */
export interface SpectroScale {
  readonly yMin: number
  readonly yMax: number
  readonly dbMin: number
  readonly dbMax: number
}

/**
 * The whole grid the page holds for one spectrogram row: the only copy, read
 * by the renderers and the crosshair. `FrameStore` writes each frame into it
 * and hands the same object to the row on every frame, so it always is the
 * last grid received, also when a frame withholds the grid or is never drawn.
 * A reader that keeps something made from it compares `version`.
 */
export class SpectroCells {
  k0 = 0
  dt = 0
  /** 0 until a whole grid came. */
  cols = 0
  bins = 0
  /** Column-major, bottom bin first: the buffer of the frame that sent it, patched in place. */
  samples: Float32Array = new Float32Array(0)
  /** Grows with every write. */
  version = 0
  /** Replaced, never changed, so a reader may keep one beside its `version`. */
  scale: SpectroScale = { yMin: 0, yMax: 1, dbMin: 0, dbMax: 1 }
  /** The version that last wrote each column. */
  private written = new Uint32Array(0)
  /** Every column is up to date, so a patch may be written over them. */
  private complete = false

  /**
   * Takes what a frame sent for the row: `sent` is the whole grid, or a
   * patch's columns, or nothing.
   *
   * The engine patches only a grid the page holds, of the same layout. After
   * a patch that does not fit, these cells keep what they have and take no
   * patch until a whole grid comes, as one does for the `setViewport` each
   * page sends when it opens.
   */
  receive(grid: SpectroGrid, sent: Float32Array): void {
    const { k0, dt, cols, bins, dbMin, dbMax, patchK0, patchCols } = grid
    if (cols > 0 && bins > 0 && grid.fMax > 0) {
      const nyq = grid.fNyq > 0 ? grid.fNyq : grid.fMax
      const yMin = Math.min(1, Math.max(0, grid.fMin / nyq))
      const yMax = Math.min(1, Math.max(yMin, grid.fMax / nyq))
      const finite = Number.isFinite(dbMin) && Number.isFinite(dbMax)
      this.scale = {
        yMin,
        yMax,
        dbMin: finite ? dbMin : this.scale.dbMin,
        dbMax: finite ? dbMax : this.scale.dbMax,
      }
    }
    if (!grid.hasPayload) {
      return
    }
    if (patchK0 === undefined || patchCols === undefined) {
      this.complete =
        cols > 0 && bins > 0 && dt > 0 && sent.length >= cols * bins
      if (this.complete) {
        this.version += 1
        this.k0 = k0
        this.dt = dt
        this.cols = cols
        this.bins = bins
        this.samples = sent
        this.written = new Uint32Array(cols).fill(this.version)
      }
      return
    }
    const first = patchK0 - k0
    const end = first + patchCols
    this.complete &&=
      k0 === this.k0 &&
      dt === this.dt &&
      cols === this.cols &&
      bins === this.bins &&
      Number.isInteger(first) &&
      first >= 0 &&
      end > first &&
      end <= cols &&
      sent.length >= patchCols * bins
    if (this.complete) {
      this.version += 1
      this.samples.set(sent.subarray(0, patchCols * bins), first * bins)
      this.written.fill(this.version, first, end)
    }
  }

  /** `[first, end)`: the columns written after `version`, and any between them. */
  writtenSince(version: number): [number, number] {
    const { written } = this
    let first = 0
    let end = written.length
    while (first < end && written[first] <= version) {
      first += 1
    }
    while (end > first && written[end - 1] <= version) {
      end -= 1
    }
    return [first, end]
  }
}
