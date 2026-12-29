import { useCallback, useRef } from "react"

import type { TsunamiPrefill } from "@/engine/tsunami.ts"
import { useActions, useEngine } from "@/state/provider.tsx"

/**
 * Opens the tsunami window, or a tab of it filled from an event. Clicks while
 * it opens do nothing; when it cannot open, a dialog says why.
 */
export function useOpenTsunami(): (prefill?: TsunamiPrefill) => void {
  const engine = useEngine()
  const { openModal } = useActions()
  const opening = useRef(false)
  return useCallback(
    (prefill) => {
      if (opening.current) {
        return
      }
      opening.current = true
      engine.tsunami
        .open(prefill)
        .catch((error: unknown) =>
          openModal({
            kind: "tsunami_failed",
            reason: error instanceof Error ? error.message : String(error),
          })
        )
        .finally(() => {
          opening.current = false
        })
    },
    [engine, openModal]
  )
}
