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
