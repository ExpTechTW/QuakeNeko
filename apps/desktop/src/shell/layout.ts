import { useEffect, useState } from "react"

/**
 * Below either threshold there is not enough room for LeftPanel (map/channels),
 * RightColumn (locate/events), and a readable waveform plot, so the shell
 * collapses into a clean full-window waveform monitor.
 */
export const COMPACT_MIN_WIDTH = 900
export const COMPACT_MIN_HEIGHT = 440

export function isCompactViewport(width: number, height: number): boolean {
  return (
    width > 0 &&
    height > 0 &&
    (width < COMPACT_MIN_WIDTH || height < COMPACT_MIN_HEIGHT)
  )
}

function readCompact(): boolean {
  if (typeof window === "undefined") {
    return false
  }
  return isCompactViewport(window.innerWidth, window.innerHeight)
}

export function useCompactViewport(): boolean {
  const [compact, setCompact] = useState(readCompact)
  useEffect(() => {
    const update = () => setCompact(readCompact())
    update()
    window.addEventListener("resize", update)
    return () => window.removeEventListener("resize", update)
  }, [])
  return compact
}
