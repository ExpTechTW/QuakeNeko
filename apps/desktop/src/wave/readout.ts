import { useSyncExternalStore } from "react"

/**
 * The part of the cursor readout the store's `cursor { t, nslc }` cannot
 * carry: `Hz dB` under the pointer on a spectrogram row, `x y` on a spectra or
 * particle-motion row. The wave pane sets it on hover and clears it on leave;
 * the status bar can show it next to the time and row.
 */
let current: string | null = null
const listeners = new Set<() => void>()

export function setWaveReadout(text: string | null): void {
  if (text === current) {
    return
  }
  current = text
  for (const listener of listeners) {
    listener()
  }
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}

export function useWaveReadout(): string | null {
  return useSyncExternalStore(subscribe, () => current)
}
