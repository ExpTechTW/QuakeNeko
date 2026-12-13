import { isTauri } from "@tauri-apps/api/core"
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

/** The alert tone: two short sine beeps, 880 Hz then 1320 Hz, 0.3 s in all. */
export const TONE = [
  { hz: 880, at: 0, length: 0.12 },
  { hz: 1320, at: 0.16, length: 0.14 },
] as const

let context: AudioContext | null = null

/** Plays `TONE` with WebAudio. Does nothing where audio is unavailable. */
export function playTone(): void {
  try {
    const Audio =
      window.AudioContext ??
      (window as { webkitAudioContext?: typeof AudioContext })
        .webkitAudioContext
    if (!Audio) {
      return
    }
    context ??= new Audio()
    const audio = context
    void audio.resume().catch(() => undefined)
    const start = audio.currentTime + 0.01
    for (const beep of TONE) {
      const oscillator = audio.createOscillator()
      const gain = audio.createGain()
      oscillator.type = "sine"
      oscillator.frequency.value = beep.hz
      const t0 = start + beep.at
      const t1 = t0 + beep.length
      gain.gain.setValueAtTime(0, t0)
      gain.gain.linearRampToValueAtTime(0.18, t0 + 0.01)
      gain.gain.setValueAtTime(0.18, t1 - 0.03)
      gain.gain.linearRampToValueAtTime(0, t1)
      oscillator.connect(gain).connect(audio.destination)
      oscillator.start(t0)
      oscillator.stop(t1 + 0.01)
    }
  } catch {
    // No audio device or a blocked context: the alert still shows.
  }
}
