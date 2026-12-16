import css from "@/index.css?raw"

/**
 * The page's colour tokens (`src/index.css`) as concrete colours, for what
 * CSS cannot style: MapLibre paint, canvas 2D and WebGL. The values come from
 * the stylesheet itself, so they cannot drift from it, and are looked up by
 * theme: a caller passes the theme it draws for and asks again when the theme
 * changes. A page element uses `var(--token)` or the Tailwind class instead.
 */

export type ThemeName = "dark" | "light"

export type Rgba = [number, number, number, number]

/** `--name` → value, aliases resolved. */
export type TokenTable = Readonly<Record<string, string>>

/** The custom properties declared directly in the rule whose selector is `selector`. */
function declarations(source: string, selector: RegExp): Map<string, string> {
  const found = selector.exec(source)
  const out = new Map<string, string>()
  if (!found) {
    return out
  }
  const open = source.indexOf("{", found.index)
  const close = source.indexOf("}", open)
  if (open < 0 || close < 0) {
    return out
  }
  const body = source.slice(open + 1, close)
  for (const match of body.matchAll(/(--[\w-]+)\s*:\s*([^;]+);/g)) {
    out.set(match[1]!, match[2]!.trim())
  }
  return out
}

/** Substitutes `var(--x)` until none is left; an unknown or circular one stays as written. */
function resolve(values: Map<string, string>): Record<string, string> {
  const out: Record<string, string> = {}
  const visit = (name: string, seen: Set<string>): string => {
    const raw = values.get(name)
    if (raw === undefined) {
      return `var(${name})`
    }
    return raw.replace(/var\(\s*(--[\w-]+)\s*\)/g, (whole, inner: string) => {
      if (seen.has(inner)) {
        return whole
      }
      return visit(inner, new Set([...seen, inner]))
    })
  }
  for (const name of values.keys()) {
    out[name] = visit(name, new Set([name]))
  }
  return out
}

/**
 * Both themes' tokens from the stylesheet's text: dark is `:root, .dark`,
 * light is `.light`, each with every `var()` alias resolved.
 */
export function parseThemeTokens(
  source: string
): Record<ThemeName, TokenTable> {
  const text = source.replace(/\/\*[\s\S]*?\*\//g, "")
  return {
    dark: resolve(declarations(text, /(^|\n):root,\s*\n?\s*\.dark\s*\{/)),
    light: resolve(declarations(text, /(^|\n)\.light\s*\{/)),
  }
}

const TOKENS = parseThemeTokens(css)

/** Every token of `theme`, aliases resolved. */
export function themeTokens(theme: ThemeName): TokenTable {
  return TOKENS[theme]
}

/** `--name` in `theme` as written in the stylesheet (`#rrggbb`), aliases resolved. */
export function token(theme: ThemeName, name: `--${string}`): string {
  const value = TOKENS[theme][name]
  if (value === undefined) {
    throw new Error(`unknown colour token ${name}`)
  }
  return value
}

/** `#rgb` or `#rrggbb` as RGBA in 0–1; null for anything else. */
export function hexRgba(value: string): Rgba | null {
  const hex = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(value.trim())?.[1]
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
  return [
    parseInt(full.slice(0, 2), 16) / 255,
    parseInt(full.slice(2, 4), 16) / 255,
    parseInt(full.slice(4, 6), 16) / 255,
    1,
  ]
}

/** `--name` in `theme` as RGBA in 0–1, for WebGL. */
export function tokenRgba(theme: ThemeName, name: `--${string}`): Rgba {
  const rgba = hexRgba(token(theme, name))
  if (!rgba) {
    throw new Error(`colour token ${name} is not a hex colour`)
  }
  return rgba
}

/**
 * `--name` in `theme` for a canvas: as written (`#rrggbb`), or
 * `rgba(r, g, b, alpha)` when `alpha` is below 1.
 */
export function tokenCss(
  theme: ThemeName,
  name: `--${string}`,
  alpha = 1
): string {
  if (alpha >= 1) {
    return token(theme, name)
  }
  const [r, g, b] = tokenRgba(theme, name)
  const byte = (value: number) => Math.round(value * 255)
  return `rgba(${byte(r)}, ${byte(g)}, ${byte(b)}, ${Math.max(0, alpha)})`
}

/** The theme the page shows now (the class `ThemeProvider` puts on the root). */
export function documentTheme(): ThemeName {
  return typeof document !== "undefined" &&
    document.documentElement.classList.contains("light")
    ? "light"
    : "dark"
}
