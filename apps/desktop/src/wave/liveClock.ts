/**
 * When a live plot has to be drawn again. Its left edge moves with the clock,
 * but the image only changes when the edge snaps to the next device pixel
 * (`livePixel`): about 4 times a second at the default span. Between two
 * steps nothing runs, no timer and no animation frame, because each animation
 * frame costs a whole rendering update of the page even when it draws nothing.
 */

/**
 * A step due within this many milliseconds (two refreshes of a 60 Hz display)
 * is waited for one animation frame at a time: a timer that fires late would
 * miss its refresh, and a short window steps faster than the display anyway.
 */
export const FRAME_WAIT_MS = 34

/**
 * Milliseconds until a live edge, at `left` now, snaps to the pixel after
 * `drawn` (a `livePixel`); zero or less when it already has. Infinity without
 * a pixel grid: then nothing steps.
 */
export function msToNextPixel(
  drawn: number,
  left: number,
  span: number,
  devicePx: number
): number {
  if (!(span > 0) || !(devicePx > 0)) {
    return Number.POSITIVE_INFINITY
  }
  return ((drawn + 0.5) * (span / devicePx) - left) * 1000
}

export interface StepClock {
  /** Sets the next wake-up from the time left now, in place of the last one. */
  arm(): void
  stop(): void
}

/**
 * Calls `step` in an animation frame once `waitMs()` is used up. `step` draws,
 * and whoever draws calls `arm` for the next step. The time left is asked for
 * again at each wake-up, so a timer that fires early waits on and one that
 * fires late steps at the next refresh. `waitMs` gives Infinity (or NaN) when
 * nothing is to come: the clock stands until it is armed again.
 */
export function stepClock(waitMs: () => number, step: () => void): StepClock {
  let timer: ReturnType<typeof setTimeout> | undefined
  let raf = 0
  const stop = () => {
    clearTimeout(timer)
    cancelAnimationFrame(raf)
  }
  const arm = () => {
    stop()
    const wait = waitMs()
    if (wait <= FRAME_WAIT_MS) {
      raf = requestAnimationFrame(() => {
        if (waitMs() <= 0) {
          step()
        } else {
          arm()
        }
      })
    } else if (wait < Number.POSITIVE_INFINITY) {
      timer = setTimeout(arm, wait)
    }
  }
  return { arm, stop }
}
