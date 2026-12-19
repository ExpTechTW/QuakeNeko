import type { Frame, Row } from "@/engine/frame.ts"
import {
  WaveResources,
  columnPlacement,
  relativePlacement,
  snapLeft,
  type BufferDevice,
  type BufferHandle,
} from "./geometry.ts"
import {
  clampSpectroGrid,
  heliLineInk,
  plotInk,
  type PlotRenderer,
  type RowBand,
  type RowLayout,
} from "./renderer.ts"
import {
  COLUMN_VS,
  COVER_FS,
  COVER_VS,
  SEGMENT_VS,
  SOLID_VS,
  SPECTRO_FS,
  SPECTRO_VS,
  TRACE_FS,
  XY_SEGMENT_VS,
} from "./shaders.ts"
import {
  resolveSpectroDb,
  sanitizeSpectroForGpu,
  spectroPaletteIndex,
  type SpectroDbRange,
  type SpectroPalette,
} from "./spectro.ts"
import { xFraction, xyPlotRect, yFraction } from "./xy.ts"

declare global {
  interface Window {
    __QN_READBACK?: boolean
    __QN_GL?: WebGL2RenderingContext
  }
}

class WebGlDevice implements BufferDevice {
  private next = 1
  private buffers = new Map<number, WebGLBuffer>()

  private readonly gl: WebGL2RenderingContext

  constructor(gl: WebGL2RenderingContext) {
    this.gl = gl
  }

  createBuffer(): BufferHandle {
    const buffer = this.gl.createBuffer()
    if (!buffer) {
      throw new Error("WebGL buffer allocation failed")
    }
    const handle = { id: this.next }
    this.next += 1
    this.buffers.set(handle.id, buffer)
    return handle
  }

  deleteBuffer(buffer: BufferHandle): void {
    const glBuffer = this.buffers.get(buffer.id)
    if (glBuffer && !this.gl.isContextLost()) {
      this.gl.deleteBuffer(glBuffer)
    }
    this.buffers.delete(buffer.id)
  }

  reserve(buffer: BufferHandle, floats: number): void {
    const glBuffer = this.buffers.get(buffer.id)
    if (!glBuffer || this.gl.isContextLost()) {
      return
    }
    this.gl.bindBuffer(this.gl.ARRAY_BUFFER, glBuffer)
    this.gl.bufferData(
      this.gl.ARRAY_BUFFER,
      floats * Float32Array.BYTES_PER_ELEMENT,
      this.gl.DYNAMIC_DRAW
    )
  }

  upload(buffer: BufferHandle, data: Float32Array): void {
    const glBuffer = this.buffers.get(buffer.id)
    if (!glBuffer || this.gl.isContextLost()) {
      return
    }
    this.gl.bindBuffer(this.gl.ARRAY_BUFFER, glBuffer)
    this.gl.bufferSubData(this.gl.ARRAY_BUFFER, 0, data)
  }

  glBuffer(id: number): WebGLBuffer | null {
    return this.buffers.get(id) ?? null
  }
}

function program(
  gl: WebGL2RenderingContext,
  vertex: string,
  fragment: string
): WebGLProgram {
  const vs = shader(gl, gl.VERTEX_SHADER, vertex)
  const fs = shader(gl, gl.FRAGMENT_SHADER, fragment)
  const linked = gl.createProgram()
  if (!linked) {
    throw new Error("WebGL program allocation failed")
  }
  gl.attachShader(linked, vs)
  gl.attachShader(linked, fs)
  gl.linkProgram(linked)
  gl.deleteShader(vs)
  gl.deleteShader(fs)
  if (!gl.getProgramParameter(linked, gl.LINK_STATUS)) {
    const log = gl.getProgramInfoLog(linked) ?? "link failed"
    gl.deleteProgram(linked)
    throw new Error(log)
  }
  return linked
}

function shader(
  gl: WebGL2RenderingContext,
  type: number,
  source: string
): WebGLShader {
  const compiled = gl.createShader(type)
  if (!compiled) {
    throw new Error("WebGL shader allocation failed")
  }
  gl.shaderSource(compiled, source)
  gl.compileShader(compiled)
  if (!gl.getShaderParameter(compiled, gl.COMPILE_STATUS)) {
    const log = gl.getShaderInfoLog(compiled) ?? "compile failed"
    gl.deleteShader(compiled)
    throw new Error(log)
  }
  return compiled
}

function uniform(
  gl: WebGL2RenderingContext,
  linked: WebGLProgram,
  name: string
): WebGLUniformLocation {
  const location = gl.getUniformLocation(linked, name)
  if (!location) {
    throw new Error(`missing uniform ${name}`)
  }
  return location
}

interface SpectroSlot {
  label: string
  texture: WebGLTexture
  /** Column index and width the texture was uploaded with. */
  k0: number
  dt: number
  cols: number
  bins: number
  yMin: number
  yMax: number
  dbMin: number
  dbMax: number
  /**
   * The row samples last uploaded whole or patched in. A patched row whose
   * `patchBase` is this very array needs only its patch columns.
   */
  uploaded: Float32Array | null
}

/**
 * WebGL2 renderer shared by all rows of a viewport.
 * Uses premultiplied-safe `blendFuncSeparate`, DPR-scaled instanced quads
 * (never `gl.LINE_STRIP`), finite GPU sentinels (never `isnan()`), and
 * `MAX_TEXTURE_SIZE` clamping for consistent rendering across Windows, macOS,
 * and Linux.
 */
export class GlPlot implements PlotRenderer {
  readonly backend = "webgl2" as const
  private readonly canvas: HTMLCanvasElement
  private readonly gl: WebGL2RenderingContext
  private readonly device: WebGlDevice
  private readonly resources = new WaveResources()
  private readonly maxTextureSize: number
  private readonly columns: WebGLProgram
  private readonly segments: WebGLProgram
  private readonly xySegments: WebGLProgram
  private readonly coverage: WebGLProgram
  private readonly solid: WebGLProgram
  private readonly spectro: WebGLProgram
  private readonly spectros: (SpectroSlot | null)[] = []
  private spectroScratch: Float32Array<ArrayBuffer> = new Float32Array(0)
  private readonly quad: WebGLVertexArrayObject
  private readonly columnVao: WebGLVertexArrayObject
  private readonly segmentVao: WebGLVertexArrayObject
  private readonly coverVao: WebGLVertexArrayObject
  private cssWidth = 0
  private cssHeight = 0
  private dpr = 1
  private readonly uColumns: {
    uCol0: WebGLUniformLocation
    uColW: WebGLUniformLocation
    uYMin: WebGLUniformLocation
    uYMax: WebGLUniformLocation
    uBottom: WebGLUniformLocation
    uTop: WebGLUniformLocation
    uPixelY: WebGLUniformLocation
    uPixelX: WebGLUniformLocation
    uColor: WebGLUniformLocation
  }
  private readonly uSegments: {
    uOrigin: WebGLUniformLocation
    uScale: WebGLUniformLocation
    uYMin: WebGLUniformLocation
    uYMax: WebGLUniformLocation
    uBottom: WebGLUniformLocation
    uTop: WebGLUniformLocation
    uViewport: WebGLUniformLocation
    uHalfWidthPx: WebGLUniformLocation
    uColor: WebGLUniformLocation
  }
  private readonly uXy: {
    uXMin: WebGLUniformLocation
    uXMax: WebGLUniformLocation
    uYMin: WebGLUniformLocation
    uYMax: WebGLUniformLocation
    uXLog: WebGLUniformLocation
    uPlot: WebGLUniformLocation
    uViewport: WebGLUniformLocation
    uHalfWidthPx: WebGLUniformLocation
    uColor: WebGLUniformLocation
  }
  private readonly uCoverage: {
    uOrigin: WebGLUniformLocation
    uScale: WebGLUniformLocation
    uBand: WebGLUniformLocation
    uTop0: WebGLUniformLocation
    uDpr: WebGLUniformLocation
    uHatch: WebGLUniformLocation
    uFailed: WebGLUniformLocation
    uGap: WebGLUniformLocation
  }
  private readonly uSolid: {
    uColor: WebGLUniformLocation
    uRect: WebGLUniformLocation
  }
  private readonly uSpectro: {
    uGrid: WebGLUniformLocation
    uColAtLeft: WebGLUniformLocation
    uColPerPx: WebGLUniformLocation
    uCols: WebGLUniformLocation
    uBins: WebGLUniformLocation
    uYMin: WebGLUniformLocation
    uYMax: WebGLUniformLocation
    uDbMin: WebGLUniformLocation
    uDbMax: WebGLUniformLocation
    uPalette: WebGLUniformLocation
    uBottom: WebGLUniformLocation
    uTop: WebGLUniformLocation
  }

  constructor(canvas: HTMLCanvasElement, hardwareAcceleration = true) {
    this.canvas = canvas
    const gl = canvas.getContext("webgl2", {
      alpha: true,
      antialias: false,
      depth: false,
      stencil: false,
      premultipliedAlpha: true,
      powerPreference: hardwareAcceleration ? "high-performance" : "low-power",
      // Never use `desynchronized: true`: single-buffered front-buffer draws
      // flash/tear across rows whenever `gl.clear` + `texSubImage2D` run.
      // The screenshot harness reads the bitmap back. The default discards it.
      preserveDrawingBuffer: window.__QN_READBACK === true,
    })
    if (!gl || gl.isContextLost()) {
      throw new Error("WebGL2 is not available")
    }
    this.gl = gl
    this.maxTextureSize = Math.max(
      1,
      Number(gl.getParameter(gl.MAX_TEXTURE_SIZE)) || 4096
    )
    if (window.__QN_READBACK) {
      window.__QN_GL = gl
    }
    ;(
      canvas as HTMLCanvasElement & { __qnGl?: WebGL2RenderingContext }
    ).__qnGl = gl
    this.device = new WebGlDevice(gl)
    this.columns = program(gl, COLUMN_VS, TRACE_FS)
    this.segments = program(gl, SEGMENT_VS, TRACE_FS)
    this.xySegments = program(gl, XY_SEGMENT_VS, TRACE_FS)
    this.coverage = program(gl, COVER_VS, COVER_FS)
    this.solid = program(gl, SOLID_VS, TRACE_FS)
    this.spectro = program(gl, SPECTRO_VS, SPECTRO_FS)
    this.uColumns = {
      uCol0: uniform(gl, this.columns, "uCol0"),
      uColW: uniform(gl, this.columns, "uColW"),
      uYMin: uniform(gl, this.columns, "uYMin"),
      uYMax: uniform(gl, this.columns, "uYMax"),
      uBottom: uniform(gl, this.columns, "uBottom"),
      uTop: uniform(gl, this.columns, "uTop"),
      uPixelY: uniform(gl, this.columns, "uPixelY"),
      uPixelX: uniform(gl, this.columns, "uPixelX"),
      uColor: uniform(gl, this.columns, "uColor"),
    }
    this.uSegments = {
      uOrigin: uniform(gl, this.segments, "uOrigin"),
      uScale: uniform(gl, this.segments, "uScale"),
      uYMin: uniform(gl, this.segments, "uYMin"),
      uYMax: uniform(gl, this.segments, "uYMax"),
      uBottom: uniform(gl, this.segments, "uBottom"),
      uTop: uniform(gl, this.segments, "uTop"),
      uViewport: uniform(gl, this.segments, "uViewport"),
      uHalfWidthPx: uniform(gl, this.segments, "uHalfWidthPx"),
      uColor: uniform(gl, this.segments, "uColor"),
    }
    this.uXy = {
      uXMin: uniform(gl, this.xySegments, "uXMin"),
      uXMax: uniform(gl, this.xySegments, "uXMax"),
      uYMin: uniform(gl, this.xySegments, "uYMin"),
      uYMax: uniform(gl, this.xySegments, "uYMax"),
      uXLog: uniform(gl, this.xySegments, "uXLog"),
      uPlot: uniform(gl, this.xySegments, "uPlot"),
      uViewport: uniform(gl, this.xySegments, "uViewport"),
      uHalfWidthPx: uniform(gl, this.xySegments, "uHalfWidthPx"),
      uColor: uniform(gl, this.xySegments, "uColor"),
    }
    this.uCoverage = {
      uOrigin: uniform(gl, this.coverage, "uOrigin"),
      uScale: uniform(gl, this.coverage, "uScale"),
      uBand: uniform(gl, this.coverage, "uBand"),
      uTop0: uniform(gl, this.coverage, "uTop0"),
      uDpr: uniform(gl, this.coverage, "uDpr"),
      uHatch: uniform(gl, this.coverage, "uHatch"),
      uFailed: uniform(gl, this.coverage, "uFailed"),
      uGap: uniform(gl, this.coverage, "uGap"),
    }
    this.uSolid = {
      uColor: uniform(gl, this.solid, "uColor"),
      uRect: uniform(gl, this.solid, "uRect"),
    }
    this.uSpectro = {
      uGrid: uniform(gl, this.spectro, "uGrid"),
      uColAtLeft: uniform(gl, this.spectro, "uColAtLeft"),
      uColPerPx: uniform(gl, this.spectro, "uColPerPx"),
      uCols: uniform(gl, this.spectro, "uCols"),
      uBins: uniform(gl, this.spectro, "uBins"),
      uYMin: uniform(gl, this.spectro, "uYMin"),
      uYMax: uniform(gl, this.spectro, "uYMax"),
      uDbMin: uniform(gl, this.spectro, "uDbMin"),
      uDbMax: uniform(gl, this.spectro, "uDbMax"),
      uPalette: uniform(gl, this.spectro, "uPalette"),
      uBottom: uniform(gl, this.spectro, "uBottom"),
      uTop: uniform(gl, this.spectro, "uTop"),
    }
    const quad = gl.createVertexArray()
    const columnVao = gl.createVertexArray()
    const segmentVao = gl.createVertexArray()
    const coverVao = gl.createVertexArray()
    if (!quad || !columnVao || !segmentVao || !coverVao) {
      throw new Error("WebGL vertex array allocation failed")
    }
    this.quad = quad
    this.columnVao = columnVao
    this.segmentVao = segmentVao
    this.coverVao = coverVao
    this.bindQuad()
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
    if (this.gl.isContextLost()) {
      return
    }
    this.resources.sync(this.device, frame)
    this.syncSpectros(frame)
  }

  /**
   * Draw `frame` with the view's left edge at `left`. With `layout`, rows are
   * `layout.rowPx` tall and scrolled up by `layout.scrollPx`; rows outside the
   * canvas are skipped. Returns false when the canvas has no pixels yet.
   */
  draw(
    frame: Frame,
    left: number,
    span: number,
    layout?: RowLayout,
    palette: SpectroPalette = "inferno",
    spectroDb?: SpectroDbRange,
    channelSpectroDb?: Record<string, SpectroDbRange>
  ): boolean {
    const gl = this.gl
    const width = this.canvas.width
    const height = this.canvas.height
    if (
      gl.isContextLost() ||
      width < 1 ||
      height < 1 ||
      frame.rows.length === 0
    ) {
      return false
    }
    const pixelY = 2 / height
    // Coverage moves with the columns, from the edge snapped to a whole
    // device pixel, so a draw depends on `left` only through `livePixel`.
    const place = relativePlacement(frame.t0, snapLeft(left, span, width), span)
    const color = plotInk().trace
    const rows = frame.rows.length
    const cssH = this.cssHeight > 0 ? this.cssHeight : height
    const rowCss = layout && layout.rowPx > 0 ? layout.rowPx : cssH / rows
    const scrollCss = layout ? layout.scrollPx : 0
    const dprY = height / cssH
    const clipY = (css: number) => 1 - (css / cssH) * 2

    gl.viewport(0, 0, width, height)
    gl.disable(gl.DEPTH_TEST)
    gl.disable(gl.SCISSOR_TEST)
    gl.enable(gl.BLEND)
    // Standard Porter-Duff source-over for a premultipliedAlpha=true canvas:
    // RGB is multiplied by src alpha, while alpha accumulates cleanly without
    // squaring (`a_src + a_dst * (1 - a_src)`), matching across DirectComposition,
    // CoreAnimation, and Wayland compositors.
    gl.blendFuncSeparate(
      gl.SRC_ALPHA,
      gl.ONE_MINUS_SRC_ALPHA,
      gl.ONE,
      gl.ONE_MINUS_SRC_ALPHA
    )
    gl.clearColor(0, 0, 0, 0)
    gl.clear(gl.COLOR_BUFFER_BIT)

    // Draw coverage stripes (loading hatch / gaps / errors) across the full
    // viewport BEFORE enabling per-row scissor; otherwise the previous frame's
    // final row scissor rect clips away coverage on every row above the bottom.
    this.drawCoverage(place.origin, place.scale, {
      band: (rowCss / cssH) * 2,
      top0: clipY(-scrollCss),
    })
    gl.enable(gl.SCISSOR_TEST)
    for (let index = 0; index < rows; index += 1) {
      const topCss = index * rowCss - scrollCss
      if (topCss >= cssH || topCss + rowCss <= 0) {
        continue
      }
      const scissorTop = Math.round(topCss * dprY)
      const scissorBottom = Math.round((topCss + rowCss) * dprY)
      const y0 = Math.max(0, height - scissorBottom)
      const y1 = Math.min(height, height - scissorTop)
      if (y1 <= y0) {
        continue
      }
      gl.scissor(0, y0, width, y1 - y0)
      const row = frame.rows[index]
      this.drawRow(
        frame,
        row,
        index,
        left,
        span,
        pixelY,
        color,
        undefined,
        {
          top: clipY(topCss),
          bottom: clipY(topCss + rowCss),
          topCss,
          rowCss,
        },
        palette,
        channelSpectroDb?.[row.label] ?? spectroDb
      )
    }
    gl.disable(gl.SCISSOR_TEST)
    this.drawSeparators(rows, pixelY, (index) =>
      clipY(index * rowCss - scrollCss)
    )
    return true
  }

  /**
   * One line per row, sharing `helicorder.half` for waves, or a shared dB
   * color scale for stacked spectrograms, or one full-height XY plot.
   */
  drawHelicorder(
    frame: Frame,
    palette: SpectroPalette = "inferno",
    spectroDb?: SpectroDbRange
  ): boolean {
    const heli = frame.helicorder
    const gl = this.gl
    const width = this.canvas.width
    const height = this.canvas.height
    if (
      gl.isContextLost() ||
      !heli ||
      width < 1 ||
      height < 1 ||
      frame.rows.length === 0
    ) {
      return false
    }
    const span = frame.t1 - frame.t0
    const left = frame.t0
    const pixelY = 2 / height
    const ink = plotInk()
    const half = heli.half > 0 ? heli.half : 1
    const rows = frame.rows.length
    const hasSpectro = frame.rows[0]?.mode === "spectrogram"

    gl.viewport(0, 0, width, height)
    gl.disable(gl.DEPTH_TEST)
    gl.disable(gl.SCISSOR_TEST)
    gl.enable(gl.BLEND)
    gl.blendFuncSeparate(
      gl.SRC_ALPHA,
      gl.ONE_MINUS_SRC_ALPHA,
      gl.ONE,
      gl.ONE_MINUS_SRC_ALPHA
    )
    gl.clearColor(0, 0, 0, 0)
    gl.clear(gl.COLOR_BUFFER_BIT)

    const place = relativePlacement(frame.t0, left, span > 0 ? span : 1)
    this.drawCoverage(place.origin, place.scale, {
      band: 2 / rows,
      top0: 1,
    })
    for (let index = 0; index < rows; index += 1) {
      const row = frame.rows[index]
      if (!row) {
        continue
      }
      if (row.mode === "spectrogram") {
        const yTopPx = Math.floor((index * height) / rows)
        const yBotPx = Math.ceil(((index + 1) * height) / rows)
        const scissorY = Math.max(0, height - yBotPx)
        const scissorH = Math.max(1, yBotPx - yTopPx)
        gl.enable(gl.SCISSOR_TEST)
        gl.scissor(0, scissorY, width, scissorH)
      } else {
        gl.disable(gl.SCISSOR_TEST)
      }
      const rowLeft =
        row.mode === "spectrogram" ? (heli.lines[index] ?? left) : left
      this.drawRow(
        frame,
        row,
        index,
        rowLeft,
        span > 0 ? span : heli.lineS,
        pixelY,
        heliLineInk(ink, index),
        { yMin: -half, yMax: half },
        undefined,
        palette,
        spectroDb
      )
    }
    gl.disable(gl.SCISSOR_TEST)
    if (hasSpectro && rows >= 2) {
      this.drawSeparators(rows, pixelY, (index) => 1 - (index * 2) / rows)
    }
    return true
  }

  dispose(): void {
    this.resources.dispose(this.device)
    const gl = this.gl
    if (gl.isContextLost()) {
      this.spectros.length = 0
      return
    }
    for (let index = 0; index < this.spectros.length; index += 1) {
      this.dropSpectro(index)
    }
    gl.deleteProgram(this.spectro)
    gl.deleteProgram(this.columns)
    gl.deleteProgram(this.segments)
    gl.deleteProgram(this.xySegments)
    gl.deleteProgram(this.coverage)
    gl.deleteProgram(this.solid)
    gl.deleteVertexArray(this.quad)
    gl.deleteVertexArray(this.columnVao)
    gl.deleteVertexArray(this.segmentVao)
    gl.deleteVertexArray(this.coverVao)
  }

  private bindQuad(): void {
    const gl = this.gl
    const buffer = this.device.createBuffer()
    const corners = new Float32Array([0, 0, 1, 0, 0, 1, 1, 1])
    this.device.reserve(buffer, corners.length)
    this.device.upload(buffer, corners)
    const glBuffer = this.device.glBuffer(buffer.id)
    for (const vao of [
      this.quad,
      this.columnVao,
      this.segmentVao,
      this.coverVao,
    ]) {
      gl.bindVertexArray(vao)
      gl.bindBuffer(gl.ARRAY_BUFFER, glBuffer)
      gl.enableVertexAttribArray(0)
      gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0)
      gl.vertexAttribDivisor(0, 0)
    }
    gl.bindVertexArray(null)
  }

  private dropSpectro(index: number): void {
    const slot = this.spectros[index]
    if (!slot) {
      return
    }
    if (!this.gl.isContextLost()) {
      this.gl.deleteTexture(slot.texture)
    }
    this.spectros[index] = null
  }

  /** Uploads a payload, or keeps the previous texture when the frame withholds it. */
  private syncSpectros(frame: Frame): void {
    if (!frame.helicorder) {
      // Match existing GPU textures by channel label so reordering rows never
      // discards live textures when a follow-up frame withholds payloads.
      const byLabel = new Map<string, SpectroSlot>()
      for (const slot of this.spectros) {
        if (!slot) {
          continue
        }
        const prev = byLabel.get(slot.label)
        if (prev && !this.gl.isContextLost()) {
          this.gl.deleteTexture(prev.texture)
        }
        byLabel.set(slot.label, slot)
      }
      const next: (SpectroSlot | null)[] = Array.from(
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
      if (!this.gl.isContextLost()) {
        for (const unused of byLabel.values()) {
          this.gl.deleteTexture(unused.texture)
        }
      }
      this.spectros.length = 0
      this.spectros.push(...next)
    } else {
      while (this.spectros.length > frame.rows.length) {
        const index = this.spectros.length - 1
        this.dropSpectro(index)
        this.spectros.pop()
      }
    }
    for (let index = 0; index < frame.rows.length; index += 1) {
      const row = frame.rows[index]
      if (!row || row.mode !== "spectrogram") {
        this.dropSpectro(index)
        continue
      }
      if (this.spectros[index] && this.spectros[index]?.label !== row.label) {
        this.dropSpectro(index)
      }
      const grid = row.grid
      if (!grid) {
        continue
      }
      const slot = this.spectros[index]
      if (slot && grid.cols > 0 && grid.bins > 0 && grid.fMax > 0) {
        const nyq = grid.fNyq > 0 ? grid.fNyq : grid.fMax
        slot.yMin = nyq > 0 ? Math.min(1, Math.max(0, grid.fMin / nyq)) : 0
        slot.yMax =
          nyq > 0 ? Math.min(1, Math.max(slot.yMin, grid.fMax / nyq)) : 1
        if (Number.isFinite(grid.dbMin) && Number.isFinite(grid.dbMax)) {
          slot.dbMin = grid.dbMin
          slot.dbMax = grid.dbMax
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
      if (this.patchSpectro(index, row.label, row.samples, grid)) {
        continue
      }
      this.uploadSpectro(index, row.label, row.samples.subarray(0, count), grid)
      const uploaded = this.spectros[index]
      if (uploaded) {
        uploaded.uploaded = row.samples
      }
    }
  }

  /**
   * Uploads only a patched row's patch columns, when this texture holds
   * exactly the grid the patch was written over (`grid.patchBase`) at full
   * size. The texels are the ones a whole upload of `samples` would give.
   */
  private patchSpectro(
    index: number,
    label: string,
    samples: Float32Array,
    grid: NonNullable<Row["grid"]>
  ): boolean {
    const slot = this.spectros[index]
    const { patchK0, patchCols, patchBase } = grid
    if (
      !slot ||
      patchK0 === undefined ||
      patchCols === undefined ||
      !patchBase ||
      slot.uploaded !== patchBase ||
      slot.label !== label ||
      slot.k0 !== grid.k0 ||
      slot.dt !== grid.dt ||
      slot.cols !== grid.cols ||
      slot.bins !== grid.bins ||
      grid.cols > this.maxTextureSize ||
      grid.bins > this.maxTextureSize
    ) {
      return false
    }
    const first = patchK0 - grid.k0
    if (
      !Number.isInteger(first) ||
      first < 0 ||
      patchCols < 1 ||
      first + patchCols > grid.cols
    ) {
      return false
    }
    const gl = this.gl
    const sanitized = sanitizeSpectroForGpu(
      samples.subarray(first * grid.bins, (first + patchCols) * grid.bins),
      this.spectroScratch
    )
    this.spectroScratch = sanitized.scratch
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4)
    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false)
    gl.bindTexture(gl.TEXTURE_2D, slot.texture)
    gl.texSubImage2D(
      gl.TEXTURE_2D,
      0,
      0,
      first,
      grid.bins,
      patchCols,
      gl.RED,
      gl.FLOAT,
      sanitized.upload
    )
    gl.bindTexture(gl.TEXTURE_2D, null)
    const nyq = grid.fNyq > 0 ? grid.fNyq : grid.fMax
    slot.yMin = nyq > 0 ? Math.min(1, Math.max(0, grid.fMin / nyq)) : 0
    slot.yMax = nyq > 0 ? Math.min(1, Math.max(slot.yMin, grid.fMax / nyq)) : 1
    slot.dbMin = grid.dbMin
    slot.dbMax = grid.dbMax
    slot.uploaded = samples
    return true
  }

  private uploadSpectro(
    index: number,
    label: string,
    samples: Float32Array,
    grid: NonNullable<Row["grid"]>
  ): void {
    const gl = this.gl
    const existing = this.spectros[index] ?? null
    const clamped = clampSpectroGrid(
      samples,
      grid.cols,
      grid.bins,
      grid.k0,
      grid.dt,
      this.maxTextureSize
    )
    const sanitized = sanitizeSpectroForGpu(
      clamped.samples,
      this.spectroScratch
    )
    this.spectroScratch = sanitized.scratch
    const gpuSamples = sanitized.upload
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4)
    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false)
    if (
      existing &&
      existing.label === label &&
      existing.cols === clamped.cols &&
      existing.bins === clamped.bins
    ) {
      gl.bindTexture(gl.TEXTURE_2D, existing.texture)
      gl.texSubImage2D(
        gl.TEXTURE_2D,
        0,
        0,
        0,
        clamped.bins,
        clamped.cols,
        gl.RED,
        gl.FLOAT,
        gpuSamples
      )
      gl.bindTexture(gl.TEXTURE_2D, null)
      existing.k0 = clamped.k0
      existing.dt = clamped.dt
      const nyq = grid.fNyq > 0 ? grid.fNyq : grid.fMax
      existing.yMin = nyq > 0 ? Math.min(1, Math.max(0, grid.fMin / nyq)) : 0
      existing.yMax =
        nyq > 0 ? Math.min(1, Math.max(existing.yMin, grid.fMax / nyq)) : 1
      existing.dbMin = grid.dbMin
      existing.dbMax = grid.dbMax
      return
    }
    if (existing) {
      gl.deleteTexture(existing.texture)
    }
    const texture = gl.createTexture()
    if (!texture) {
      this.spectros[index] = null
      return
    }
    gl.bindTexture(gl.TEXTURE_2D, texture)
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST)
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST)
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE)
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE)
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_BASE_LEVEL, 0)
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAX_LEVEL, 0)
    gl.texImage2D(
      gl.TEXTURE_2D,
      0,
      gl.R32F,
      clamped.bins,
      clamped.cols,
      0,
      gl.RED,
      gl.FLOAT,
      gpuSamples
    )
    gl.bindTexture(gl.TEXTURE_2D, null)
    const nyq = grid.fNyq > 0 ? grid.fNyq : grid.fMax
    const yMin = nyq > 0 ? Math.min(1, Math.max(0, grid.fMin / nyq)) : 0
    const yMax = nyq > 0 ? Math.min(1, Math.max(yMin, grid.fMax / nyq)) : 1
    this.spectros[index] = {
      label,
      texture,
      k0: clamped.k0,
      dt: clamped.dt,
      cols: clamped.cols,
      bins: clamped.bins,
      yMin,
      yMax,
      dbMin: grid.dbMin,
      dbMax: grid.dbMax,
      uploaded: null,
    }
  }

  private drawSpectro(
    index: number,
    left: number,
    span: number,
    place: RowBand,
    palette: SpectroPalette,
    spectroDb?: SpectroDbRange
  ): void {
    const slot = this.spectros[index]
    const width = this.canvas.width
    if (!slot || !(slot.dt > 0) || !(span > 0) || width < 1) {
      return
    }
    const { dbMin, dbMax } = resolveSpectroDb(slot.dbMin, slot.dbMax, spectroDb)
    const gl = this.gl
    const top = place.top
    const bottom = place.bottom
    const origin = slot.k0 * slot.dt
    gl.bindVertexArray(this.quad)
    gl.useProgram(this.spectro)
    gl.activeTexture(gl.TEXTURE0)
    gl.bindTexture(gl.TEXTURE_2D, slot.texture)
    gl.uniform1i(this.uSpectro.uGrid, 0)
    // Snapped like the waveform columns, so both scroll in step.
    const colLeft = snapLeft(left, span, width)
    gl.uniform1f(this.uSpectro.uColAtLeft, (colLeft - origin) / slot.dt - 0.5)
    gl.uniform1f(this.uSpectro.uColPerPx, span / slot.dt / width)
    gl.uniform1f(this.uSpectro.uCols, slot.cols)
    gl.uniform1f(this.uSpectro.uBins, slot.bins)
    gl.uniform1f(this.uSpectro.uYMin, slot.yMin)
    gl.uniform1f(this.uSpectro.uYMax, slot.yMax)
    gl.uniform1f(this.uSpectro.uDbMin, dbMin)
    gl.uniform1f(this.uSpectro.uDbMax, dbMax)
    gl.uniform1i(this.uSpectro.uPalette, spectroPaletteIndex(palette))
    gl.uniform1f(this.uSpectro.uBottom, bottom)
    gl.uniform1f(this.uSpectro.uTop, top)
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4)
    gl.bindTexture(gl.TEXTURE_2D, null)
    gl.enable(gl.SCISSOR_TEST)
  }

  /** Instanced screen-space segments in the row's own axes (no `LINE_STRIP`). */
  private drawXy(
    row: Row,
    index: number,
    color: number[],
    place: RowBand
  ): void {
    const xy = row.xy
    if (!xy || row.count < 2) {
      return
    }
    const handle = this.resources.rowBuffer(index)
    const gl = this.gl
    const buffer = handle ? this.device.glBuffer(handle.id) : null
    if (!buffer) {
      return
    }
    const cssW = this.cssWidth
    const cssH = this.cssHeight
    if (cssW < 1 || cssH < 1) {
      return
    }
    const rowH = place.rowCss
    const kind = xy.kind === "particle" ? "particle" : "spectra"
    const rect = xyPlotRect(kind, cssW, rowH)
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
    const dprX = this.canvas.width / cssW
    const dprY = this.canvas.height / cssH
    const rowTop = place.topCss
    const sx = Math.round(rect.left * dprX)
    const top = Math.max(0, Math.round((rowTop + rect.top) * dprY))
    const bottom = Math.min(
      this.canvas.height,
      Math.round((rowTop + rect.top + rect.height) * dprY)
    )
    if (bottom <= top) {
      return
    }
    const sw = Math.max(0, Math.round(rect.width * dprX))
    gl.scissor(sx, this.canvas.height - bottom, sw, bottom - top)

    const x0 = (rect.left / cssW) * 2 - 1
    const x1 = ((rect.left + rect.width) / cssW) * 2 - 1
    const yTop = 1 - ((rowTop + rect.top) / cssH) * 2
    const yBottom = 1 - ((rowTop + rect.top + rect.height) / cssH) * 2
    const grid = plotInk().border
    const pixelX = 2 / Math.max(this.canvas.width, 1)
    const pixelY = 2 / Math.max(this.canvas.height, 1)
    gl.bindVertexArray(this.quad)
    gl.useProgram(this.solid)
    gl.uniform4f(this.uSolid.uColor, grid[0], grid[1], grid[2], grid[3])
    for (const tick of xy.xTicks) {
      const fraction = xFraction(tick.v, scale)
      if (fraction === null || fraction < 0 || fraction > 1) {
        continue
      }
      const x = x0 + fraction * (x1 - x0)
      gl.uniform4f(
        this.uSolid.uRect,
        x - pixelX / 2,
        x + pixelX / 2,
        yBottom,
        yTop
      )
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4)
    }
    for (const tick of xy.yTicks) {
      const fraction = yFraction(tick.v, scale)
      if (fraction === null || fraction < 0 || fraction > 1) {
        continue
      }
      const y = yBottom + fraction * (yTop - yBottom)
      gl.uniform4f(this.uSolid.uRect, x0, x1, y - pixelY / 2, y + pixelY / 2)
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4)
    }

    this.bindSegmentPairs(buffer)
    gl.useProgram(this.xySegments)
    gl.uniform1f(this.uXy.uXMin, xy.xMin)
    gl.uniform1f(this.uXy.uXMax, xy.xMax)
    gl.uniform1f(this.uXy.uYMin, xy.yMin)
    gl.uniform1f(this.uXy.uYMax, xy.yMax)
    gl.uniform1f(this.uXy.uXLog, xy.xLog ? 1 : 0)
    gl.uniform4f(this.uXy.uPlot, x0, x1, yBottom, yTop)
    gl.uniform2f(this.uXy.uViewport, this.canvas.width, this.canvas.height)
    gl.uniform1f(this.uXy.uHalfWidthPx, this.segmentHalfWidthPx())
    gl.uniform4f(this.uXy.uColor, color[0], color[1], color[2], color[3])
    gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, row.count - 1)
  }

  private drawCoverage(
    origin: number,
    scale: number,
    rows: { band: number; top0: number }
  ): void {
    const handle = this.resources.coverageBuffer()
    if (!handle) {
      return
    }
    const gl = this.gl
    const buffer = this.device.glBuffer(handle.id)
    if (!buffer) {
      return
    }
    const instances = this.resources.coverageCount()
    if (instances === 0) {
      return
    }
    gl.bindVertexArray(this.coverVao)
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer)
    gl.enableVertexAttribArray(1)
    gl.vertexAttribPointer(1, 4, gl.FLOAT, false, 0, 0)
    gl.vertexAttribDivisor(1, 1)
    gl.useProgram(this.coverage)
    gl.uniform1f(this.uCoverage.uOrigin, origin)
    gl.uniform1f(this.uCoverage.uScale, scale)
    gl.uniform1f(this.uCoverage.uBand, rows.band)
    gl.uniform1f(this.uCoverage.uTop0, rows.top0)
    gl.uniform1f(this.uCoverage.uDpr, Math.max(1, this.dpr))
    const ink = plotInk()
    gl.uniform3f(
      this.uCoverage.uHatch,
      ink.hatch[0],
      ink.hatch[1],
      ink.hatch[2]
    )
    gl.uniform3f(
      this.uCoverage.uFailed,
      ink.failed[0],
      ink.failed[1],
      ink.failed[2]
    )
    gl.uniform3f(this.uCoverage.uGap, ink.gap[0], ink.gap[1], ink.gap[2])
    gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, instances)
  }

  private drawRow(
    frame: Frame,
    row: Row,
    index: number,
    left: number,
    span: number,
    pixelY: number,
    color: number[],
    range?: { yMin: number; yMax: number },
    placed?: RowBand,
    palette: SpectroPalette = "inferno",
    spectroDb?: SpectroDbRange
  ): void {
    const rows = frame.rows.length
    const band = 2 / rows
    const cssH = this.cssHeight > 0 ? this.cssHeight : this.canvas.height
    const slot: RowBand = placed ?? {
      top: 1 - index * band,
      bottom: 1 - (index + 1) * band,
      topCss: (index * cssH) / rows,
      rowCss: cssH / rows,
    }
    if (row.mode === "spectrogram") {
      this.drawSpectro(index, left, span, slot, palette, spectroDb)
      return
    }
    if (row.mode === "xy") {
      this.drawXy(row, index, color, slot)
      return
    }
    const handle = this.resources.rowBuffer(index)
    if (!handle || row.count === 0) {
      return
    }
    const gl = this.gl
    const buffer = this.device.glBuffer(handle.id)
    if (!buffer) {
      return
    }
    // A small margin keeps a peak at the row's limit from being cut by the
    // scissor and from touching the separator. Helicorder lines may overlap.
    const inset = range
      ? 0
      : Math.min(3 * pixelY, (slot.top - slot.bottom) * 0.1)
    const top = slot.top - inset
    const bottom = slot.bottom + inset
    const yMin = range?.yMin ?? row.yMin
    const yMax = range?.yMax ?? row.yMax
    if (row.mode === "polyline") {
      if (row.count < 2) {
        return
      }
      // Snapped like the columns (helicorder lines stay put and are not).
      const lineLeft = range ? left : snapLeft(left, span, this.canvas.width)
      const place = relativePlacement(frame.t0, lineLeft, span)
      this.bindSegmentPairs(buffer)
      gl.useProgram(this.segments)
      gl.uniform1f(this.uSegments.uOrigin, place.origin)
      gl.uniform1f(this.uSegments.uScale, place.scale)
      gl.uniform1f(this.uSegments.uYMin, yMin)
      gl.uniform1f(this.uSegments.uYMax, yMax)
      gl.uniform1f(this.uSegments.uBottom, bottom)
      gl.uniform1f(this.uSegments.uTop, top)
      gl.uniform2f(
        this.uSegments.uViewport,
        this.canvas.width,
        this.canvas.height
      )
      gl.uniform1f(this.uSegments.uHalfWidthPx, this.segmentHalfWidthPx())
      gl.uniform4f(
        this.uSegments.uColor,
        color[0],
        color[1],
        color[2],
        color[3]
      )
      gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, row.count - 1)
      return
    }
    // Snap column scrolling to integer device pixels so every column keeps a
    // constant subpixel phase and translates rigidly without moiré shimmering.
    const colLeft = range ? left : snapLeft(left, span, this.canvas.width)
    const place = columnPlacement(frame.k0, frame.dt, colLeft, span)
    gl.bindVertexArray(this.columnVao)
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer)
    gl.enableVertexAttribArray(1)
    gl.vertexAttribPointer(1, 2, gl.FLOAT, false, 0, 0)
    gl.vertexAttribDivisor(1, 1)
    gl.useProgram(this.columns)
    gl.uniform1f(this.uColumns.uCol0, place.col0)
    gl.uniform1f(this.uColumns.uColW, place.colW)
    gl.uniform1f(this.uColumns.uYMin, yMin)
    gl.uniform1f(this.uColumns.uYMax, yMax)
    gl.uniform1f(this.uColumns.uBottom, bottom)
    gl.uniform1f(this.uColumns.uTop, top)
    gl.uniform1f(this.uColumns.uPixelY, pixelY)
    gl.uniform1f(this.uColumns.uPixelX, 2 / Math.max(this.canvas.width, 1))
    gl.uniform4f(this.uColumns.uColor, color[0], color[1], color[2], color[3])
    gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, row.count)
  }

  /**
   * Binds `[x0, y0, x1, y1, ...]` as consecutive instanced segment pairs
   * `(p[i], p[i+1])` with zero buffer copies (`stride = 8`, offsets `0` & `8`).
   */
  private bindSegmentPairs(buffer: WebGLBuffer): void {
    const gl = this.gl
    gl.bindVertexArray(this.segmentVao)
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer)
    gl.enableVertexAttribArray(1)
    gl.vertexAttribPointer(1, 2, gl.FLOAT, false, 8, 0)
    gl.vertexAttribDivisor(1, 1)
    gl.enableVertexAttribArray(2)
    gl.vertexAttribPointer(2, 2, gl.FLOAT, false, 8, 8)
    gl.vertexAttribDivisor(2, 1)
  }

  private segmentHalfWidthPx(): number {
    // 1.2 CSS px total width (~0.6 CSS px half-width), consistent across 1x..2x DPI.
    return Math.max(0.6, 0.6 * this.dpr)
  }

  private drawSeparators(
    rows: number,
    pixelY: number,
    rowTop: (index: number) => number
  ): void {
    if (rows < 2) {
      return
    }
    const gl = this.gl
    const color = plotInk().border
    gl.bindVertexArray(this.quad)
    gl.useProgram(this.solid)
    gl.uniform4f(this.uSolid.uColor, color[0], color[1], color[2], color[3])
    const half = pixelY / 2
    for (let index = 1; index < rows; index += 1) {
      const y = rowTop(index)
      if (y > 1 + pixelY || y < -1 - pixelY) {
        continue
      }
      gl.uniform4f(this.uSolid.uRect, -1, 1, y - half, y + half)
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4)
    }
  }
}
