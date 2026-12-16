import * as React from "react"

import type { GeneralSettings } from "@/engine/client.ts"
import { useGeneral } from "@/state/config.ts"
import { useSetGeneral } from "@/state/prefs.ts"

export type Theme = GeneralSettings["theme"]
/** The theme the page shows: `system` resolved to the OS's light or dark. */
export type ResolvedTheme = "dark" | "light"

const COLOR_SCHEME_QUERY = "(prefers-color-scheme: dark)"

function getSystemTheme(): ResolvedTheme {
  if (window.matchMedia(COLOR_SCHEME_QUERY).matches) {
    return "dark"
  }

  return "light"
}

function subscribeSystemTheme(onChange: () => void): () => void {
  const mediaQuery = window.matchMedia(COLOR_SCHEME_QUERY)
  mediaQuery.addEventListener("change", onChange)
  return () => mediaQuery.removeEventListener("change", onChange)
}

/** `general.theme` with `system` resolved to the OS's light or dark. */
export function resolveTheme(
  theme: Theme,
  system: ResolvedTheme
): ResolvedTheme {
  return theme === "system" ? system : theme
}

/**
 * The effective theme, light or dark: `general.theme` from the engine's
 * store, with `system` following the OS. The component renders again when
 * either changes. Every "is it dark?" check reads this.
 */
export function useResolvedTheme(): ResolvedTheme {
  const { theme } = useGeneral()
  const system = React.useSyncExternalStore(
    subscribeSystemTheme,
    getSystemTheme,
    getSystemTheme
  )
  return resolveTheme(theme, system)
}

function disableTransitionsTemporarily() {
  const style = document.createElement("style")
  style.appendChild(
    document.createTextNode(
      "*,*::before,*::after{-webkit-transition:none!important;transition:none!important}"
    )
  )
  document.head.appendChild(style)

  return () => {
    window.getComputedStyle(document.body)
    requestAnimationFrame(() => {
      requestAnimationFrame(() => {
        style.remove()
      })
    })
  }
}

function applyTheme(resolvedTheme: ResolvedTheme) {
  const root = document.documentElement
  const restoreTransitions = disableTransitionsTemporarily()

  root.classList.remove("light", "dark")
  root.classList.add(resolvedTheme)

  restoreTransitions()
}

/**
 * Puts the theme class on the document: `general.theme` from the engine's
 * store, shared by every window (docs/STATE.md P18), or the boot cache's
 * until the store's view arrives. `system` follows the OS while it is set.
 */
export function ThemeProvider({ children }: { children: React.ReactNode }) {
  const resolvedTheme = useResolvedTheme()

  React.useEffect(() => {
    applyTheme(resolvedTheme)
  }, [resolvedTheme])

  return <>{children}</>
}

/** The theme, and a setter that stores it for every window. */
export function useTheme(): {
  theme: Theme
  setTheme: (theme: Theme) => void
} {
  const { theme } = useGeneral()
  const setGeneral = useSetGeneral()
  return React.useMemo(
    () => ({
      theme,
      setTheme: (next: Theme) => setGeneral({ theme: next }),
    }),
    [theme, setGeneral]
  )
}
