import { useEffect, useSyncExternalStore } from "react"
import { Channel, invoke } from "@tauri-apps/api/core"
import { listen } from "@tauri-apps/api/event"

export type UpdateStatus =
  | "idle"
  | "checking"
  | "downloading"
  | "up_to_date"
  | "staged"
  | "error"

export interface UpdateProgress {
  downloaded: number
  total: number | null
}

export interface UpdaterSnapshot {
  supported: boolean
  stagedVersion: string | null
  status: UpdateStatus
  progress: UpdateProgress | null
  error: string | null
}

type CheckResult =
  | { status: "upToDate"; current: string }
  | { status: "staged"; version: string }

/**
 * Turns a stamped semver into the human label (`version.rs` mirrors this):
 *   26.1.0        -> 26.1
 *   26.1.2        -> 26.1.2
 *   26.1.0-26w50a -> 26w50a
 */
export function versionLabel(version: string): string {
  const trimmed = version.trim()
  const core = trimmed.split("+")[0] ?? trimmed
  const dash = core.indexOf("-")
  const base = dash >= 0 ? core.slice(0, dash) : core
  const pre = dash >= 0 ? core.slice(dash + 1) : ""
  const parts = base.split(".")
  if (parts.length !== 3 || !parts.every((part) => /^\d+$/.test(part))) {
    return trimmed
  }
  if (pre.length > 0) {
    return pre
  }
  return parts[2] === "0" ? `${parts[0]}.${parts[1]}` : base
}

function inTauri(): boolean {
  return (
    typeof window !== "undefined" &&
    "__TAURI_INTERNALS__" in
      (window as unknown as Record<string, unknown>)
  )
}

const listeners = new Set<() => void>()
let state: UpdaterSnapshot = {
  supported: false,
  stagedVersion: null,
  status: "idle",
  progress: null,
  error: null,
}
let initialized = false

function emit(): void {
  for (const listener of listeners) {
    listener()
  }
}

function setState(patch: Partial<UpdaterSnapshot>): void {
  state = { ...state, ...patch }
  emit()
}

function ensureInit(): void {
  if (initialized) {
    return
  }
  initialized = true
  const supported = inTauri()
  if (!supported) {
    return
  }
  setState({ supported: true })
  void invoke<string | null>("update_pending")
    .then((version) => {
      if (version) {
        setState({
          stagedVersion: version,
          status: "staged",
          progress: null,
          error: null,
        })
      }
    })
    .catch(() => undefined)
  void listen<string>("update-staged", (event) => {
    if (event.payload) {
      setState({
        stagedVersion: event.payload,
        status: "staged",
        progress: null,
        error: null,
      })
    }
  }).catch(() => undefined)
}

export async function checkForUpdates(): Promise<void> {
  if (!inTauri()) {
    return
  }
  ensureInit()
  if (state.status === "checking" || state.status === "downloading") {
    return
  }
  setState({ status: "checking", progress: null, error: null })
  const onProgress = new Channel<UpdateProgress>()
  onProgress.onmessage = (progress) => {
    setState({ status: "downloading", progress })
  }
  try {
    const result = await invoke<CheckResult>("update_check", { onProgress })
    if (result.status === "staged") {
      setState({
        stagedVersion: result.version,
        status: "staged",
        progress: null,
        error: null,
      })
    } else {
      setState({
        status: "up_to_date",
        progress: null,
        error: null,
      })
    }
  } catch (err) {
    setState({
      status: "error",
      progress: null,
      error: err instanceof Error ? err.message : String(err),
    })
  }
}

export function restartForUpdate(): void {
  if (!inTauri()) {
    return
  }
  void invoke("update_restart").catch(() => undefined)
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener)
  return () => listeners.delete(listener)
}

function snapshot(): UpdaterSnapshot {
  return state
}

export function useAppUpdater(): UpdaterSnapshot & {
  checkNow: () => Promise<void>
  restartToUpdate: () => void
} {
  useEffect(() => {
    ensureInit()
  }, [])
  const current = useSyncExternalStore(subscribe, snapshot, snapshot)
  return {
    ...current,
    checkNow: checkForUpdates,
    restartToUpdate: restartForUpdate,
  }
}
