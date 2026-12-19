import css from "@/index.css?raw"

/**
 * The semantic type sizes for text the page draws itself (canvas labels, a
 * map marker's inline style): the same CSS variables `text-ui-lg`,
 * `text-ui`, `text-ui-sm` and `text-micro` read (`src/index.css`,
 * docs/UI_REDESIGN.md sections 4 and 5), so that text follows the density.
 */
export type UiFontSize = "lg" | "ui" | "sm" | "micro"

/** The CSS variable behind each size. */
export const UI_FONT_VARIABLE: Record<UiFontSize, `--${string}`> = {
  lg: "--ui-font-lg",
  ui: "--ui-font",
  sm: "--ui-font-sm",
  micro: "--ui-font-micro",
}

/**
 * Compact density's sizes, for when no stylesheet answers (tests, a canvas
 * drawn before the page's CSS applies). A vitest keeps them equal to
 * `src/index.css`.
 */
export const UI_FONT_FALLBACK_PX: Record<UiFontSize, number> = {
  lg: 13,
  ui: 12,
  sm: 11,
  micro: 10,
}

/** `var(--ui-font-…)`, for an element's inline `font-size`. */
export function uiFontVar(size: UiFontSize): string {
  return `var(${UI_FONT_VARIABLE[size]})`
}

/** The size in CSS pixels now, read from the root's computed style. */
export function uiFontPx(size: UiFontSize): number {
  if (
    typeof document === "undefined" ||
    typeof getComputedStyle !== "function"
  ) {
    return UI_FONT_FALLBACK_PX[size]
  }
  const raw = getComputedStyle(document.documentElement).getPropertyValue(
    UI_FONT_VARIABLE[size]
  )
  const px = Number.parseFloat(raw)
  return Number.isFinite(px) && px > 0 ? px : UI_FONT_FALLBACK_PX[size]
}

/** A canvas `font` string at a semantic size: `[weight ]<px>px <family>`. */
export function canvasFont(
  size: UiFontSize,
  family: string,
  weight?: number
): string {
  const px = uiFontPx(size)
  return weight === undefined
    ? `${px}px ${family}`
    : `${weight} ${px}px ${family}`
}

/** The two families of `src/index.css` (`--font-sans`, `--font-mono`). */
export type FontKind = "sans" | "mono"

/** What a family falls back to when the stylesheet does not declare it. */
const FAMILY_FALLBACK: Record<FontKind, string> = {
  sans: "sans-serif",
  mono: "monospace",
}

/**
 * `--font-<kind>` as declared in `source` (the stylesheet's text), for a
 * canvas `font`: a canvas cannot read `var()`, so canvas text takes the
 * stack itself, from the one place the page's text takes it.
 */
export function parseFontStack(source: string, kind: FontKind): string {
  const text = source.replace(/\/\*[\s\S]*?\*\//g, "")
  const match = new RegExp(`--font-${kind}\\s*:\\s*([^;]+);`).exec(text)
  return match?.[1]?.trim() || FAMILY_FALLBACK[kind]
}

const STACKS: Record<FontKind, string> = {
  sans: parseFontStack(css, "sans"),
  mono: parseFontStack(css, "mono"),
}

/**
 * The page's font stack for canvas text: `--font-sans` for text,
 * `--font-mono` for tick labels and numbers that align (docs/CHARTS.md
 * section 1). Pass it to {@link canvasFont}.
 */
export function fontStack(kind: FontKind): string {
  return STACKS[kind]
}
