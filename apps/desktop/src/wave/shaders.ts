import { SPECTRO_MISSING_CUTOFF } from "./spectro.ts"

/**
 * Shared GLSL ES 3.00 helper that checks IEEE-754 exponent bits via
 * `floatBitsToUint` (HLSL `asuint`), avoiding FXC/ANGLE D3D11 optimizing away
 * built-in `isnan()` calls on Windows.
 */
const NON_FINITE_GLSL = `
bool isNonFinite(float v) {
  return (floatBitsToUint(v) & 0x7f800000u) == 0x7f800000u;
}
`

/**
 * Shared screen-space instanced line-segment expansion. Replaces `gl.LINE_STRIP`
 * (whose thickness is clamped to 1 device-px on ANGLE D3D11 & Metal and whose
 * rasterization varies across drivers) with pixel-identical quads scaled by DPR.
 */
const EXPAND_SEGMENT_GLSL = `
vec4 expandSegment(vec2 p0Clip, vec2 p1Clip, vec2 corner, vec2 viewport, float halfWidthPx) {
  vec2 s0 = (p0Clip * 0.5 + 0.5) * viewport;
  vec2 s1 = (p1Clip * 0.5 + 0.5) * viewport;
  vec2 delta = s1 - s0;
  float len = length(delta);
  vec2 dir = len > 1e-4 ? delta / len : vec2(1.0, 0.0);
  vec2 normal = vec2(-dir.y, dir.x);
  // Slight endpoint overlap seals joins between adjacent segments cleanly.
  float cap = min(halfWidthPx, 1.0);
  vec2 base = mix(s0 - dir * cap, s1 + dir * cap, corner.x);
  vec2 posPx = base + normal * ((corner.y - 0.5) * 2.0 * halfWidthPx);
  vec2 clip = (posPx / max(viewport, vec2(1.0))) * 2.0 - 1.0;
  return vec4(clip, 0.0, 1.0);
}
`

export const COLUMN_VS = `#version 300 es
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
${NON_FINITE_GLSL}
void main() {
  // Empty columns are NaN lo/hi. Feeding those to gl_Position draws spikes on
  // ANGLE/D3D11. Every column path (waveform and helicorder) skips non-finite
  // extents, matching the canvas2d fallback.
  if (isNonFinite(aLoHi.x) || isNonFinite(aLoHi.y)) {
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

export const TRACE_FS = `#version 300 es
precision highp float;
uniform vec4 uColor;
out vec4 fragColor;
void main() { fragColor = uColor; }`

export const SPECTRO_VS = `#version 300 es
layout(location = 0) in vec2 aCorner;
uniform float uBottom;
uniform float uTop;
out float vY;
void main() {
  vY = aCorner.y;
  gl_Position = vec4(aCorner.x * 2.0 - 1.0, mix(uBottom, uTop, aCorner.y), 0.0, 1.0);
}`

// Polynomial fits for matplotlib (Inferno/Viridis/Magma/Plasma), Google Turbo, and Grayscale.
export const SPECTRO_FS = `#version 300 es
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
${NON_FINITE_GLSL}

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
  return isNonFinite(value) || value <= MISSING_CUTOFF;
}

void main() {
  // Time: uColAtLeft already has -0.5, so column k (window [k·dt, (k+1)·dt))
  // has its center on texel k. Do not subtract another 0.5 here.
  // Frequency: DC is dropped, so engine bin j is centered at (j+1)·df with
  // df = fNyq/bins. vY is 0 at the bottom of the row and 1 at the top;
  // mix(uYMin, uYMax, vY) is hz/fNyq. Times uBins that is hz/df, and
  // subtracting 1 makes binF equal j exactly at that center (same as
  // spectroCell's round(hz/df)-1). floor(binF+0.5) is nearest-bin; GLSL
  // round() ties are implementation-defined, this matches Math.round for
  // hz >= 0. One texelFetch, then discard gaps — bilinear was staining
  // missing cells with their neighbors (ObsPy imshow nearest).
  float colF = uColAtLeft + gl_FragCoord.x * uColPerPx;
  float binF = mix(uYMin, uYMax, vY) * uBins - 1.0;
  int col = int(floor(colF + 0.5));
  int bin = int(floor(binF + 0.5));
  if (col < 0 || bin < 0 || col >= int(uCols) || bin >= int(uBins)) {
    discard;
  }
  float value = texelFetch(uGrid, ivec2(bin, col), 0).r;
  if (isMissing(value)) {
    discard;
  }
  float span = max(uDbMax - uDbMin, 1e-6);
  float t = clamp((value - uDbMin) / span, 0.0, 1.0);
  fragColor = vec4(colormap(t), 1.0);
}`

/** Instanced screen-space polyline segments (replaces `gl.LINE_STRIP`). */
export const SEGMENT_VS = `#version 300 es
layout(location = 0) in vec2 aCorner;
layout(location = 1) in vec2 aP0;
layout(location = 2) in vec2 aP1;
uniform float uOrigin;
uniform float uScale;
uniform float uYMin;
uniform float uYMax;
uniform float uBottom;
uniform float uTop;
uniform vec2 uViewport;
uniform float uHalfWidthPx;
${NON_FINITE_GLSL}
${EXPAND_SEGMENT_GLSL}
void main() {
  if (isNonFinite(aP0.x) || isNonFinite(aP0.y) || isNonFinite(aP1.x) || isNonFinite(aP1.y)) {
    gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
    return;
  }
  float span = max(uYMax - uYMin, 1e-12);
  vec2 p0 = vec2(uOrigin + aP0.x * uScale, mix(uBottom, uTop, (aP0.y - uYMin) / span));
  vec2 p1 = vec2(uOrigin + aP1.x * uScale, mix(uBottom, uTop, (aP1.y - uYMin) / span));
  gl_Position = expandSegment(p0, p1, aCorner, uViewport, uHalfWidthPx);
}`

/** Instanced screen-space segments for spectra (optional log10 X) and particle motion. */
export const XY_SEGMENT_VS = `#version 300 es
layout(location = 0) in vec2 aCorner;
layout(location = 1) in vec2 aP0;
layout(location = 2) in vec2 aP1;
uniform float uXMin;
uniform float uXMax;
uniform float uYMin;
uniform float uYMax;
uniform float uXLog;
uniform vec4 uPlot;
uniform vec2 uViewport;
uniform float uHalfWidthPx;
${NON_FINITE_GLSL}
${EXPAND_SEGMENT_GLSL}
bool mapXyPoint(vec2 samplePt, out vec2 clipOut) {
  float xv = samplePt.x;
  float x0 = uXMin;
  float x1 = uXMax;
  if (uXLog > 0.5) {
    if (xv <= 0.0 || x0 <= 0.0 || x1 <= x0) {
      return false;
    }
    xv = log(xv) / log(10.0);
    x0 = log(x0) / log(10.0);
    x1 = log(x1) / log(10.0);
  }
  float xSpan = x1 - x0;
  float ySpan = uYMax - uYMin;
  if (!(abs(xSpan) > 1e-20) || !(abs(ySpan) > 1e-20) || isNonFinite(xv) || isNonFinite(samplePt.y)) {
    return false;
  }
  float fx = (xv - x0) / xSpan;
  float fy = (samplePt.y - uYMin) / ySpan;
  clipOut = vec2(mix(uPlot.x, uPlot.y, fx), mix(uPlot.z, uPlot.w, fy));
  return true;
}
void main() {
  vec2 p0;
  vec2 p1;
  if (!mapXyPoint(aP0, p0) || !mapXyPoint(aP1, p1)) {
    gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
    return;
  }
  gl_Position = expandSegment(p0, p1, aCorner, uViewport, uHalfWidthPx);
}`

export const COVER_VS = `#version 300 es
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

export const COVER_FS = `#version 300 es
precision highp float;
flat in float vKind;
uniform float uDpr;
// The page's tokens (plotInk): --muted-foreground, --danger, --dim.
uniform vec3 uHatch;
uniform vec3 uFailed;
uniform vec3 uGap;
out vec4 fragColor;
void main() {
  if (vKind > 1.5) {
    // Normalize stripe pitch to CSS pixels so loading hatch density is identical
    // across 100%, 125%, 150%, and 200% displays. The stripes stand still:
    // loading shows as the hatched gap shrinking with the data that really
    // arrives, never as motion keyed to the clock (docs/DESIGN.md, principle 7).
    float cssCoord = (gl_FragCoord.x + gl_FragCoord.y) / max(uDpr, 1.0);
    float stripe = fract(cssCoord * 0.08);
    float on = step(0.55, stripe);
    fragColor = vec4(uHatch, 0.05 + on * 0.10);
  } else if (vKind > 0.5) {
    fragColor = vec4(uFailed, 0.22);
  } else {
    fragColor = vec4(uGap, 0.16);
  }
}`

export const SOLID_VS = `#version 300 es
layout(location = 0) in vec2 aCorner;
uniform vec4 uRect;
void main() {
  gl_Position = vec4(mix(uRect.x, uRect.y, aCorner.x), mix(uRect.z, uRect.w, aCorner.y), 0.0, 1.0);
}`
