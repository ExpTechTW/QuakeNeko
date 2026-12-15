import * as React from "react"

import type { GeneralSettings } from "@/engine/client.ts"
import { useGeneral } from "@/state/config.ts"
import { useSetGeneral } from "@/state/prefs.ts"

export type Theme = GeneralSettings["theme"]
type ResolvedTheme = "dark" | "light"

const COLOR_SCHEME_QUERY = "(prefers-color-scheme: dark)"

function getSystemTheme(): ResolvedTheme {
  if (window.matchMedia(COLOR_SCHEME_QUERY).matches) {
    return "dark"
  }

  return "light"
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

function applyTheme(theme: Theme) {
  const root = document.documentElement
  const resolvedTheme = theme === "system" ? getSystemTheme() : theme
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
  const { theme } = useGeneral()

  React.useEffect(() => {
    applyTheme(theme)

    if (theme !== "system") {
      return undefined
    }

    const mediaQuery = window.matchMedia(COLOR_SCHEME_QUERY)
    const handleChange = () => {
      applyTheme("system")
    }

    mediaQuery.addEventListener("change", handleChange)

    return () => {
      mediaQuery.removeEventListener("change", handleChange)
    }
  }, [theme])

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
