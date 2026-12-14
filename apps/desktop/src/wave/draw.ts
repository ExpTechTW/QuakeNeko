import type { Frame, Row } from "@/engine/frame.ts"
import {
  resolveSpectroDb,
  sanitizeSpectroForGpu,
  SPECTRO_MISSING_CUTOFF,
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
import {
  WaveResources,
  columnPlacement,
  relativePlacement,
  type BufferDevice,
  type BufferHandle,
} from "./geometry.ts"

/**
 * Wave rows of a fixed height that scroll under a viewport-sized canvas, in
 * CSS pixels. Without it, rows share the canvas height evenly.
 */
export interface RowLayout {
  rowPx: number
  scrollPx: number
}

/** Where one row lands: clip-space top and bottom, and CSS top and height. */
interface RowBand {
  top: number
  bottom: number
  topCss: number
  rowCss: number
}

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
bool isNonFinite(float v) {
  return (floatBitsToUint(v) & 0x7f800000u) == 0x7f800000u;
}
void main() {
  if (uSkipNaN > 0.5 && (isNonFinite(aLoHi.x) || isNonFinite(aLoHi.y))) {
    gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
    return;
  }
  // Share exact clip-space edges between neighbours with a tiny subpixel seal
  // and >1 device-px floor so columns never split into moving 1-px cracks or
  // drop thin flat traces during live scroll.
  float x0 = uCol0 + float(gl_InstanceID) * uColW;
  float x1 = uCol0 + float(gl_InstanceID + 1) * uColW;
  float width = max(x1 - x0, 1.05 * uPixelX) + 0.05 * uPixelX;
  float x = 0.5 * (x0 + x1) + (aCorner.x - 0.5) * width;
  float span = max(uYMax - uYMin, 1e-12);
  float y0 = mix(uBottom, uTop, (aLoHi.x - uYMin) / span);
  float y1 = mix(uBottom, uTop, (aLoHi.y - uYMin) / span);
  float full = max(abs(y1 - y0), 1.15 * uPixelY);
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

// Polynomial fits for matplotlib (Inferno/Viridis/Magma/Plasma), Google Turbo, and Grayscale.
const SPECTRO_FS = `#version 300 es
precision highp float;
precision highp int;
precision highp sampler2D;
uniform sampler2D uGrid;
uniform float uColAtLeft;
uniform float uColPerPx;
uniform float uCols;
uniform float uBins;
uniform float uYMin;
uniform float uYMax;
uniform float uDbMin;
uniform float uDbMax;
uniform int uPalette;
in float vY;
out vec4 fragColor;

vec3 inferno(float t) {
  const vec3 c0 = vec3(0.0002189403691192265, 0.001651004631001012, -0.01948089843709184);
  const vec3 c1 = vec3(0.1065134194856116, 0.5639564367884091, 3.932712388889277);
  const vec3 c2 = vec3(11.60249308247187, -3.972853965665698, -15.9423941062914);
  const vec3 c3 = vec3(-41.70399613139459, 17.43639888205313, 44.35414519872813);
  const vec3 c4 = vec3(77.162935699427, -33.40235894210092, -81.80730925738993);
  const vec3 c5 = vec3(-71.31942824499214, 32.62606426397723, 73.20951985803202);
  const vec3 c6 = vec3(25.13112622477341, -12.24266895238567, -23.07032500287172);
  return clamp(c0 + t * (c1 + t * (c2 + t * (c3 + t * (c4 + t * (c5 + t * c6))))), 0.0, 1.0);
}

vec3 viridis(float t) {
  const vec3 c0 = vec3(0.2777273272234177, 0.005407344544966578, 0.3340998053353061);
  const vec3 c1 = vec3(0.1050930431085774, 1.404613529898575, 1.384590162594685);
  const vec3 c2 = vec3(-0.3308618287255563, 0.214847559468213, 0.09509516302823659);
  const vec3 c3 = vec3(-4.634230498983486, -5.799100973351585, -19.33244095627987);
  const vec3 c4 = vec3(6.228269936347081, 14.17993336680509, 56.69055260068105);
  const vec3 c5 = vec3(4.776384997670288, -13.74514537774601, -65.35303263337234);
  const vec3 c6 = vec3(-5.435455855934631, 4.645852612178535, 26.3124352495832);
  return clamp(c0 + t * (c1 + t * (c2 + t * (c3 + t * (c4 + t * (c5 + t * c6))))), 0.0, 1.0);
}

vec3 magma(float t) {
  const vec3 c0 = vec3(-0.002136485053939582, -0.000749655052795221, -0.005386127855323933);
  const vec3 c1 = vec3(0.2516605407371642, 0.6775232436837668, 2.494026599312351);
  const vec3 c2 = vec3(8.353717279216625, -3.577719514958484, 0.3144679030132573);
  const vec3 c3 = vec3(-27.66873308576866, 14.26473078096533, -13.64921318813922);
  const vec3 c4 = vec3(52.17613981234068, -27.94360607168351, 12.94416944238394);
  const vec3 c5 = vec3(-50.76852536473588, 29.04658282127291, 4.23415299384598);
  const vec3 c6 = vec3(18.65570506591883, -11.48977351997711, -5.601961508734096);
  return clamp(c0 + t * (c1 + t * (c2 + t * (c3 + t * (c4 + t * (c5 + t * c6))))), 0.0, 1.0);
}

vec3 plasma(float t) {
  const vec3 c0 = vec3(0.05873234392399702, 0.02333670892565664, 0.5433401826748754);
  const vec3 c1 = vec3(2.176514634195958, 0.2383834171260182, 0.7539604599784036);
  const vec3 c2 = vec3(-2.689460476452034, -7.455851135738909, 3.110799939717086);
  const vec3 c3 = vec3(6.130348345893603, 42.3461881477227, -28.51885465332158);
  const vec3 c4 = vec3(-11.10743619062271, -82.66631109428045, 60.13984767418263);
  const vec3 c5 = vec3(10.02306557647065, 71.41361770095349, -54.07218655560067);
  const vec3 c6 = vec3(-3.658713842777788, -22.93153465461149, 18.19190778539828);
  return clamp(c0 + t * (c1 + t * (c2 + t * (c3 + t * (c4 + t * (c5 + t * c6))))), 0.0, 1.0);
}

vec3 turbo(float x) {
  const vec4 kRedVec4 = vec4(0.13572138, 4.61539260, -42.66032258, 132.13108234);
  const vec4 kGreenVec4 = vec4(0.09140261, 2.19418839, 4.84296658, -14.18503333);
  const vec4 kBlueVec4 = vec4(0.10667330, 12.64194608, -60.58204836, 110.36276771);
  const vec2 kRedVec2 = vec2(-152.94239396, 59.28637943);
  const vec2 kGreenVec2 = vec2(4.27729857, 2.82956604);
  const vec2 kBlueVec2 = vec2(-89.90310912, 27.34824973);
  vec4 v4 = vec4(1.0, x, x * x, x * x * x);
  vec2 v2 = v4.zw * v4.z;
  return clamp(vec3(
    dot(v4, kRedVec4) + dot(v2, kRedVec2),
    dot(v4, kGreenVec4) + dot(v2, kGreenVec2),
    dot(v4, kBlueVec4) + dot(v2, kBlueVec2)
  ), 0.0, 1.0);
}

// Classic Swarm / spectrogram-js Jet: dark blue -> blue -> cyan -> yellow -> red -> dark red.
vec3 swarmJet(float t) {
  float v = clamp(t, 0.0, 1.0);
  return clamp(vec3(
    min(4.0 * v - 1.5, -4.0 * v + 4.5),
    min(4.0 * v - 0.5, -4.0 * v + 3.5),
    min(4.0 * v + 0.5, -4.0 * v + 2.5)
  ), 0.0, 1.0);
}

vec3 colormap(float t) {
  t = clamp(t, 0.0, 1.0);
  if (uPalette == 1) return swarmJet(t);
  if (uPalette == 2) return viridis(t);
  if (uPalette == 3) return magma(t);
  if (uPalette == 4) return plasma(t);
  if (uPalette == 5) return turbo(t);
  if (uPalette == 6) return vec3(mix(0.04, 0.96, t));
  return inferno(t);
}

const float MISSING_CUTOFF = ${SPECTRO_MISSING_CUTOFF.toFixed(1)};

bool isMissing(float value) {
  uint bits = floatBitsToUint(value);
  bool nonFinite = (bits & 0x7f800000u) == 0x7f800000u;
  return nonFinite || value <= MISSING_CUTOFF;
}

void take(int col, int bin, float weight, inout float acc, inout float weightSum) {
  if (weight <= 0.0 || col < 0 || bin < 0 || col >= int(uCols) || bin >= int(uBins)) {
    return;
  }
  float value = texelFetch(uGrid, ivec2(bin, col), 0).r;
  if (isMissing(value)) {
    return;
  }
  acc += value * weight;
  weightSum += weight;
}

void main() {
  float colF = uColAtLeft + gl_FragCoord.x * uColPerPx;
  float binF = mix(uYMin, uYMax, vY) * uBins - 0.5;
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
    discard;
  }
  float span = max(uDbMax - uDbMin, 1e-6);
  float t = clamp((acc / weightSum - uDbMin) / span, 0.0, 1.0);
  fragColor = vec4(colormap(t), 1.0);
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
bool isNonFinite(float v) {
  return (floatBitsToUint(v) & 0x7f800000u) == 0x7f800000u;
}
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
  if (!(abs(xSpan) > 1e-20) || !(abs(ySpan) > 1e-20) || isNonFinite(xv) || isNonFinite(aSample.y)) {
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
uniform float uBand;
uniform float uTop0;
flat out float vKind;
void main() {
  float rel = mix(aSpan.x, aSpan.y, aCorner.x);
  float x = uOrigin + rel * uScale;
  float band = uBand;
  float top = uTop0 - aSpan.w * band;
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
  private byteLengths = new Map<number, number>()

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
    this.byteLengths.delete(buffer.id)
  }

  upload(buffer: BufferHandle, data: Float32Array): void {
    const glBuffer = this.buffers.get(buffer.id)
    if (!glBuffer) {
      return
    }
    this.gl.bindBuffer(this.gl.ARRAY_BUFFER, glBuffer)
    const prevBytes = this.byteLengths.get(buffer.id)
    if (prevBytes === data.byteLength && data.byteLength > 0) {
      this.gl.bufferSubData(this.gl.ARRAY_BUFFER, 0, data)
    } else {
      this.gl.bufferData(this.gl.ARRAY_BUFFER, data, this.gl.DYNAMIC_DRAW)
      this.byteLengths.set(buffer.id, data.byteLength)
    }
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
  private spectroScratch = new Float32Array(0)
  private readonly quad: WebGLVertexArrayObject
  private readonly columnVao: WebGLVertexArrayObject
  private readonly lineVao: WebGLVertexArrayObject
  private readonly coverVao: WebGLVertexArrayObject
  private cssWidth = 0
  private cssHeight = 0
  private readonly uColumns: {
    uCol0: WebGLUniformLocation
    uColW: WebGLUniformLocation
    uYMin: WebGLUniformLocation
    uYMax: WebGLUniformLocation
    uBottom: WebGLUniformLocation
    uTop: WebGLUniformLocation
    uPixelY: WebGLUniformLocation
    uPixelX: WebGLUniformLocation
    uSkipNaN: WebGLUniformLocation
    uColor: WebGLUniformLocation
  }
  private readonly uLines: {
    uOrigin: WebGLUniformLocation
    uScale: WebGLUniformLocation
    uYMin: WebGLUniformLocation
    uYMax: WebGLUniformLocation
    uBottom: WebGLUniformLocation
    uTop: WebGLUniformLocation
    uColor: WebGLUniformLocation
  }
  private readonly uXy: {
    uXMin: WebGLUniformLocation
    uXMax: WebGLUniformLocation
    uYMin: WebGLUniformLocation
    uYMax: WebGLUniformLocation
    uXLog: WebGLUniformLocation
    uPlot: WebGLUniformLocation
    uColor: WebGLUniformLocation
  }
  private readonly uCoverage: {
    uOrigin: WebGLUniformLocation
    uScale: WebGLUniformLocation
    uBand: WebGLUniformLocation
    uTop0: WebGLUniformLocation
    uPhase: WebGLUniformLocation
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
    if (!gl) {
      throw new Error("WebGL2 is not available")
    }
    this.gl = gl
    if (window.__QN_READBACK) {
      window.__QN_GL = gl
    }
    ;(
      canvas as HTMLCanvasElement & { __qnGl?: WebGL2RenderingContext }
    ).__qnGl = gl
    this.device = new WebGlDevice(gl)
    this.columns = program(gl, COLUMN_VS, TRACE_FS)
    this.lines = program(gl, LINE_VS, TRACE_FS)
    this.xyLines = program(gl, XY_VS, TRACE_FS)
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
      uSkipNaN: uniform(gl, this.columns, "uSkipNaN"),
      uColor: uniform(gl, this.columns, "uColor"),
    }
    this.uLines = {
      uOrigin: uniform(gl, this.lines, "uOrigin"),
      uScale: uniform(gl, this.lines, "uScale"),
      uYMin: uniform(gl, this.lines, "uYMin"),
      uYMax: uniform(gl, this.lines, "uYMax"),
      uBottom: uniform(gl, this.lines, "uBottom"),
      uTop: uniform(gl, this.lines, "uTop"),
      uColor: uniform(gl, this.lines, "uColor"),
    }
    this.uXy = {
      uXMin: uniform(gl, this.xyLines, "uXMin"),
      uXMax: uniform(gl, this.xyLines, "uXMax"),
      uYMin: uniform(gl, this.xyLines, "uYMin"),
      uYMax: uniform(gl, this.xyLines, "uYMax"),
      uXLog: uniform(gl, this.xyLines, "uXLog"),
      uPlot: uniform(gl, this.xyLines, "uPlot"),
      uColor: uniform(gl, this.xyLines, "uColor"),
    }
    this.uCoverage = {
      uOrigin: uniform(gl, this.coverage, "uOrigin"),
      uScale: uniform(gl, this.coverage, "uScale"),
      uBand: uniform(gl, this.coverage, "uBand"),
      uTop0: uniform(gl, this.coverage, "uTop0"),
      uPhase: uniform(gl, this.coverage, "uPhase"),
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

  resize(): { deviceWidth: number; cssWidth: number } {
    const dpr = window.devicePixelRatio || 1
    const cssW = this.canvas.clientWidth
    const cssH = this.canvas.clientHeight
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
    phaseMs: number,
    layout?: RowLayout,
    palette: SpectroPalette = "inferno",
    spectroDb?: SpectroDbRange,
    channelSpectroDb?: Record<string, SpectroDbRange>
  ): boolean {
    const gl = this.gl
    const width = this.canvas.width
    const height = this.canvas.height
    if (width < 1 || height < 1 || frame.rows.length === 0) {
      return false
    }
    const pixelY = 2 / height
    const place = relativePlacement(frame.t0, left, span)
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
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA)
    gl.clearColor(0, 0, 0, 0)
    gl.clear(gl.COLOR_BUFFER_BIT)

    // Draw coverage stripes (loading hatch / gaps / errors) across the full
    // viewport BEFORE enabling per-row scissor; otherwise the previous frame's
    // final row scissor rect clips away coverage on every row above the bottom.
    this.drawCoverage(place.origin, place.scale, phaseMs / 1000, {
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
    this.drawCoverage(place.origin, place.scale, phaseMs / 1000, {
      band: 2 / frame.rows.length,
      top0: 1,
    })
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
        slot.yMax = nyq > 0 ? Math.min(1, Math.max(slot.yMin, grid.fMax / nyq)) : 1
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
      this.uploadSpectro(index, row.label, row.samples.subarray(0, count), grid)
    }
  }

  private uploadSpectro(
    index: number,
    label: string,
    samples: Float32Array,
    grid: NonNullable<Row["grid"]>
  ): void {
    const gl = this.gl
    const existing = this.spectros[index] ?? null
    const sanitized = sanitizeSpectroForGpu(samples, this.spectroScratch)
    this.spectroScratch = sanitized.scratch
    const gpuSamples = sanitized.upload
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4)
    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false)
    if (
      existing &&
      existing.label === label &&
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
        gpuSamples
      )
      gl.bindTexture(gl.TEXTURE_2D, null)
      existing.k0 = grid.k0
      existing.dt = grid.dt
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
      grid.bins,
      grid.cols,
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
      k0: grid.k0,
      dt: grid.dt,
      cols: grid.cols,
      bins: grid.bins,
      yMin,
      yMax,
      dbMin: grid.dbMin,
      dbMax: grid.dbMax,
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
    const { dbMin, dbMax } = resolveSpectroDb(
      slot.dbMin,
      slot.dbMax,
      spectroDb
    )
    const gl = this.gl
    const top = place.top
    const bottom = place.bottom
    const origin = slot.k0 * slot.dt
    gl.bindVertexArray(this.quad)
    gl.useProgram(this.spectro)
    gl.activeTexture(gl.TEXTURE0)
    gl.bindTexture(gl.TEXTURE_2D, slot.texture)
    gl.uniform1i(this.uSpectro.uGrid, 0)
    gl.uniform1f(this.uSpectro.uColAtLeft, (left - origin) / slot.dt - 0.5)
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

  /** Line strip in the row's own axes. The plot does not scroll with the view. */
  private drawXy(
    row: Row,
    index: number,
    color: number[],
    place: RowBand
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

    gl.bindVertexArray(this.lineVao)
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer)
    gl.enableVertexAttribArray(0)
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0)
    gl.vertexAttribDivisor(0, 0)
    gl.useProgram(this.xyLines)
    gl.uniform1f(this.uXy.uXMin, xy.xMin)
    gl.uniform1f(this.uXy.uXMax, xy.xMax)
    gl.uniform1f(this.uXy.uYMin, xy.yMin)
    gl.uniform1f(this.uXy.uYMax, xy.yMax)
    gl.uniform1f(this.uXy.uXLog, xy.xLog ? 1 : 0)
    gl.uniform4f(this.uXy.uPlot, x0, x1, yBottom, yTop)
    gl.uniform4f(this.uXy.uColor, color[0], color[1], color[2], color[3])
    gl.lineWidth(1)
    gl.drawArrays(gl.LINE_STRIP, 0, row.count)
  }

  private drawCoverage(
    origin: number,
    scale: number,
    phase: number,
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
    gl.uniform1f(this.uCoverage.uPhase, phase)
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
    range?: { yMin: number; yMax: number; skipNaN: boolean },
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
      const place = relativePlacement(frame.t0, left, span)
      gl.bindVertexArray(this.lineVao)
      gl.bindBuffer(gl.ARRAY_BUFFER, buffer)
      gl.enableVertexAttribArray(0)
      gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0)
      gl.vertexAttribDivisor(0, 0)
      gl.useProgram(this.lines)
      gl.uniform1f(this.uLines.uOrigin, place.origin)
      gl.uniform1f(this.uLines.uScale, place.scale)
      gl.uniform1f(this.uLines.uYMin, yMin)
      gl.uniform1f(this.uLines.uYMax, yMax)
      gl.uniform1f(this.uLines.uBottom, bottom)
      gl.uniform1f(this.uLines.uTop, top)
      gl.uniform4f(this.uLines.uColor, color[0], color[1], color[2], color[3])
      gl.drawArrays(gl.LINE_STRIP, 0, row.count)
      return
    }
    // Snap column scrolling to integer device pixels so every column keeps a
    // constant subpixel phase and translates rigidly without moiré shimmering.
    const colLeft =
      !range && span > 0 && this.canvas.width > 0
        ? Math.round((left * this.canvas.width) / span) *
          (span / this.canvas.width)
        : left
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
    gl.uniform1f(this.uColumns.uSkipNaN, range?.skipNaN ? 1 : 0)
    gl.uniform4f(this.uColumns.uColor, color[0], color[1], color[2], color[3])
    gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, row.count)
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
