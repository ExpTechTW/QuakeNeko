import type { Frame, Row } from "@/engine/frame.ts"
import { coverageFloats, snapLeft } from "./geometry.ts"
import { GrowFloats } from "./grow.ts"
import {
  plotInk,
  rgbaToCss,
  spectroPaletteLut,
  type PlotRenderer,
  type RowLayout,
} from "./renderer.ts"
import {
  resolveSpectroDb,
  spectroSourceRows,
  type SpectroDbRange,
  type SpectroPalette,
} from "./spectro.ts"
import { xFraction, xyPlotRect, yFraction } from "./xy.ts"

interface Spectro2dSlot {
  label: string
  k0: number
  dt: number
  cols: number
  bins: number
  yMin: number
  yMax: number
  dbMin: number
  dbMax: number
  /** The payload, `cols * bins` floats of `store`. */
  values: Float32Array
  /** This slot's own copy of the payload; rewritten with each new payload. */
  store: GrowFloats
  /** Cached offscreen raster regenerated only when payload, palette, or dB range changes. */
  canvas: HTMLCanvasElement
  /** Pixels for `canvas`, reused while the grid keeps its size. */
  image: ImageData | null
  cacheKey: string
  version: number
}

/**
 * Software Canvas 2D fallback used when WebGL2 is unavailable (e.g. headless
 * VMs, Windows RDP, or broken GPU drivers). Renders the same coverage spans,
 * waveform columns/polylines, spectrograms, XY plots, and helicorder rows so
 * the viewport never degrades to a blank screen.
 */
export class Canvas2dPlot implements PlotRenderer {
  readonly backend = "canvas2d" as const
  private readonly canvas: HTMLCanvasElement
  private readonly ctx: CanvasRenderingContext2D
  private readonly spectros: (Spectro2dSlot | null)[] = []
  /** Coverage quads of the last frame drawn: built once per frame, not per draw. */
  private coverage: { frame: Frame; floats: Float32Array } | null = null
  /** Where those quads are built; only `coverage` holds a view of it. */
  private readonly coverageScratch = new GrowFloats()
  private cssWidth = 0
  private cssHeight = 0
  private dpr = 1

  constructor(canvas: HTMLCanvasElement) {
    this.canvas = canvas
    const ctx = canvas.getContext("2d")
    if (!ctx) {
      throw new Error("Canvas 2D context is not available")
    }
    this.ctx = ctx
  }

  resize(): { deviceWidth: number; cssWidth: number } {
    const dpr = window.devicePixelRatio || 1
    const cssW = this.canvas.clientWidth
    const cssH = this.canvas.clientHeight
    this.dpr = dpr
    this.cssWidth = cssW
    this.cssHeight = cssH
    const width = Math.round(cssW * dpr)
    const height = Math.round(cssH * dpr)
    if (width > 0 && height > 0) {
      if (this.canvas.width !== width || this.canvas.height !== height) {
        this.canvas.width = width
        this.canvas.height = height
      }
    }
    return { deviceWidth: width, cssWidth: cssW }
  }

  sync(frame: Frame): void {
    if (!frame.helicorder) {
      // Match existing spectrogram caches by channel label so reordering rows
      // preserves cached grids when a follow-up frame withholds payloads.
      const byLabel = new Map<string, Spectro2dSlot>()
      for (const slot of this.spectros) {
        if (slot) {
          byLabel.set(slot.label, slot)
        }
      }
      const next: (Spectro2dSlot | null)[] = Array.from(
        { length: frame.rows.length },
        () => null
      )
      for (let index = 0; index < frame.rows.length; index += 1) {
        const row = frame.rows[index]
        if (!row || row.mode !== "spectrogram") {
          continue
        }
        const existing = byLabel.get(row.label)
        if (existing) {
          next[index] = existing
          byLabel.delete(row.label)
        }
      }
      this.spectros.length = 0
      this.spectros.push(...next)
    } else {
      while (this.spectros.length > frame.rows.length) {
        this.spectros.pop()
      }
    }
    for (let index = 0; index < frame.rows.length; index += 1) {
      const row = frame.rows[index]
      if (!row || row.mode !== "spectrogram") {
        this.spectros[index] = null
        continue
      }
      if (this.spectros[index] && this.spectros[index]?.label !== row.label) {
        this.spectros[index] = null
      }
      const grid = row.grid
      if (!grid) {
        continue
      }
      const existing = this.spectros[index] ?? null
      const nyq = grid.fNyq > 0 ? grid.fNyq : grid.fMax
      const yMin = nyq > 0 ? Math.min(1, Math.max(0, grid.fMin / nyq)) : 0
      const yMax = nyq > 0 ? Math.min(1, Math.max(yMin, grid.fMax / nyq)) : 1
      if (existing && grid.cols > 0 && grid.bins > 0 && grid.fMax > 0) {
        existing.yMin = yMin
        existing.yMax = yMax
        if (Number.isFinite(grid.dbMin) && Number.isFinite(grid.dbMax)) {
          existing.dbMin = grid.dbMin
          existing.dbMax = grid.dbMax
        }
      }
      if (
        !grid.hasPayload ||
        grid.cols < 1 ||
        grid.bins < 1 ||
        !(grid.dt > 0)
      ) {
        continue
      }
      const count = grid.cols * grid.bins
      if (row.samples.length < count) {
        continue
      }
      const store = existing?.store ?? new GrowFloats()
      const values = store.take(count)
      values.set(row.samples.subarray(0, count))
      if (existing) {
        existing.k0 = grid.k0
        existing.dt = grid.dt
        existing.cols = grid.cols
        existing.bins = grid.bins
        existing.yMin = yMin
        existing.yMax = yMax
        existing.dbMin = grid.dbMin
        existing.dbMax = grid.dbMax
        existing.values = values
        existing.version += 1
        existing.cacheKey = ""
      } else {
        this.spectros[index] = {
          label: row.label,
          k0: grid.k0,
          dt: grid.dt,
          cols: grid.cols,
          bins: grid.bins,
          yMin,
          yMax,
          dbMin: grid.dbMin,
          dbMax: grid.dbMax,
          values,
          store,
          canvas: document.createElement("canvas"),
          image: null,
          cacheKey: "",
          version: 1,
        }
      }
    }
  }

  draw(
    frame: Frame,
    left: number,
    span: number,
    layout?: RowLayout,
    palette: SpectroPalette = "inferno",
    spectroDb?: SpectroDbRange,
    channelSpectroDb?: Record<string, SpectroDbRange>
  ): boolean {
    const width = this.canvas.width
    const height = this.canvas.height
    if (width < 1 || height < 1 || frame.rows.length === 0) {
      return false
    }
    const ctx = this.ctx
    const cssW = this.cssWidth > 0 ? this.cssWidth : width
    const cssH = this.cssHeight > 0 ? this.cssHeight : height
    const dprX = width / cssW
    const dprY = height / cssH
    const rows = frame.rows.length
    const rowCss = layout && layout.rowPx > 0 ? layout.rowPx : cssH / rows
    const scrollCss = layout ? layout.scrollPx : 0
    const ink = plotInk()
    const traceCss = rgbaToCss(ink.trace)
    const borderCss = rgbaToCss(ink.border)

    ctx.setTransform(1, 0, 0, 1, 0, 0)
    ctx.clearRect(0, 0, width, height)
    ctx.setTransform(dprX, 0, 0, dprY, 0, 0)

    // Coverage, columns, lines and spectrograms all start from the edge
    // snapped to a whole canvas pixel, as in the WebGL path.
    this.drawCoverage(
      frame,
      snapLeft(left, span, width),
      span,
      cssW,
      rowCss,
      scrollCss
    )

    for (let index = 0; index < rows; index += 1) {
      const topCss = index * rowCss - scrollCss
      if (topCss >= cssH || topCss + rowCss <= 0) {
        continue
      }
      const row = frame.rows[index]
      ctx.save()
      ctx.beginPath()
      ctx.rect(0, topCss, cssW, rowCss)
      ctx.clip()
      this.drawRow(
        frame,
        row,
        index,
        left,
        span,
        cssW,
        topCss,
        rowCss,
        traceCss,
        borderCss,
        undefined,
        palette,
        channelSpectroDb?.[row.label] ?? spectroDb
      )
      ctx.restore()
    }

    if (rows >= 2) {
      ctx.fillStyle = borderCss
      const sepH = 1 / Math.max(dprY, 1)
      for (let index = 1; index < rows; index += 1) {
        const y = index * rowCss - scrollCss
        if (y < -1 || y > cssH + 1) {
          continue
        }
        ctx.fillRect(0, y - sepH / 2, cssW, sepH)
      }
    }
    return true
  }

  drawHelicorder(
    frame: Frame,
    palette: SpectroPalette = "inferno",
    spectroDb?: SpectroDbRange
  ): boolean {
    const heli = frame.helicorder
    const width = this.canvas.width
    const height = this.canvas.height
    if (!heli || width < 1 || height < 1 || frame.rows.length === 0) {
      return false
    }
    const ctx = this.ctx
    const cssW = this.cssWidth > 0 ? this.cssWidth : width
    const cssH = this.cssHeight > 0 ? this.cssHeight : height
    const dprX = width / cssW
    const dprY = height / cssH
    const span = frame.t1 - frame.t0
    const left = frame.t0
    const rows = frame.rows.length
    const rowCss = cssH / rows
    const half = heli.half > 0 ? heli.half : 1
    const ink = plotInk()
    const traceCss = rgbaToCss(ink.trace)
    const borderCss = rgbaToCss(ink.border)
    const hasSpectro = frame.rows[0]?.mode === "spectrogram"

    ctx.setTransform(1, 0, 0, 1, 0, 0)
    ctx.clearRect(0, 0, width, height)
    ctx.setTransform(dprX, 0, 0, dprY, 0, 0)

    this.drawCoverage(frame, left, span > 0 ? span : 1, cssW, rowCss, 0)

    for (let index = 0; index < rows; index += 1) {
      const row = frame.rows[index]
      if (!row) {
        continue
      }
      const rowLeft =
        row.mode === "spectrogram" ? (heli.lines[index] ?? left) : left
      if (row.mode === "spectrogram") {
        ctx.save()
        ctx.beginPath()
        ctx.rect(0, index * rowCss, cssW, rowCss)
        ctx.clip()
      }
      this.drawRow(
        frame,
        row,
        index,
        rowLeft,
        span > 0 ? span : heli.lineS,
        cssW,
        index * rowCss,
        rowCss,
        traceCss,
        borderCss,
        { yMin: -half, yMax: half },
        palette,
        spectroDb
      )
      if (row.mode === "spectrogram") {
        ctx.restore()
      }
    }
    if (hasSpectro && rows >= 2) {
      ctx.fillStyle = borderCss
      const sepH = 1 / Math.max(dprY, 1)
      for (let index = 1; index < rows; index += 1) {
        const y = index * rowCss
        ctx.fillRect(0, y - sepH / 2, cssW, sepH)
      }
    }
    return true
  }

  dispose(): void {
    this.spectros.length = 0
    this.coverage = null
  }

  private drawCoverage(
    frame: Frame,
    left: number,
    span: number,
    cssW: number,
    rowCss: number,
    scrollCss: number
  ): void {
    if (!(span > 0)) {
      return
    }
    const ctx = this.ctx
    const ink = plotInk()
    if (this.coverage?.frame !== frame) {
      this.coverage = {
        frame,
        floats: coverageFloats(frame, this.coverageScratch),
      }
    }
    const floats = this.coverage.floats
    for (let i = 0; i < floats.length; i += 4) {
      const rel0 = floats[i]!
      const rel1 = floats[i + 1]!
      const kind = floats[i + 2]!
      const rowIndex = floats[i + 3]!
      const x0 = ((frame.t0 + rel0 - left) / span) * cssW
      const x1 = ((frame.t0 + rel1 - left) / span) * cssW
      if (x1 <= 0 || x0 >= cssW) {
        continue
      }
      const rx = Math.max(0, x0)
      const rw = Math.min(cssW, x1) - rx
      const ry = rowIndex * rowCss - scrollCss
      if (kind > 1.5) {
        ctx.fillStyle = rgbaToCss(ink.hatch, 0.08)
        ctx.fillRect(rx, ry, rw, rowCss)
        ctx.save()
        ctx.beginPath()
        ctx.rect(rx, ry, rw, rowCss)
        ctx.clip()
        ctx.strokeStyle = rgbaToCss(ink.hatch, 0.14)
        ctx.lineWidth = 4
        // Static stripes, as in the WebGL path.
        const pitch = 12.5
        ctx.beginPath()
        for (let sx = rx - rowCss - pitch; sx < rx + rw + pitch; sx += pitch) {
          ctx.moveTo(sx, ry + rowCss)
          ctx.lineTo(sx + rowCss, ry)
        }
        ctx.stroke()
        ctx.restore()
      } else if (kind > 0.5) {
        ctx.fillStyle = rgbaToCss(ink.failed, 0.22)
        ctx.fillRect(rx, ry, rw, rowCss)
      } else {
        ctx.fillStyle = rgbaToCss(ink.gap, 0.16)
        ctx.fillRect(rx, ry, rw, rowCss)
      }
    }
  }

  private drawRow(
    frame: Frame,
    row: Row,
    index: number,
    left: number,
    span: number,
    cssW: number,
    topCss: number,
    rowCss: number,
    traceCss: string,
    borderCss: string,
    range?: { yMin: number; yMax: number },
    palette: SpectroPalette = "inferno",
    spectroDb?: SpectroDbRange
  ): void {
    if (row.mode === "spectrogram") {
      this.drawSpectro(
        index,
        left,
        span,
        cssW,
        topCss,
        rowCss,
        palette,
        spectroDb
      )
      return
    }
    if (row.mode === "xy") {
      this.drawXy(row, cssW, topCss, rowCss, traceCss, borderCss)
      return
    }
    if (row.count === 0 || !(span > 0)) {
      return
    }
    const ctx = this.ctx
    const inset = range ? 0 : Math.min(3, rowCss * 0.1)
    const yTop = topCss + inset
    const yBottom = topCss + rowCss - inset
    const yMin = range?.yMin ?? row.yMin
    const yMax = range?.yMax ?? row.yMax
    const ySpan = Math.max(yMax - yMin, 1e-12)
    const mapY = (v: number) =>
      yBottom - ((v - yMin) / ySpan) * (yBottom - yTop)

    if (row.mode === "polyline") {
      if (row.count < 2) {
        return
      }
      const lineLeft = range ? left : snapLeft(left, span, this.canvas.width)
      ctx.strokeStyle = traceCss
      ctx.lineWidth = 1.2
      ctx.beginPath()
      let open = false
      for (let i = 0; i < row.count; i += 1) {
        const rel = row.samples[i * 2]!
        const val = row.samples[i * 2 + 1]!
        if (!Number.isFinite(rel) || !Number.isFinite(val)) {
          open = false
          continue
        }
        const x = ((frame.t0 + rel - lineLeft) / span) * cssW
        const y = mapY(val)
        if (!open) {
          ctx.moveTo(x, y)
          open = true
        } else {
          ctx.lineTo(x, y)
        }
      }
      ctx.stroke()
      return
    }

    // Columns (min/max envelope per pixel column).
    const colLeft = range ? left : snapLeft(left, span, this.canvas.width)
    const colW = (frame.dt / span) * cssW
    const drawW = Math.max(colW, 1 / Math.max(this.dpr, 1))
    const minH = Math.max(1.15 / Math.max(this.dpr, 1), 0.75)
    ctx.fillStyle = traceCss
    for (let i = 0; i < row.count; i += 1) {
      const lo = row.samples[i * 2]!
      const hi = row.samples[i * 2 + 1]!
      if (!Number.isFinite(lo) || !Number.isFinite(hi)) {
        continue
      }
      const x = (((frame.k0 + i) * frame.dt - colLeft) / span) * cssW
      if (x + drawW < 0 || x > cssW) {
        continue
      }
      const y0 = mapY(lo)
      const y1 = mapY(hi)
      const topY = Math.min(y0, y1)
      const h = Math.max(Math.abs(y1 - y0), minH)
      ctx.fillRect(x, topY - (h - Math.abs(y1 - y0)) / 2, drawW, h)
    }
  }

  private drawSpectro(
    index: number,
    left: number,
    span: number,
    cssW: number,
    topCss: number,
    rowCss: number,
    palette: SpectroPalette,
    spectroDb?: SpectroDbRange
  ): void {
    const slot = this.spectros[index]
    if (
      !slot ||
      !(slot.dt > 0) ||
      !(span > 0) ||
      slot.cols < 1 ||
      slot.bins < 1
    ) {
      return
    }
    const { dbMin, dbMax } = resolveSpectroDb(slot.dbMin, slot.dbMax, spectroDb)
    const key = `${slot.version}|${palette}|${dbMin}|${dbMax}`
    if (slot.cacheKey !== key) {
      this.rasterizeSpectro(slot, palette, dbMin, dbMax)
      slot.cacheKey = key
    }
    const origin = slot.k0 * slot.dt
    const gridW = ((slot.cols * slot.dt) / span) * cssW
    const dx =
      ((origin - snapLeft(left, span, this.canvas.width)) / span) * cssW
    // Source crop for the displayed band; bins sit half a bin above k·df.
    const { sy, sh } = spectroSourceRows(slot.bins, slot.yMin, slot.yMax)
    const ctx = this.ctx
    // Nearest cells, like the WebGL path and ObsPy's imshow: smoothing would
    // blur bins together and fade the edges of missing cells.
    ctx.imageSmoothingEnabled = false
    ctx.drawImage(slot.canvas, 0, sy, slot.cols, sh, dx, topCss, gridW, rowCss)
  }

  private rasterizeSpectro(
    slot: Spectro2dSlot,
    palette: SpectroPalette,
    dbMin: number,
    dbMax: number
  ): void {
    const { cols, bins, values, canvas } = slot
    if (canvas.width !== cols || canvas.height !== bins) {
      canvas.width = cols
      canvas.height = bins
    }
    const sctx = canvas.getContext("2d")
    if (!sctx) {
      return
    }
    const img =
      slot.image && slot.image.width === cols && slot.image.height === bins
        ? slot.image
        : sctx.createImageData(cols, bins)
    slot.image = img
    const out = img.data
    const lut = spectroPaletteLut(palette)
    const invSpan = 1 / Math.max(dbMax - dbMin, 1e-6)
    for (let c = 0; c < cols; c += 1) {
      const colOffset = c * bins
      for (let b = 0; b < bins; b += 1) {
        const v = values[colOffset + b]!
        // Bin 0 sits at the bottom of the spectrogram (`y = bins - 1`).
        const px = ((bins - 1 - b) * cols + c) * 4
        if (!Number.isFinite(v)) {
          // Transparent, as in a new image; a reused one may hold a colour here.
          out[px] = 0
          out[px + 1] = 0
          out[px + 2] = 0
          out[px + 3] = 0
          continue
        }
        const t = Math.max(0, Math.min(1, (v - dbMin) * invSpan))
        const lutIdx = Math.round(t * 255) * 4
        out[px] = lut[lutIdx]!
        out[px + 1] = lut[lutIdx + 1]!
        out[px + 2] = lut[lutIdx + 2]!
        out[px + 3] = 255
      }
    }
    sctx.putImageData(img, 0, 0)
  }

  private drawXy(
    row: Row,
    cssW: number,
    topCss: number,
    rowCss: number,
    traceCss: string,
    borderCss: string
  ): void {
    const xy = row.xy
    if (!xy || row.count < 2) {
      return
    }
    const kind = xy.kind === "particle" ? "particle" : "spectra"
    const rect = xyPlotRect(kind, cssW, rowCss)
    if (rect.width < 1 || rect.height < 1) {
      return
    }
    const scale = {
      xMin: xy.xMin,
      xMax: xy.xMax,
      yMin: xy.yMin,
      yMax: xy.yMax,
      xLog: xy.xLog,
    }
    const ctx = this.ctx
    const leftX = rect.left
    const topY = topCss + rect.top
    ctx.save()
    ctx.beginPath()
    ctx.rect(leftX, topY, rect.width, rect.height)
    ctx.clip()

    ctx.fillStyle = borderCss
    const linePx = 1 / Math.max(this.dpr, 1)
    for (const tick of xy.xTicks) {
      const fraction = xFraction(tick.v, scale)
      if (fraction === null || fraction < 0 || fraction > 1) {
        continue
      }
      const x = leftX + fraction * rect.width
      ctx.fillRect(x - linePx / 2, topY, linePx, rect.height)
    }
    for (const tick of xy.yTicks) {
      const fraction = yFraction(tick.v, scale)
      if (fraction === null || fraction < 0 || fraction > 1) {
        continue
      }
      const y = topY + (1 - fraction) * rect.height
      ctx.fillRect(leftX, y - linePx / 2, rect.width, linePx)
    }

    ctx.strokeStyle = traceCss
    ctx.lineWidth = 1.2
    ctx.beginPath()
    let open = false
    for (let i = 0; i < row.count; i += 1) {
      const xv = row.samples[i * 2]!
      const yv = row.samples[i * 2 + 1]!
      const fx = xFraction(xv, scale)
      const fy = yFraction(yv, scale)
      if (fx === null || fy === null) {
        open = false
        continue
      }
      const px = leftX + fx * rect.width
      const py = topY + (1 - fy) * rect.height
      if (!open) {
        ctx.moveTo(px, py)
        open = true
      } else {
        ctx.lineTo(px, py)
      }
    }
    ctx.stroke()
    ctx.restore()
  }
}
