import type { Frame, Row } from "@/engine/frame.ts"

declare global {
  interface Window {
    __QN_READBACK?: boolean
    __QN_GL?: WebGL2RenderingContext
  }
}
import {
  WaveResources,
  columnPlacement,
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

/** One WebGL2 context for every row of a viewport. */
export class GlPlot {
  private readonly canvas: HTMLCanvasElement
  private readonly gl: WebGL2RenderingContext
  private readonly device: WebGlDevice
  private readonly resources = new WaveResources()
  private readonly columns: WebGLProgram
  private readonly lines: WebGLProgram
  private readonly coverage: WebGLProgram
  private readonly solid: WebGLProgram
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
    this.coverage = program(gl, COVER_VS, COVER_FS)
    this.solid = program(gl, SOLID_VS, TRACE_FS)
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
    const dark = document.documentElement.classList.contains("dark")
    const color = dark
      ? [0.86, 0.93, 0.98, 1]
      : [0.1, 0.16, 0.24, 1]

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
    this.drawSeparators(frame.rows.length, pixelY, dark)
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
    const even = tokenColor("--foreground")
    const odd = tokenColor("--muted-foreground")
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
        index % 2 === 0 ? even : odd,
        { yMin: -half, yMax: half, skipNaN: true }
      )
    }
    return true
  }

  dispose(): void {
    this.resources.dispose(this.device)
    const gl = this.gl
    gl.deleteProgram(this.columns)
    gl.deleteProgram(this.lines)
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
    const top = 1 - index * band
    const bottom = top - band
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

  private drawSeparators(rows: number, pixelY: number, dark: boolean): void {
    if (rows < 2) {
      return
    }
    const gl = this.gl
    const color = dark ? [1, 1, 1, 0.12] : [0, 0, 0, 0.12]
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

function tokenColor(name: string): [number, number, number, number] {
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

function coverageInstances(frame: Frame): number {
  let count = 0
  for (const row of frame.rows) {
    for (const span of row.coverage) {
      if (span.state !== "held" && span.state !== "awaiting") {
        count += 1
      }
    }
  }
  return count
}
