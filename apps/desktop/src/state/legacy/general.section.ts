import type { GeneralSettings } from "@/engine/client.ts"
import type { TimeZone } from "@/components/timezone-provider.tsx"
import type { Locale } from "@/i18n/index.ts"
import { toSection, type GeneralPrefs } from "../sections.ts"
import type { KeyValueStore } from "../workspace.ts"
import type { LegacySection } from "./index.ts"
import {
  LEGACY_LOOK_KEYS,
  readLegacyLook,
  readLegacyWorkspace,
  WORKSPACE_STORAGE_KEY,
} from "./storage.ts"

/**
 * The keys the theme, timezone and i18n providers kept before the engine's
 * store did (docs/STATE.md P18). The shell's two toggles were in
 * `qn.workspace.v2` (`prefs`). `state/config.ts` reads the same keys for
 * the first frame of the first start, so both share one reader
 * (`./storage.ts`).
 */
export const THEME_KEY = LEGACY_LOOK_KEYS.theme
export const LOCALE_KEY = LEGACY_LOOK_KEYS.locale
export const TIMEZONE_KEY = LEGACY_LOOK_KEYS.timezone

type Theme = GeneralSettings["theme"]

/** `general` for an empty storage: the store's defaults (format 4.1). */
export const DEFAULT_GENERAL: GeneralPrefs = {
  locale: "zh-TW",
  timezone: "taipei",
  theme: "dark",
  runInBackground: true,
  hardwareAcceleration: true,
}

/** The saved locale, as the i18n provider read it; zh-TW when none is valid. */
export function readLocale(storage: KeyValueStore | null): Locale {
  return readLegacyLook(storage).locale
}

/** The saved display zone, as the timezone provider read it; Taipei when none is valid. */
export function readTimeZone(storage: KeyValueStore | null): TimeZone {
  return readLegacyLook(storage).timezone
}

/**
 * The saved theme. A missing or unknown one gives the store's default,
 * `dark` (the look of builds before the store), as the engine's port of
 * this reader does.
 */
export function readTheme(storage: KeyValueStore | null): Theme {
  return readLegacyLook(storage).theme
}

/** Every field of `general` from the old keys, each falling back on its own. */
export function readGeneral(storage: KeyValueStore | null): GeneralPrefs {
  const prefs = readLegacyWorkspace(storage)?.prefs
  const flag = (key: "runInBackground" | "hardwareAcceleration"): boolean => {
    const value =
      typeof prefs === "object" && prefs !== null
        ? (prefs as Record<string, unknown>)[key]
        : undefined
    return typeof value === "boolean" ? value : DEFAULT_GENERAL[key]
  }
  return {
    locale: readLocale(storage),
    timezone: readTimeZone(storage),
    theme: readTheme(storage),
    runInBackground: flag("runInBackground"),
    // The engine keeps the value the shell already stored (from
    // `app-prefs.json` or the Settings toggle) over this one (P17).
    hardwareAcceleration: flag("hardwareAcceleration"),
  }
}

/** `theme`, `locale`, `timezone` and `qn.workspace.v2` → the `general` section. */
const section: LegacySection = {
  section: "general",
  keys: [THEME_KEY, LOCALE_KEY, TIMEZONE_KEY, WORKSPACE_STORAGE_KEY],
  collect: (storage: KeyValueStore | null) =>
    toSection("general", readGeneral(storage)),
}

export default section
