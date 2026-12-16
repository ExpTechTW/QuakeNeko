import { useMemo, useSyncExternalStore } from "react"

import type { DisplaySettings } from "@/engine/client.ts"

/**
 * Density modes (docs/UI_REDESIGN.md section 5): `display.density` from the
 * engine's store, put on the root of every window as `data-density` by
 * `ThemeProvider`. `src/index.css` sizes the interface from it with CSS
 * variables: the type scale (`--ui-font-*`), `--control-h`, `--toolbar-h`,
 * `--list-row`, `--label-col` and `--row-min`. Elements use the variables;
 * code that needs a number (row layout, text fitting) reads them here, again
 * whenever the density changes.
 */

export type Density = DisplaySettings["density"]

/** Smallest first. */
export const DENSITIES: readonly Density[] = ["compact", "standard", "spacious"]

/** The attribute `ThemeProvider` puts on the root. */
export const DENSITY_ATTRIBUTE = "data-density"

/** A `data-density` value as a density: compact when missing or unknown. */
export function densityOf(value: string | null | undefined): Density {
  return DENSITIES.includes(value as Density) ? (value as Density) : "compact"
}

/**
 * A custom property's text (`"112px"`, `" 48px "`, `"13"`) as CSS pixels;
 * `fallback` when it is not a finite, positive px length.
 */
export function parsePx(
  text: string | null | undefined,
  fallback: number
): number {
  const match = /^\s*(-?\d+(?:\.\d+)?)\s*(px)?\s*$/.exec(text ?? "")
  const value = match ? Number(match[1]) : Number.NaN
  return Number.isFinite(value) && value > 0 ? value : fallback
}

function rootElement(): HTMLElement | null {
  return typeof document === "undefined" ? null : document.documentElement
}

/** The root's density now. */
export function documentDensity(): Density {
  return densityOf(rootElement()?.getAttribute(DENSITY_ATTRIBUTE))
}

/** `--name` on the root now, in CSS pixels (`fallback` outside a page). */
export function rootPx(name: `--${string}`, fallback: number): number {
  const root = rootElement()
  if (!root || typeof getComputedStyle !== "function") {
    return fallback
  }
  return parsePx(getComputedStyle(root).getPropertyValue(name), fallback)
}

function subscribeDensity(onChange: () => void): () => void {
  const root = rootElement()
  if (!root || typeof MutationObserver === "undefined") {
    return () => {}
  }
  const observer = new MutationObserver(onChange)
  observer.observe(root, {
    attributes: true,
    attributeFilter: [DENSITY_ATTRIBUTE],
  })
  return () => observer.disconnect()
}

/**
 * The density the root shows. It follows the attribute, not the setting, so
 * whatever reads the variables after a change reads the new values.
 */
export function useDocumentDensity(): Density {
  return useSyncExternalStore(
    subscribeDensity,
    documentDensity,
    () => "compact"
  )
}

/** `--name` on the root in CSS pixels, read again when the density changes. */
export function useRootPx(name: `--${string}`, fallback: number): number {
  const density = useDocumentDensity()
  // `density` is not read inside: it is when the value changes.
  return useMemo(() => rootPx(name, fallback), [name, fallback, density])
}
