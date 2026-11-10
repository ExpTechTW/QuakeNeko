import type { Frame, Row } from "@/engine/frame.ts"
import { xFraction, xyPlotRect, yFraction } from "./xy.ts"

declare global {
  interface Window {
    __QN_READBACK?: boolean
    __QN_GL?: WebGL2RenderingContext
  }
}
import {
  WaveResources,
  columnPlacement,
  coverageInstances,
  relativePlacement,
  type BufferDevice,
  type BufferHandle,
} from "./geometry.ts"

const COLUMN_VS = `#version 300 es
layout(location = 0) in vec2 aCorner;
layout(location = 1) in vec2 aLoHi;
uniform float uCol0;
uniform float uColW;
uniform float uYMin;
uniform float uYMax;
uniform float uBottom;
uniform float uTop;
uniform float uPixelY;
uniform float uPixelX;
uniform float uSkipNaN;
void main() {
  if (uSkipNaN > 0.5 && (isnan(aLoHi.x) || isnan(aLoHi.y))) {
    gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
    return;
  }
  // At least one device pixel wide: a narrower quad can miss every pixel centre.
  float width = max(uColW, uPixelX);
  float x = uCol0 + (float(gl_InstanceID) + 0.5) * uColW + (aCorner.x - 0.5) * width;
  float span = max(uYMax - uYMin, 1e-12);
  float y0 = mix(uBottom, uTop, (aLoHi.x - uYMin) / span);
  float y1 = mix(uBottom, uTop, (aLoHi.y - uYMin) / span);
  float full = max(abs(y1 - y0), uPixelY);
  float y = (y0 + y1) * 0.5 + (aCorner.y - 0.5) * full;
  gl_Position = vec4(x, y, 0.0, 1.0);
}`

const TRACE_FS = `#version 300 es
precision highp float;
uniform vec4 uColor;
out vec4 fragColor;
void main() { fragColor = uColor; }`

const SPECTRO_VS = `#version 300 es
layout(location = 0) in vec2 aCorner;
uniform float uBottom;
uniform float uTop;
out float vY;
void main() {
  vY = aCorner.y;
  gl_Position = vec4(aCorner.x * 2.0 - 1.0, mix(uBottom, uTop, aCorner.y), 0.0, 1.0);
}`

// Matt Zucker's 6th-degree fit of matplotlib's inferno. No lookup texture.
const SPECTRO_FS = `#version 300 es
precision highp float;
uniform sampler2D uGrid;
uniform float uColAtLeft;
uniform float uColPerPx;
uniform float uCols;
uniform float uBins;
uniform float uDbMin;
uniform float uDbMax;
in float vY;
out vec4 fragColor;

vec3 inferno(float t) {
  t = clamp(t, 0.0, 1.0);
  const vec3 c0 = vec3(0.0002189403691192265, 0.001651004631001012, -0.01948089843709184);
  const vec3 c1 = vec3(0.1065134194856116, 0.5639564367884091, 3.932712388889277);
  const vec3 c2 = vec3(11.60249308247187, -3.972853965665698, -15.9423941062914);
  const vec3 c3 = vec3(-41.70399613139459, 17.43639888205313, 44.35414519872813);
  const vec3 c4 = vec3(77.162935699427, -33.40235894210092, -81.80730925738993);
  const vec3 c5 = vec3(-71.31942824499214, 32.62606426397723, 73.20951985803202);
  const vec3 c6 = vec3(25.13112622477341, -12.24266895238567, -23.07032500287172);
  return clamp(c0 + t * (c1 + t * (c2 + t * (c3 + t * (c4 + t * (c5 + t * c6))))), 0.0, 1.0);
}

void take(int col, int bin, float weight, inout float acc, inout float weightSum) {
  if (weight <= 0.0 || col < 0 || bin < 0 || col >= int(uCols) || bin >= int(uBins)) {
    return;
  }
  float value = texelFetch(uGrid, ivec2(bin, col), 0).r;
  if (isnan(value)) {
    return;
  }
  acc += value * weight;
  weightSum += weight;
}

void main() {
  float colF = uColAtLeft + gl_FragCoord.x * uColPerPx;
  float binF = vY * uBins - 0.5;
  int x0 = int(floor(colF));
  int y0 = int(floor(binF));
  float tx = colF - float(x0);
  float ty = binF - float(y0);
  float acc = 0.0;
  float weightSum = 0.0;
  take(x0, y0, (1.0 - tx) * (1.0 - ty), acc, weightSum);
  take(x0 + 1, y0, tx * (1.0 - ty), acc, weightSum);
  take(x0, y0 + 1, (1.0 - tx) * ty, acc, weightSum);
  take(x0 + 1, y0 + 1, tx * ty, acc, weightSum);
  if (weightSum <= 0.0) {
    fragColor = vec4(0.0);
    return;
  }
  float span = max(uDbMax - uDbMin, 1e-6);
  float t = clamp((acc / weightSum - uDbMin) / span, 0.0, 1.0);
  fragColor = vec4(inferno(t), 1.0);
}`

const LINE_VS = `#version 300 es
layout(location = 0) in vec2 aSample;
uniform float uOrigin;
uniform float uScale;
uniform float uYMin;
uniform float uYMax;
uniform float uBottom;
uniform float uTop;
void main() {
  float x = uOrigin + aSample.x * uScale;
  float span = max(uYMax - uYMin, 1e-12);
  float y = mix(uBottom, uTop, (aSample.y - uYMin) / span);
  gl_Position = vec4(x, y, 0.0, 1.0);
}`

// Spectra and particle motion. x is log10 when uXLog is set. No time offset.
const XY_VS = `#version 300 es
layout(location = 0) in vec2 aSample;
uniform float uXMin;
uniform float uXMax;
uniform float uYMin;
uniform float uYMax;
uniform float uXLog;
uniform vec4 uPlot;
void main() {
  float xv = aSample.x;
  float x0 = uXMin;
  float x1 = uXMax;
  if (uXLog > 0.5) {
    if (xv <= 0.0 || x0 <= 0.0 || x1 <= x0) {
      gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
      return;
    }
    xv = log(xv) / log(10.0);
    x0 = log(x0) / log(10.0);
    x1 = log(x1) / log(10.0);
  }
  float xSpan = x1 - x0;
  float ySpan = uYMax - uYMin;
  if (!(abs(xSpan) > 1e-20) || !(abs(ySpan) > 1e-20) || isnan(xv) || isnan(aSample.y)) {
    gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
    return;
  }
  float fx = (xv - x0) / xSpan;
  float fy = (aSample.y - uYMin) / ySpan;
  gl_Position = vec4(mix(uPlot.x, uPlot.y, fx), mix(uPlot.z, uPlot.w, fy), 0.0, 1.0);
}`

const COVER_VS = `#version 300 es
layout(location = 0) in vec2 aCorner;
layout(location = 1) in vec4 aSpan;
uniform float uOrigin;
uniform float uScale;
uniform float uRows;
flat out float vKind;
void main() {
  float rel = mix(aSpan.x, aSpan.y, aCorner.x);
  float x = uOrigin + rel * uScale;
  float band = 2.0 / max(uRows, 1.0);
  float top = 1.0 - aSpan.w * band;
  float y = mix(top - band, top, aCorner.y);
  vKind = aSpan.z;
  gl_Position = vec4(x, y, 0.0, 1.0);
}`

const COVER_FS = `#version 300 es
precision highp float;
flat in float vKind;
uniform float uPhase;
out vec4 fragColor;
void main() {
  if (vKind > 1.5) {
    float stripe = fract((gl_FragCoord.x + gl_FragCoord.y) * 0.08 + uPhase);
    float on = step(0.55, stripe);
    fragColor = vec4(0.45, 0.50, 0.62, 0.05 + on * 0.10);
  } else if (vKind > 0.5) {
    fragColor = vec4(0.75, 0.22, 0.18, 0.22);
  } else {
    fragColor = vec4(0.45, 0.45, 0.48, 0.16);
  }
}`

const SOLID_VS = `#version 300 es
layout(location = 0) in vec2 aCorner;
uniform vec4 uRect;
void main() {
  gl_Position = vec4(mix(uRect.x, uRect.y, aCorner.x), mix(uRect.z, uRect.w, aCorner.y), 0.0, 1.0);
}`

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
    if (glBuffer) {
      this.gl.deleteBuffer(glBuffer)
    }
    this.buffers.delete(buffer.id)
  }

  upload(buffer: BufferHandle, data: Float32Array): void {
    const glBuffer = this.buffers.get(buffer.id)
    if (!glBuffer) {
      return
    }
    this.gl.bindBuffer(this.gl.ARRAY_BUFFER, glBuffer)
    this.gl.bufferData(this.gl.ARRAY_BUFFER, data, this.gl.DYNAMIC_DRAW)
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
  texture: WebGLTexture
  /** Column index and width the texture was uploaded with. */
  k0: number
  dt: number
  cols: number
  bins: number
  dbMin: number
  dbMax: number
}

/** One WebGL2 context for every row of a viewport. */
export class GlPlot {
  private readonly canvas: HTMLCanvasElement
  private readonly gl: WebGL2RenderingContext
  private readonly device: WebGlDevice
  private readonly resources = new WaveResources()
  private readonly columns: WebGLProgram
  private readonly lines: WebGLProgram
  private readonly xyLines: WebGLProgram
  private readonly coverage: WebGLProgram
  private readonly solid: WebGLProgram
  private readonly spectro: WebGLProgram
  private readonly spectros: (SpectroSlot | null)[] = []
  private readonly quad: WebGLVertexArrayObject
  private readonly columnVao: WebGLVertexArrayObject
  private readonly lineVao: WebGLVertexArrayObject
  private readonly coverVao: WebGLVertexArrayObject

  constructor(canvas: HTMLCanvasElement) {
    this.canvas = canvas
    const gl = canvas.getContext("webgl2", {
      alpha: true,
      antialias: false,
      depth: false,
      stencil: false,
      premultipliedAlpha: true,
      // The screenshot harness reads the bitmap back. The default discards it.
      preserveDrawingBuffer: window.__QN_READBACK === true,
    })
    if (!gl) {
      throw new Error("WebGL2 is not available")
    }
    this.gl = gl
    if (window.__QN_READBACK) {
      window.__QN_GL = gl
    }
    ;(canvas as HTMLCanvasElement & { __qnGl?: WebGL2RenderingContext }).__qnGl =
      gl
    this.device = new WebGlDevice(gl)
    this.columns = program(gl, COLUMN_VS, TRACE_FS)
    this.lines = program(gl, LINE_VS, TRACE_FS)
    this.xyLines = program(gl, XY_VS, TRACE_FS)
    this.coverage = program(gl, COVER_VS, COVER_FS)
    this.solid = program(gl, SOLID_VS, TRACE_FS)
    this.spectro = program(gl, SPECTRO_VS, SPECTRO_FS)
    const quad = gl.createVertexArray()
    const columnVao = gl.createVertexArray()
    const lineVao = gl.createVertexArray()
    const coverVao = gl.createVertexArray()
    if (!quad || !columnVao || !lineVao || !coverVao) {
      throw new Error("WebGL vertex array allocation failed")
    }
    this.quad = quad
    this.columnVao = columnVao
    this.lineVao = lineVao
    this.coverVao = coverVao
    this.bindQuad()
  }

  resize(): number {
    const dpr = window.devicePixelRatio || 1
    const width = Math.round(this.canvas.clientWidth * dpr)
    const height = Math.round(this.canvas.clientHeight * dpr)
    if (width > 0 && height > 0) {
      if (this.canvas.width !== width || this.canvas.height !== height) {
        this.canvas.width = width
        this.canvas.height = height
      }
    }
    return width
  }

  sync(frame: Frame): void {
    this.resources.sync(this.device, frame)
    this.syncSpectros(frame)
  }

  /** Draw `frame` with the view's left edge at `left`. Returns false when the canvas has no pixels yet. */
  draw(frame: Frame, left: number, span: number, phaseMs: number): boolean {
    const gl = this.gl
    const width = this.canvas.width
    const height = this.canvas.height
    if (width < 1 || height < 1 || frame.rows.length === 0) {
      return false
    }
    const pixelY = 2 / height
    const place = relativePlacement(frame.t0, left, span)
    const color = plotInk().trace

    gl.viewport(0, 0, width, height)
    gl.disable(gl.DEPTH_TEST)
    gl.enable(gl.BLEND)
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA)
    gl.clearColor(0, 0, 0, 0)
    gl.clear(gl.COLOR_BUFFER_BIT)
    gl.enable(gl.SCISSOR_TEST)

    this.drawCoverage(frame, place.origin, place.scale, phaseMs / 1000)
    for (let index = 0; index < frame.rows.length; index += 1) {
      const rowHeight = Math.max(1, Math.floor(height / frame.rows.length))
      const scissorY = height - (index + 1) * rowHeight
      gl.scissor(0, Math.max(0, scissorY), width, rowHeight)
      this.drawRow(
        frame,
        frame.rows[index],
        index,
        left,
        span,
        pixelY,
        color
      )
    }
    gl.disable(gl.SCISSOR_TEST)
    this.drawSeparators(frame.rows.length, pixelY)
    return true
  }

  /**
   * One line per row, sharing `helicorder.half`. Traces may cross into
   * neighbouring lines, so this path does not scissor.
   */
  drawHelicorder(frame: Frame, phaseMs: number): boolean {
    const heli = frame.helicorder
    const gl = this.gl
    const width = this.canvas.width
    const height = this.canvas.height
    if (!heli || width < 1 || height < 1 || frame.rows.length === 0) {
      return false
    }
    const span = frame.t1 - frame.t0
    const left = frame.t0
    const pixelY = 2 / height
    const color = plotInk().trace
    const half = heli.half > 0 ? heli.half : 1

    gl.viewport(0, 0, width, height)
    gl.disable(gl.DEPTH_TEST)
    gl.disable(gl.SCISSOR_TEST)
    gl.enable(gl.BLEND)
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA)
    gl.clearColor(0, 0, 0, 0)
    gl.clear(gl.COLOR_BUFFER_BIT)

    const place = relativePlacement(frame.t0, left, span > 0 ? span : 1)
    this.drawCoverage(frame, place.origin, place.scale, phaseMs / 1000)
    for (let index = 0; index < frame.rows.length; index += 1) {
      const row = frame.rows[index]
      if (!row) {
        continue
      }
      this.drawRow(
        frame,
        row,
        index,
        left,
        span > 0 ? span : heli.lineS,
        pixelY,
        color,
        { yMin: -half, yMax: half, skipNaN: true }
      )
    }
    return true
  }

  dispose(): void {
    this.resources.dispose(this.device)
    const gl = this.gl
    for (let index = 0; index < this.spectros.length; index += 1) {
      this.dropSpectro(index)
    }
    gl.deleteProgram(this.spectro)
    gl.deleteProgram(this.columns)
    gl.deleteProgram(this.lines)
    gl.deleteProgram(this.xyLines)
    gl.deleteProgram(this.coverage)
    gl.deleteProgram(this.solid)
    gl.deleteVertexArray(this.quad)
    gl.deleteVertexArray(this.columnVao)
    gl.deleteVertexArray(this.lineVao)
    gl.deleteVertexArray(this.coverVao)
  }

  private bindQuad(): void {
    const gl = this.gl
    const buffer = this.device.createBuffer()
    this.device.upload(buffer, new Float32Array([0, 0, 1, 0, 0, 1, 1, 1]))
    const glBuffer = this.device.glBuffer(buffer.id)
    for (const vao of [this.quad, this.columnVao, this.coverVao]) {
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
    this.gl.deleteTexture(slot.texture)
    this.spectros[index] = null
  }

  /** Uploads a payload, or keeps the previous texture when the frame withholds it. */
  private syncSpectros(frame: Frame): void {
    while (this.spectros.length > frame.rows.length) {
      const index = this.spectros.length - 1
      this.dropSpectro(index)
      this.spectros.pop()
    }
    for (let index = 0; index < frame.rows.length; index += 1) {
      const row = frame.rows[index]
      if (!row || row.mode !== "spectrogram") {
        this.dropSpectro(index)
        continue
      }
      const grid = row.grid
      if (!grid) {
        continue
      }
      const slot = this.spectros[index]
      if (slot) {
        slot.dbMin = grid.dbMin
        slot.dbMax = grid.dbMax
      }
      if (!grid.hasPayload || grid.cols < 1 || grid.bins < 1 || !(grid.dt > 0)) {
        continue
      }
      const count = grid.cols * grid.bins
      if (row.samples.length < count) {
        continue
      }
      this.uploadSpectro(index, row.samples.subarray(0, count), grid)
    }
  }

  private uploadSpectro(
    index: number,
    samples: Float32Array,
    grid: NonNullable<Row["grid"]>
  ): void {
    const gl = this.gl
    const existing = this.spectros[index] ?? null
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4)
    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false)
    if (
      existing &&
      existing.cols === grid.cols &&
      existing.bins === grid.bins
    ) {
      gl.bindTexture(gl.TEXTURE_2D, existing.texture)
      gl.texSubImage2D(
        gl.TEXTURE_2D,
        0,
        0,
        0,
        grid.bins,
        grid.cols,
        gl.RED,
        gl.FLOAT,
        samples
      )
      gl.bindTexture(gl.TEXTURE_2D, null)
      existing.k0 = grid.k0
      existing.dt = grid.dt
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
      grid.bins,
      grid.cols,
      0,
      gl.RED,
      gl.FLOAT,
      samples
    )
    gl.bindTexture(gl.TEXTURE_2D, null)
    this.spectros[index] = {
      texture,
      k0: grid.k0,
      dt: grid.dt,
      cols: grid.cols,
      bins: grid.bins,
      dbMin: grid.dbMin,
      dbMax: grid.dbMax,
    }
  }

  private drawSpectro(
    frame: Frame,
    index: number,
    left: number,
    span: number
  ): void {
    const slot = this.spectros[index]
    const width = this.canvas.width
    if (!slot || !(slot.dt > 0) || !(span > 0) || width < 1) {
      return
    }
    const gl = this.gl
    const rows = Math.max(frame.rows.length, 1)
    const band = 2 / rows
    const top = 1 - index * band
    const bottom = top - band
    const origin = slot.k0 * slot.dt
    gl.disable(gl.SCISSOR_TEST)
    gl.bindVertexArray(this.quad)
    gl.useProgram(this.spectro)
    gl.activeTexture(gl.TEXTURE0)
    gl.bindTexture(gl.TEXTURE_2D, slot.texture)
    gl.uniform1i(uniform(gl, this.spectro, "uGrid"), 0)
    gl.uniform1f(
      uniform(gl, this.spectro, "uColAtLeft"),
      (left - origin) / slot.dt - 0.5
    )
    gl.uniform1f(
      uniform(gl, this.spectro, "uColPerPx"),
      span / slot.dt / width
    )
    gl.uniform1f(uniform(gl, this.spectro, "uCols"), slot.cols)
    gl.uniform1f(uniform(gl, this.spectro, "uBins"), slot.bins)
    gl.uniform1f(uniform(gl, this.spectro, "uDbMin"), slot.dbMin)
    gl.uniform1f(uniform(gl, this.spectro, "uDbMax"), slot.dbMax)
    gl.uniform1f(uniform(gl, this.spectro, "uBottom"), bottom)
    gl.uniform1f(uniform(gl, this.spectro, "uTop"), top)
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4)
    gl.bindTexture(gl.TEXTURE_2D, null)
    gl.enable(gl.SCISSOR_TEST)
  }

  /** Line strip in the row's own axes. The plot does not scroll with the view. */
  private drawXy(
    frame: Frame,
    row: Row,
    index: number,
    color: number[]
  ): void {
    const xy = row.xy
    if (!xy || row.count < 1) {
      return
    }
    const handle = this.resources.rowBuffer(index)
    const gl = this.gl
    const buffer = handle ? this.device.glBuffer(handle.id) : null
    if (!buffer) {
      return
    }
    const cssW = this.canvas.clientWidth
    const cssH = this.canvas.clientHeight
    const rows = Math.max(frame.rows.length, 1)
    if (cssW < 1 || cssH < 1) {
      return
    }
    const rowH = cssH / rows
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
    const rowTop = index * rowH
    const sx = Math.round(rect.left * dprX)
    const sy = Math.round(
      this.canvas.height - (rowTop + rect.top + rect.height) * dprY
    )
    const sw = Math.max(0, Math.round(rect.width * dprX))
    const sh = Math.max(0, Math.round(rect.height * dprY))
    gl.scissor(sx, Math.max(0, sy), sw, sh)

    const x0 = (rect.left / cssW) * 2 - 1
    const x1 = ((rect.left + rect.width) / cssW) * 2 - 1
    const yTop = 1 - ((rowTop + rect.top) / cssH) * 2
    const yBottom = 1 - ((rowTop + rect.top + rect.height) / cssH) * 2
    const grid = plotInk().border
    const pixelX = 2 / Math.max(this.canvas.width, 1)
    const pixelY = 2 / Math.max(this.canvas.height, 1)
    gl.bindVertexArray(this.quad)
    gl.useProgram(this.solid)
    gl.uniform4f(
      uniform(gl, this.solid, "uColor"),
      grid[0],
      grid[1],
      grid[2],
      grid[3]
    )
    for (const tick of xy.xTicks) {
      const fraction = xFraction(tick.v, scale)
      if (fraction === null || fraction < 0 || fraction > 1) {
        continue
      }
      const x = x0 + fraction * (x1 - x0)
      gl.uniform4f(
        uniform(gl, this.solid, "uRect"),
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
      gl.uniform4f(
        uniform(gl, this.solid, "uRect"),
        x0,
        x1,
        y - pixelY / 2,
        y + pixelY / 2
      )
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4)
    }

    gl.bindVertexArray(this.lineVao)
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer)
    gl.enableVertexAttribArray(0)
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0)
    gl.vertexAttribDivisor(0, 0)
    gl.useProgram(this.xyLines)
    gl.uniform1f(uniform(gl, this.xyLines, "uXMin"), xy.xMin)
    gl.uniform1f(uniform(gl, this.xyLines, "uXMax"), xy.xMax)
    gl.uniform1f(uniform(gl, this.xyLines, "uYMin"), xy.yMin)
    gl.uniform1f(uniform(gl, this.xyLines, "uYMax"), xy.yMax)
    gl.uniform1f(uniform(gl, this.xyLines, "uXLog"), xy.xLog ? 1 : 0)
    gl.uniform4f(uniform(gl, this.xyLines, "uPlot"), x0, x1, yBottom, yTop)
    gl.uniform4f(
      uniform(gl, this.xyLines, "uColor"),
      color[0],
      color[1],
      color[2],
      color[3]
    )
    gl.lineWidth(1)
    gl.drawArrays(gl.LINE_STRIP, 0, row.count)
  }

  private drawCoverage(
    frame: Frame,
    origin: number,
    scale: number,
    phase: number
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
    const instances = coverageInstances(frame)
    if (instances === 0) {
      return
    }
    gl.bindVertexArray(this.coverVao)
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer)
    gl.enableVertexAttribArray(1)
    gl.vertexAttribPointer(1, 4, gl.FLOAT, false, 0, 0)
    gl.vertexAttribDivisor(1, 1)
    gl.useProgram(this.coverage)
    gl.uniform1f(uniform(gl, this.coverage, "uOrigin"), origin)
    gl.uniform1f(uniform(gl, this.coverage, "uScale"), scale)
    gl.uniform1f(uniform(gl, this.coverage, "uRows"), frame.rows.length)
    gl.uniform1f(uniform(gl, this.coverage, "uPhase"), phase)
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
    range?: { yMin: number; yMax: number; skipNaN: boolean }
  ): void {
    if (row.mode === "spectrogram") {
      this.drawSpectro(frame, index, left, span)
      return
    }
    if (row.mode === "xy") {
      this.drawXy(frame, row, index, color)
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
    const rows = frame.rows.length
    const band = 2 / rows
    // A small margin keeps a peak at the row's limit from being cut by the
    // scissor and from touching the separator. Helicorder lines may overlap.
    const inset = range ? 0 : Math.min(3 * pixelY, band * 0.1)
    const top = 1 - index * band - inset
    const bottom = 1 - (index + 1) * band + inset
    const yMin = range?.yMin ?? row.yMin
    const yMax = range?.yMax ?? row.yMax
    if (row.mode === "polyline") {
      const place = relativePlacement(frame.t0, left, span)
      gl.bindVertexArray(this.lineVao)
      gl.bindBuffer(gl.ARRAY_BUFFER, buffer)
      gl.enableVertexAttribArray(0)
      gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0)
      gl.vertexAttribDivisor(0, 0)
      gl.useProgram(this.lines)
      gl.uniform1f(uniform(gl, this.lines, "uOrigin"), place.origin)
      gl.uniform1f(uniform(gl, this.lines, "uScale"), place.scale)
      gl.uniform1f(uniform(gl, this.lines, "uYMin"), yMin)
      gl.uniform1f(uniform(gl, this.lines, "uYMax"), yMax)
      gl.uniform1f(uniform(gl, this.lines, "uBottom"), bottom)
      gl.uniform1f(uniform(gl, this.lines, "uTop"), top)
      gl.uniform4f(uniform(gl, this.lines, "uColor"), color[0], color[1], color[2], color[3])
      gl.drawArrays(gl.LINE_STRIP, 0, row.count)
      return
    }
    const place = columnPlacement(frame.k0, frame.dt, left, span)
    gl.bindVertexArray(this.columnVao)
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer)
    gl.enableVertexAttribArray(1)
    gl.vertexAttribPointer(1, 2, gl.FLOAT, false, 0, 0)
    gl.vertexAttribDivisor(1, 1)
    gl.useProgram(this.columns)
    gl.uniform1f(uniform(gl, this.columns, "uCol0"), place.col0)
    gl.uniform1f(uniform(gl, this.columns, "uColW"), place.colW)
    gl.uniform1f(uniform(gl, this.columns, "uYMin"), yMin)
    gl.uniform1f(uniform(gl, this.columns, "uYMax"), yMax)
    gl.uniform1f(uniform(gl, this.columns, "uBottom"), bottom)
    gl.uniform1f(uniform(gl, this.columns, "uTop"), top)
    gl.uniform1f(uniform(gl, this.columns, "uPixelY"), pixelY)
    gl.uniform1f(uniform(gl, this.columns, "uPixelX"), 2 / Math.max(this.canvas.width, 1))
    gl.uniform1f(uniform(gl, this.columns, "uSkipNaN"), range?.skipNaN ? 1 : 0)
    gl.uniform4f(uniform(gl, this.columns, "uColor"), color[0], color[1], color[2], color[3])
    gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, row.count)
  }

  private drawSeparators(rows: number, pixelY: number): void {
    if (rows < 2) {
      return
    }
    const gl = this.gl
    const color = plotInk().border
    gl.bindVertexArray(this.quad)
    gl.useProgram(this.solid)
    gl.uniform4f(uniform(gl, this.solid, "uColor"), color[0], color[1], color[2], color[3])
    const half = pixelY / 2
    for (let index = 1; index < rows; index += 1) {
      const y = 1 - (index * 2) / rows
      gl.uniform4f(uniform(gl, this.solid, "uRect"), -1, 1, y - half, y + half)
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4)
    }
  }
}

type Rgba = [number, number, number, number]

let inkCache: { theme: string; trace: Rgba; border: Rgba } | null = null

function themeKey(): string {
  return document.documentElement.classList.contains("light") ? "light" : "dark"
}

/** Re-reads `--trace` and `--border` when the theme class changes. */
function plotInk(): { trace: Rgba; border: Rgba } {
  const theme = themeKey()
  if (inkCache && inkCache.theme === theme) {
    return inkCache
  }
  const next = {
    theme,
    trace: tokenColor("--trace"),
    border: tokenColor("--border"),
  }
  inkCache = next
  return next
}

function tokenColor(name: string): Rgba {
  const probe = document.createElement("canvas")
  probe.width = 1
  probe.height = 1
  const ctx = probe.getContext("2d", { willReadFrequently: true })
  const raw = getComputedStyle(document.documentElement)
    .getPropertyValue(name)
    .trim()
  if (!ctx || raw.length === 0) {
    return [0.2, 0.2, 0.2, 1]
  }
  ctx.clearRect(0, 0, 1, 1)
  ctx.fillStyle = raw
  ctx.fillRect(0, 0, 1, 1)
  const px = ctx.getImageData(0, 0, 1, 1).data
  if (px[3] === 0) {
    return [0.2, 0.2, 0.2, 1]
  }
  return [px[0] / 255, px[1] / 255, px[2] / 255, 1]
}

