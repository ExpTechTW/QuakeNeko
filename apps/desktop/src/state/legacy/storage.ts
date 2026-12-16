import { defaultConfigView, type GeneralSettings } from "@/engine/client.ts"
import type { KeyValueStore } from "../workspace.ts"

/**
 * The page's `localStorage` as builds before the engine's store left it
 * (docs/STATE.md 3.4), and the readers of the keys more than one section
 * shares. Every read of an old key goes through this folder, which is
 * deleted in the release after P21 (src/state/storage.test.ts holds the
 * rest of the page to `qn.boot.v1`).
 */

/** A storage the legacy import can also delete keys from (C7). */
export type LegacyStore = KeyValueStore & Pick<Storage, "removeItem">

/** The webview's `localStorage`, or null where there is none or it is blocked. */
export function legacyStorage(): LegacyStore | null {
  try {
    return typeof localStorage === "undefined" ? null : localStorage
  } catch {
    return null
  }
}

/** The page's whole state before the store: rows, layout, map and prefs. */
export const WORKSPACE_STORAGE_KEY = "qn.workspace.v2"

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value)
}

/** The stored `qn.workspace.v2` object, or null when it is missing or broken. */
export function readLegacyWorkspace(
  storage: KeyValueStore | null
): Record<string, unknown> | null {
  try {
    const text = storage?.getItem(WORKSPACE_STORAGE_KEY) ?? null
    const raw = text === null ? null : (JSON.parse(text) as unknown)
    return isRecord(raw) ? raw : null
  } catch {
    return null
  }
}

/**
 * The `prefs` fields of `qn.workspace.v2` that the engine's `locate`,
 * `display` and `channel_prefs` sections took over (docs/STATE.md P12).
 */
export const LEGACY_PREF_KEYS = [
  "method",
  "model",
  "stationTerms",
  "pickDisplay",
  "spectroPalette",
  "spectroDb",
  "channelSpectroDb",
  "spectroWindowS",
  "channelSpectroWindowS",
  "rowHeightPx",
  "startupSpanS",
] as const

export type LegacyPrefs = Partial<
  Record<(typeof LEGACY_PREF_KEYS)[number], unknown>
>

/** The legacy `prefs` fields of the stored workspace, as they were stored. */
export function readLegacyPrefs(storage: KeyValueStore | null): LegacyPrefs {
  const prefs = readLegacyWorkspace(storage)?.prefs
  const out: LegacyPrefs = {}
  if (isRecord(prefs)) {
    for (const key of LEGACY_PREF_KEYS) {
      if (Object.hasOwn(prefs, key)) {
        out[key] = prefs[key]
      }
    }
  }
  return out
}

/**
 * Where the theme, i18n and timezone providers kept the look before the
 * store (docs/STATE.md P18): read for the import of `general`, and by
 * `state/config.ts` for the first frame until the store's `general` is
 * cached in `qn.boot.v1`.
 */
export const LEGACY_LOOK_KEYS = {
  theme: "theme",
  locale: "locale",
  timezone: "timezone",
} as const

export type LegacyLook = Pick<GeneralSettings, "locale" | "timezone" | "theme">

const LOCALES: readonly GeneralSettings["locale"][] = [
  "zh-TW",
  "zh-CN",
  "en",
  "ja",
]
const TIMEZONES: readonly GeneralSettings["timezone"][] = ["taipei", "utc"]
const THEMES: readonly GeneralSettings["theme"][] = ["system", "light", "dark"]

function oneOf<T extends string>(
  value: string | null,
  choices: readonly T[],
  fallback: T
): T {
  return choices.includes(value as T) ? (value as T) : fallback
}

/**
 * The look as the old keys hold it, each falling back to the store's
 * default on its own: what the legacy import of `general` stores.
 */
export function readLegacyLook(storage: KeyValueStore | null): LegacyLook {
  const read = (key: string): string | null => {
    try {
      return storage?.getItem(key) ?? null
    } catch {
      return null
    }
  }
  const fallback = defaultConfigView().general
  return {
    locale: oneOf(read(LEGACY_LOOK_KEYS.locale), LOCALES, fallback.locale),
    timezone: oneOf(
      read(LEGACY_LOOK_KEYS.timezone),
      TIMEZONES,
      fallback.timezone
    ),
    theme: oneOf(read(LEGACY_LOOK_KEYS.theme), THEMES, fallback.theme),
  }
}
