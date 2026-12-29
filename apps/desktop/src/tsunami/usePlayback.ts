import { useEffect, useState } from "react"

/** The least time a moment of the wave field stays, ms. */
const MOMENT_MS = 90

/**
 * Plays the moments of the wave field: the next one follows when the last is
 * on the map (`shownFrame`), so a slow read shows fewer, never none.
 */
export function usePlayback({
  frames,
  frame,
  ready,
  onFrame,
}: {
  frames: number
  frame: number
  /** The moment `frame` is drawn. */
  ready: boolean
  onFrame: (frame: number) => void
}): { playing: boolean; toggle: () => void; stop: () => void } {
  const [playing, setPlaying] = useState(false)
  useEffect(() => {
    if (!playing || !ready) {
      return undefined
    }
    if (frame >= frames - 1) {
      setPlaying(false)
      return undefined
    }
    const timer = window.setTimeout(() => onFrame(frame + 1), MOMENT_MS)
    return () => window.clearTimeout(timer)
  }, [playing, ready, frame, frames, onFrame])
  return {
    playing,
    toggle: () => {
      if (!playing && frame >= frames - 1) {
        onFrame(0)
      }
      setPlaying(!playing)
    },
    stop: () => setPlaying(false),
  }
}
