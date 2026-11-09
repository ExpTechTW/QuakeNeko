import { invoke } from "@tauri-apps/api/core"

/** Sends a frontend message to the process log. Never throws. */
export function reportToEngine(level: "info" | "error", message: string): void {
  void invoke("frontend_log", { level, message }).catch(() => undefined)
}

/** Routes uncaught errors and rejected promises to the process log. */
export function installErrorReporting(): void {
  window.addEventListener("error", (event) => {
    reportToEngine("error", `${event.message} at ${event.filename}:${event.lineno}`)
  })
  window.addEventListener("unhandledrejection", (event) => {
    reportToEngine("error", String(event.reason))
  })
}
