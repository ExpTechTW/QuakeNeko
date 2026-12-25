import { useRef } from "react"

import { shareEqual } from "@/state/page.ts"

/**
 * `value` with every part that equals the last render's kept as it was
 * (`shareEqual`), so what depends on it runs only for a real change. For
 * JSON values.
 */
export function useShared<T>(value: T): T {
  const kept = useRef(value)
  kept.current = shareEqual(kept.current, value)
  return kept.current
}
