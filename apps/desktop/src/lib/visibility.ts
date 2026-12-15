import { useSyncExternalStore } from "react"

/**
 * Page visibility. The window keeps monitoring while minimised or in the
 * tray (`backgroundThrottling` is off), so timers and redraws that only feed
 * the screen stop on their own while the page is hidden.
 */

/** False only while the page is hidden; true without a document. */
export function isDocumentVisible(): boolean {
  return (
    typeof document === "undefined" || document.visibilityState !== "hidden"
  )
}

/** Calls `onChange` on every visibility change. Returns the unsubscribe. */
export function subscribeVisibility(onChange: () => void): () => void {
  if (typeof document === "undefined") {
    return () => {}
  }
  document.addEventListener("visibilitychange", onChange)
  return () => document.removeEventListener("visibilitychange", onChange)
}

/** Whether the page is visible; the component renders again when it changes. */
export function useDocumentVisible(): boolean {
  return useSyncExternalStore(
    subscribeVisibility,
    isDocumentVisible,
    isDocumentVisible
  )
}

/**
 * `setInterval(tick, ms)` that only runs while the page is visible. Hiding
 * the page stops the timer; showing it calls `tick` once at once and starts
 * the timer again. Returns the function that stops it for good.
 */
export function visibleInterval(tick: () => void, ms: number): () => void {
  let timer: ReturnType<typeof setInterval> | null = null
  const start = () => {
    if (timer === null) {
      timer = setInterval(tick, ms)
    }
  }
  const pause = () => {
    if (timer !== null) {
      clearInterval(timer)
      timer = null
    }
  }
  const unsubscribe = subscribeVisibility(() => {
    if (!isDocumentVisible()) {
      pause()
    } else if (timer === null) {
      tick()
      start()
    }
  })
  if (isDocumentVisible()) {
    start()
  }
  return () => {
    unsubscribe()
    pause()
  }
}
