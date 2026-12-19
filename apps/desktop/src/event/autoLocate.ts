import type { EventCommand, EventView } from "@/engine/client.ts"
import { hasStationTerms } from "@/event/panel.ts"

/**
 * How long the locate inputs must stay unchanged before the review desk
 * locates by itself (5 seconds). Every change starts the wait again, so a
 * quick series of pick edits locates once, 5 s after the last one.
 */
export const LOCATE_SETTLE_MS = 5_000

/**
 * Deterministic fingerprint of every input that affects `locate`:
 * current event id, solver model, station terms flag, and all associated picks.
 */
export function locateInputKey(
  event: EventView,
  model: string,
  stationTerms: boolean
): string {
  const pickSig = event.picks
    .map((p) => `${p.id}:${p.nslc}:${p.phase}:${p.time.toFixed(4)}:${p.weight}`)
    .sort()
    .join(",")
  const terms = hasStationTerms(model) && stationTerms ? "1" : "0"
  return `${event.current_id}|${model}|${terms}|${pickSig}`
}

/**
 * The global models an origin may be located in instead of the chosen one:
 * the engine tries AK135 beside every chosen model and keeps it when the
 * picks fit it better (`event.global_model`), and locates in AK135 alone
 * when the stations lie outside the chosen model's area
 * (`event.global_model_outside`); IASP91, the other bundled
 * global table, is what an origin saved by an earlier version may name.
 */
export const GLOBAL_MODELS: readonly string[] = ["AK135", "IASP91"]

/**
 * What the engine names each model an origin is located in (its
 * `velocity_model`; `qn_velocity::BundledModel::name`), by the model id
 * the page sends.
 */
const ENGINE_MODEL_NAMES: Readonly<Record<string, string>> = {
  taiwan_h14_1d: "Taiwan H14 1-D",
  taiwan_1d: "Taiwan 1-D",
  swarm_default: "Swarm default",
  tw_ps_h14: "TW-PS-H14 3-D",
}

/** Appended to the name when station terms were applied (`qn_velocity::terms`). */
const TERMS_SUFFIX = " + station terms"

/**
 * Whether an origin located in `originModel` (its `velocity_model`) is what
 * locating with `model` and `stationTerms` (already effective) gives: the
 * model id itself, the engine's name for it (with ` + station terms` when
 * they apply), or a global model (`GLOBAL_MODELS`) — the engine's own
 * stand-in for whichever model is chosen when the picks fit it better, so
 * the choice does not change it.
 */
export function locatedWith(
  originModel: string,
  model: string,
  stationTerms: boolean
): boolean {
  if (GLOBAL_MODELS.includes(originModel) || originModel === model) {
    return true
  }
  const name = ENGINE_MODEL_NAMES[model]
  return (
    name !== undefined &&
    originModel === (stationTerms ? `${name}${TERMS_SUFFIX}` : name)
  )
}

/**
 * True when Manual mode should automatically trigger `locate` for `event`.
 * Avoids re-running on already-located clean events or retrying unchanged inputs
 * after a failed locate attempt.
 */
export function shouldAutoLocate(
  event: EventView | null,
  model: string,
  stationTerms: boolean,
  lastAttemptKey: string | null
): { run: false } | { run: true; key: string; stationTerms: boolean } {
  if (!event || event.pending !== null || event.prerequisites.locate !== null) {
    return { run: false }
  }
  const effectiveTerms = hasStationTerms(model) && stationTerms
  const solverChanged =
    event.origin !== null &&
    !locatedWith(event.origin.velocity_model, model, effectiveTerms)
  const needsLocate =
    event.origin === null || event.origin_stale || solverChanged
  if (!needsLocate) {
    return { run: false }
  }
  const key = locateInputKey(event, model, effectiveTerms)
  if (key === lastAttemptKey) {
    return { run: false }
  }
  return { run: true, key, stationTerms: effectiveTerms }
}

/**
 * The window's automatic locate: the settle timer the hook (`useAutoLocate`,
 * mounted once by the app) starts, and the deadline the stale banner counts
 * down to. One per window, like the alert queue (`src/monitor/banner.ts`).
 */
export interface AutoLocateStore {
  /** When the waiting locate is sent (`performance.now()` ms), or null when none waits. */
  deadline(): number | null
  /** The inputs (`locateInputKey`) of the last locate sent, by the timer or 重新定位. */
  lastAttemptKey(): string | null
  /**
   * Waits for the inputs `key` to settle, then calls `fire`. A new key starts
   * the wait again (`LOCATE_SETTLE_MS`); the waiting key keeps its deadline
   * and takes the newer `fire`. At the deadline the key is recorded as
   * attempted before `fire` runs.
   */
  settle(key: string, fire: () => void): void
  /** Stops the waiting timer, if any. Records nothing. */
  cancel(): void
  /** A locate of `key` was sent now: stops the timer and records `key`. */
  attempted(key: string): void
  subscribe(listener: () => void): () => void
}

export function createAutoLocateStore(): AutoLocateStore {
  let deadline: number | null = null
  let waitingKey: string | null = null
  let lastAttempt: string | null = null
  let timer: ReturnType<typeof setTimeout> | null = null
  let fireNext: () => void = () => undefined
  const listeners = new Set<() => void>()

  const setDeadline = (next: number | null) => {
    if (next === deadline) {
      return
    }
    deadline = next
    for (const listener of listeners) {
      listener()
    }
  }
  const stop = () => {
    if (timer !== null) {
      clearTimeout(timer)
      timer = null
    }
    waitingKey = null
  }

  return {
    deadline: () => deadline,
    lastAttemptKey: () => lastAttempt,
    settle(key, fire) {
      fireNext = fire
      if (timer !== null && waitingKey === key) {
        return
      }
      stop()
      waitingKey = key
      timer = setTimeout(() => {
        timer = null
        waitingKey = null
        lastAttempt = key
        setDeadline(null)
        fireNext()
      }, LOCATE_SETTLE_MS)
      setDeadline(performance.now() + LOCATE_SETTLE_MS)
    },
    cancel() {
      stop()
      setDeadline(null)
    },
    attempted(key) {
      stop()
      lastAttempt = key
      setDeadline(null)
    },
    subscribe(listener) {
      listeners.add(listener)
      return () => {
        listeners.delete(listener)
      }
    },
  }
}

/**
 * This window's automatic locate. The hook fills it and the stale banner
 * (in 4 定位, which mounts again when it unfolds) reads it, so the countdown
 * outlives a remount; 重新定位 cancels it.
 */
export const autoLocateStore: AutoLocateStore = createAutoLocateStore()

/** What `useAutoLocate` reads on every change. */
export interface AutoLocateInputs {
  /** Manual mode with the engine's `locate` settings in (config `ready`). */
  active: boolean
  event: EventView | null
  model: string
  stationTerms: boolean
}

/**
 * One step of the automatic locate, run on every change of its inputs.
 * When a locate is due (`shouldAutoLocate`), its inputs settle first
 * (`store.settle`): `send` gets the `locate` command `LOCATE_SETTLE_MS` after
 * the last change. Otherwise, a running job included, nothing waits.
 */
export function driveAutoLocate(
  store: AutoLocateStore,
  inputs: AutoLocateInputs,
  send: (cmd: EventCommand) => void
): void {
  if (!inputs.active) {
    store.cancel()
    return
  }
  const decision = shouldAutoLocate(
    inputs.event,
    inputs.model,
    inputs.stationTerms,
    store.lastAttemptKey()
  )
  if (!decision.run) {
    store.cancel()
    return
  }
  const { model } = inputs
  store.settle(decision.key, () =>
    send({ type: "locate", model, station_terms: decision.stationTerms })
  )
}

/**
 * 重新定位: locates `event` now with the given settings, cancels the waiting
 * automatic locate, and records the inputs so it does not locate them again.
 */
export function locateNow(
  store: AutoLocateStore,
  event: EventView,
  model: string,
  stationTerms: boolean,
  send: (cmd: EventCommand) => void
): void {
  const terms = hasStationTerms(model) && stationTerms
  store.attempted(locateInputKey(event, model, terms))
  send({ type: "locate", model, station_terms: terms })
}

/**
 * Whole seconds left until `deadline`, rounded up: what the banner shows.
 * At least 1 while the locate still waits (a timer may run a little late).
 */
export function secondsLeft(deadline: number, now: number): number {
  return Math.max(1, Math.ceil((deadline - now) / 1000))
}

/**
 * Milliseconds from `now` until `secondsLeft` next changes: the countdown
 * redraws then, once per second and in step with the deadline.
 */
export function nextTickMs(deadline: number, now: number): number {
  const left = deadline - now
  if (left <= 0) {
    return 1000
  }
  const rest = left % 1000
  return rest === 0 ? 1000 : rest
}
