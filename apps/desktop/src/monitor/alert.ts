import { invoke, isTauri } from "@tauri-apps/api/core"
import {
  isPermissionGranted,
  requestPermission,
  sendNotification,
} from "@tauri-apps/plugin-notification"

/**
 * How a `monitor_alert` reaches the user (docs/DESIGN.md, "Auto monitor",
 * Notification). Only the engine's alert notice calls this; the page never
 * decides by itself that an event deserves an alert.
 */

export interface Notifier {
  isPermissionGranted(): Promise<boolean>
  requestPermission(): Promise<string>
  sendNotification(options: { title: string; body: string }): void
}

export const tauriNotifier: Notifier = {
  isPermissionGranted,
  requestPermission,
  sendNotification,
}

/**
 * A system notification inside Tauri when permission is (or becomes)
 * granted: `"system"`. Anywhere else, when it is denied, or when the plugin
 * fails: `"toast"`, so the page shows its own toast instead.
 */
export async function deliverAlert(
  message: { title: string; body: string },
  inTauri: boolean = isTauri(),
  notifier: Notifier = tauriNotifier
): Promise<"system" | "toast"> {
  if (!inTauri) {
    return "toast"
  }
  try {
    let granted = await notifier.isPermissionGranted()
    if (!granted) {
      granted = (await notifier.requestPermission()) === "granted"
    }
    if (!granted) {
      return "toast"
    }
    notifier.sendNotification(message)
    return "system"
  } catch {
    return "toast"
  }
}

/** The alert tone spec (synthesized and played natively in Rust via rodio). */
export const TONE = [
  { hz: 880, at: 0, length: 0.12 },
  { hz: 1320, at: 0.16, length: 0.14 },
] as const

/**
 * Plays an alert or detection chime natively in Rust (`rodio`), bypassing
 * WebView autoplay/background suspension and keeping OBS capture clean.
 */
export function playTone(kind: "alert" | "detected" = "alert"): void {
  if (!isTauri()) {
    return
  }
  void invoke("play_alert_sound", { kind }).catch(() => undefined)
}

/** Brings the main window to the foreground (unminimize + show + focus) and requests attention. */
export function focusMainWindow(critical = false): void {
  if (!isTauri()) {
    return
  }
  void invoke("window_focus").catch(() => undefined)
  void invoke("window_request_attention", { critical }).catch(() => undefined)
}

/** Syncs the background-running (close-to-tray) preference to the Tauri shell. */
export function syncBackgroundRun(enabled: boolean): void {
  if (!isTauri()) {
    return
  }
  void invoke("set_background_run", { enabled }).catch(() => undefined)
}

export interface HardwareAccelerationStatus {
  enabled: boolean
  active: boolean
  restart_required: boolean
}

export async function getHardwareAcceleration(): Promise<HardwareAccelerationStatus | null> {
  if (!isTauri()) {
    return null
  }
  try {
    return await invoke<HardwareAccelerationStatus>("get_hardware_acceleration")
  } catch {
    return null
  }
}

export async function setHardwareAcceleration(
  enabled: boolean
): Promise<HardwareAccelerationStatus | null> {
  if (!isTauri()) {
    return null
  }
  try {
    return await invoke<HardwareAccelerationStatus>(
      "set_hardware_acceleration",
      { enabled }
    )
  } catch {
    return null
  }
}

export function restartApp(): void {
  if (!isTauri()) {
    return
  }
  void invoke("restart_app").catch(() => undefined)
}
