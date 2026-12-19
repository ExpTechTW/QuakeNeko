/**
 * Seismic intensity scales' colours, in one place: the map's intensity
 * mode, the analysis window and its share image all draw from here, so a
 * level looks the same everywhere.
 *
 * The 10-step scale (CWA 2020 and JMA share the steps 0, 1, 2, 3, 4, 5-, 5+,
 * 6-, 6+, 7) and the JMA long-period ground-motion classes use the TREM
 * palette (TREM-Lite `globals.css` / `constants.ts`); the CWA pre-2020
 * classes 0–7 borrow the 10-step colours. MMI and CSIS (I–XII) use the
 * USGS ShakeMap MMI colours.
 */

export interface ScaleStyle {
  /** Fill. */
  bg: string
  /** Text drawn on the fill. */
  fg: string
}

/** The 10-step scale's labels, as the engine sends them (`qn_dsp::intensity::INTENSITY_LEVELS`). */
export const INTENSITY_STEPS = [
  "0",
  "1",
  "2",
  "3",
  "4",
  "5-",
  "5+",
  "6-",
  "6+",
  "7",
] as const

export type IntensityStep = (typeof INTENSITY_STEPS)[number]

/** TREM palette, index = step. */
const STEP_STYLES: readonly ScaleStyle[] = [
  { bg: "#202020", fg: "#ffffff" },
  { bg: "#003264", fg: "#ffffff" },
  { bg: "#0064c8", fg: "#ffffff" },
  { bg: "#1e9632", fg: "#ffffff" },
  { bg: "#ffc800", fg: "#000000" },
  { bg: "#ff9600", fg: "#000000" },
  { bg: "#ff6400", fg: "#000000" },
  { bg: "#ff0000", fg: "#ffffff" },
  { bg: "#c00000", fg: "#ffffff" },
  { bg: "#9600c8", fg: "#ffffff" },
]

/** JMA long-period ground-motion classes 1–4 (TREM); class 0 is step 0's colour. */
const LPGM_STYLES: readonly ScaleStyle[] = [
  STEP_STYLES[0] as ScaleStyle,
  { bg: "#0040ff", fg: "#ffffff" },
  { bg: "#ffe600", fg: "#000000" },
  { bg: "#ff2800", fg: "#ffffff" },
  { bg: "#a50021", fg: "#ffffff" },
]

/** USGS ShakeMap MMI colours, index = level (0 unused, 1 = I … 12 = XII). */
const ROMAN_STYLES: readonly ScaleStyle[] = [
  { bg: "#ffffff", fg: "#000000" },
  { bg: "#ffffff", fg: "#000000" },
  { bg: "#bfccff", fg: "#000000" },
  { bg: "#bfccff", fg: "#000000" },
  { bg: "#a0e6ff", fg: "#000000" },
  { bg: "#80ffff", fg: "#000000" },
  { bg: "#7aff93", fg: "#000000" },
  { bg: "#ffff00", fg: "#000000" },
  { bg: "#ffc800", fg: "#000000" },
  { bg: "#ff9100", fg: "#000000" },
  { bg: "#ff0000", fg: "#ffffff" },
  { bg: "#c80000", fg: "#ffffff" },
  { bg: "#800000", fg: "#ffffff" },
]

/**
 * A station that measured something but stays below the scale's first
 * step (instrumental intensity above 0, under step 1): a grey dot, so felt
 * and not-felt stay apart while the map still shows where data exists.
 */
export const BELOW_SCALE_STYLE: ScaleStyle = { bg: "#8a8f98", fg: "#000000" }

/** The step's index (0–9) for an engine label, or null when it is not one. */
export function intensityStepIndex(label: string): number | null {
  const i = (INTENSITY_STEPS as readonly string[]).indexOf(label.trim())
  return i >= 0 ? i : null
}

/** The 10-step scale's colours for an engine label; unknown labels get step 0's. */
export function intensityStepStyle(label: string): ScaleStyle {
  return STEP_STYLES[intensityStepIndex(label) ?? 0] as ScaleStyle
}

/**
 * The 10-step label each CWA pre-2020 class (0–7) is coloured as: 5 is the
 * new scale's 5-, 6 its 6- (the old 5 and 6 start where the new 5- and 6-
 * do on PGA).
 */
export const CWA_OLD_STEPS: readonly IntensityStep[] = [
  "0",
  "1",
  "2",
  "3",
  "4",
  "5-",
  "6-",
  "7",
]

/** CWA pre-2020 class 0–7 colours (rounded, clamped): the 10-step palette's. */
export function cwaOldStyle(cls: number): ScaleStyle {
  const i = Number.isFinite(cls) ? Math.min(7, Math.max(0, Math.round(cls))) : 0
  return intensityStepStyle(CWA_OLD_STEPS[i] ?? "0")
}

/** JMA long-period ground-motion class 0–4 colours (clamped). */
export function lpgmClassStyle(cls: number): ScaleStyle {
  const i = Number.isFinite(cls) ? Math.min(4, Math.max(0, Math.round(cls))) : 0
  return LPGM_STYLES[i] as ScaleStyle
}

/** MMI / CSIS level 1–12 colours (clamped). */
export function romanLevelStyle(level: number): ScaleStyle {
  const i = Number.isFinite(level)
    ? Math.min(12, Math.max(1, Math.round(level)))
    : 1
  return ROMAN_STYLES[i] as ScaleStyle
}

/** WCAG relative luminance of `#rgb` / `#rrggbb`; null for anything else. */
function luminance(color: string): number | null {
  const hex = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(color.trim())?.[1]
  if (!hex) {
    return null
  }
  const full =
    hex.length === 3
      ? hex
          .split("")
          .map((c) => c + c)
          .join("")
      : hex
  const channel = (i: number) => {
    const c = parseInt(full.slice(i, i + 2), 16) / 255
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4
  }
  return 0.2126 * channel(0) + 0.7152 * channel(2) + 0.0722 * channel(4)
}

/** The 1.5 px ring a low-contrast class mark gets (docs/CHARTS.md section 1.3). */
export const SCALE_RING = { widthPx: 1.5, alpha: 0.6 } as const

/**
 * Whether a class colour `fill` drawn on `surface` (both `#rrggbb`) is below
 * 3:1 there, so its mark gets {@link SCALE_RING} in `--foreground`
 * (docs/CHARTS.md section 1.3): CWA 0 on the dark panel, the pale MMI
 * levels on the light one. The class colour itself never changes.
 */
export function scaleNeedsRing(fill: string, surface: string): boolean {
  const a = luminance(fill)
  const b = luminance(surface)
  if (a === null || b === null) {
    return false
  }
  const ratio = (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05)
  return ratio < 3
}
