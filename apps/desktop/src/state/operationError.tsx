import { useSyncExternalStore } from "react"
import { XIcon } from "lucide-react"

import { reportToEngine } from "@/engine/report.ts"
import { useLocale } from "@/state/provider.tsx"

/**
 * The kinds of user operation whose failure the page must say out loud.
 * Each maps to one locale string (`operation.<kind>_failed`); the raw
 * engine error goes only to the process log, never to the banner.
 */
export type OperationErrorKind =
  | "open_window"
  | "analysis"
  | "helicorder"
  | "event_command"

export interface OperationErrorState {
  kind: OperationErrorKind
  /** Monotonic, so a repeat failure re-renders instead of looking identical. */
  id: number
}

const EXPIRY_MS = 8000

let current: OperationErrorState | null = null
let nextId = 1
let expiryTimer: ReturnType<typeof setTimeout> | null = null
const listeners = new Set<() => void>()

function notify(): void {
  for (const listener of listeners) {
    listener()
  }
}

function clearExpiry(): void {
  if (expiryTimer !== null) {
    clearTimeout(expiryTimer)
    expiryTimer = null
  }
}

/**
 * Records a failed user operation: reports the raw error to the engine's
 * log and raises the transient banner. The banner clears itself after a
 * short interval, or on dismiss; a new failure replaces it.
 */
export function reportOperationFailure(
  kind: OperationErrorKind,
  error: unknown
): void {
  reportToEngine("error", `operation ${kind}: ${String(error)}`)
  clearExpiry()
  current = { kind, id: nextId++ }
  notify()
  expiryTimer = setTimeout(() => {
    current = null
    notify()
  }, EXPIRY_MS)
}

/** Suppresses the transient banner. Used by the banner's dismiss control. */
export function dismissOperationError(): void {
  clearExpiry()
  if (current !== null) {
    current = null
    notify()
  }
}

/** Test seam: the banner's current state, or null. */
export function getOperationError(): OperationErrorState | null {
  return current
}

function subscribeOperationError(onChange: () => void): () => void {
  listeners.add(onChange)
  return () => {
    listeners.delete(onChange)
  }
}

/**
 * The transient failure banner for open-window, analysis, helicorder and
 * event-command rejections. Rendered by the app shell and the standalone
 * helicorder window, the two pages whose controls can raise it.
 */
export function OperationErrorBanner() {
  const { t } = useLocale()
  const error = useSyncExternalStore(
    subscribeOperationError,
    () => current,
    () => null
  )
  if (!error) {
    return null
  }
  return (
    <div
      role="alert"
      data-operation-error={error.kind}
      className="fixed top-2 left-1/2 z-50 flex -translate-x-1/2 items-center gap-2 rounded-[3px] border border-danger/60 bg-panel px-3 py-1.5 text-ui-sm text-danger shadow-lg"
    >
      <span data-operation-error-text>
        {t(`operation.${error.kind}_failed`)}
      </span>
      <button
        type="button"
        data-ui="control"
        data-operation-error-dismiss
        aria-label={t("action.close")}
        className="inline-flex size-4 shrink-0 items-center justify-center rounded-[2px] text-danger hover:bg-raised"
        onClick={dismissOperationError}
      >
        <XIcon className="size-3" />
      </button>
    </div>
  )
}
