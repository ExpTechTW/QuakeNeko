import type { ChannelPrefs } from "@/engine/client.ts"
import {
  normalizeSpectroDb,
  normalizeSpectroWindowS,
  type SpectroDbRange,
} from "@/wave/spectro.ts"
import { toSection, type ChannelPrefsPrefs } from "../sections.ts"
import type { KeyValueStore } from "../workspace.ts"
import { readSpectroDb } from "./display.section.ts"
import type { LegacySection } from "./index.ts"
import {
  readLegacyPrefs,
  WORKSPACE_STORAGE_KEY,
  type LegacyPrefs,
} from "./storage.ts"
import { storedPin } from "./subscriptions.section.ts"

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value)
}

/**
 * The per-channel spectrogram overrides the page kept in `qn.workspace.v2`
 * (`prefs.channelSpectroDb`, `prefs.channelSpectroWindowS`), read as
 * `readPrefs` did: a dB range falls back on the global one field by field,
 * a window must be a positive number. Keys stay as the page wrote them.
 */
export function readChannelPrefs(prefs: LegacyPrefs): ChannelPrefsPrefs {
  const globalDb = readSpectroDb(prefs)
  const channelSpectroDb: Record<string, SpectroDbRange> = {}
  if (isRecord(prefs.channelSpectroDb)) {
    for (const [key, entry] of Object.entries(prefs.channelSpectroDb)) {
      if (key.length > 0 && isRecord(entry)) {
        channelSpectroDb[key] = normalizeSpectroDb(
          entry as Partial<SpectroDbRange>,
          globalDb
        )
      }
    }
  }
  const channelSpectroWindowS: Record<string, number> = {}
  if (isRecord(prefs.channelSpectroWindowS)) {
    for (const [key, entry] of Object.entries(prefs.channelSpectroWindowS)) {
      if (
        key.length > 0 &&
        typeof entry === "number" &&
        Number.isFinite(entry) &&
        entry > 0
      ) {
        channelSpectroWindowS[key] = normalizeSpectroWindowS(entry)
      }
    }
  }
  return { channelSpectroDb, channelSpectroWindowS }
}

/**
 * The `channel_prefs` section of `prefs`. The page keyed a channel with an
 * empty location as `NET.STA..CHA`; the store keys it `NET.STA.--.CHA`,
 * upper-cased (format 4.9). Keys are written that way here, and a key the
 * engine would refuse (which would refuse the whole section) is dropped.
 */
export function channelPrefsSection(prefs: LegacyPrefs): {
  channels: Record<string, ChannelPrefs>
} {
  const page = toSection("channel_prefs", readChannelPrefs(prefs))
  const channels: Record<string, ChannelPrefs> = {}
  for (const [key, entry] of Object.entries(page.channels ?? {})) {
    const stored = storedPin(key)
    if (stored !== null) {
      channels[stored] = { ...channels[stored], ...entry }
    }
  }
  return { channels }
}

/** `qn.workspace.v2` → the `channel_prefs` section (docs/STATE.md P12). */
const section: LegacySection = {
  section: "channel_prefs",
  keys: [WORKSPACE_STORAGE_KEY],
  collect: (storage: KeyValueStore | null) =>
    channelPrefsSection(readLegacyPrefs(storage)),
}

export default section
