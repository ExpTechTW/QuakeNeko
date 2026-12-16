import {
  DEFAULT_SPECTRO_DB,
  DEFAULT_SPECTRO_WINDOW_S,
  normalizeSpectroDb,
  normalizeSpectroWindowS,
  SPECTRO_PALETTES,
  type SpectroDbRange,
  type SpectroPalette,
} from "@/wave/spectro.ts"
import { MAX_STARTUP_SPAN_S } from "../prefs.ts"
import { toSection, type DisplayPrefs } from "../sections.ts"
import {
  clampSpan,
  DEFAULT_LIVE_SPAN_S,
  type KeyValueStore,
} from "../workspace.ts"
import type { LegacySection } from "./index.ts"
import {
  readLegacyPrefs,
  WORKSPACE_STORAGE_KEY,
  type LegacyPrefs,
} from "./storage.ts"

/** `display` as the page read it from `qn.workspace.v2` before P12. */
export const DEFAULT_DISPLAY: DisplayPrefs = {
  pickDisplay: "all",
  rowHeightPx: null,
  startupSpanS: DEFAULT_LIVE_SPAN_S,
  spectroPalette: "inferno",
  spectroDb: DEFAULT_SPECTRO_DB,
  spectroWindowS: DEFAULT_SPECTRO_WINDOW_S,
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value)
}

/** The global dB range the page read: also the per-channel ranges' fallback. */
export function readSpectroDb(prefs: LegacyPrefs): SpectroDbRange {
  return normalizeSpectroDb(
    isRecord(prefs.spectroDb)
      ? (prefs.spectroDb as Partial<SpectroDbRange>)
      : undefined,
    DEFAULT_DISPLAY.spectroDb
  )
}

/**
 * The display settings the page kept in `qn.workspace.v2` (`prefs`), read
 * as `readPrefs` did, each falling back on its own. The startup span is
 * also held to the engine's one day (format 4.8).
 */
export function readDisplayPrefs(prefs: LegacyPrefs): DisplayPrefs {
  const { rowHeightPx, startupSpanS } = prefs
  return {
    pickDisplay:
      prefs.pickDisplay === "current" || prefs.pickDisplay === "all"
        ? prefs.pickDisplay
        : DEFAULT_DISPLAY.pickDisplay,
    rowHeightPx:
      rowHeightPx === null
        ? null
        : typeof rowHeightPx === "number" && Number.isFinite(rowHeightPx)
          ? Math.round(Math.min(360, Math.max(48, rowHeightPx)))
          : DEFAULT_DISPLAY.rowHeightPx,
    startupSpanS:
      typeof startupSpanS === "number" && Number.isFinite(startupSpanS)
        ? Math.min(MAX_STARTUP_SPAN_S, clampSpan(startupSpanS))
        : DEFAULT_DISPLAY.startupSpanS,
    spectroPalette: SPECTRO_PALETTES.includes(
      prefs.spectroPalette as SpectroPalette
    )
      ? (prefs.spectroPalette as SpectroPalette)
      : DEFAULT_DISPLAY.spectroPalette,
    spectroDb: readSpectroDb(prefs),
    spectroWindowS: normalizeSpectroWindowS(
      prefs.spectroWindowS,
      DEFAULT_DISPLAY.spectroWindowS
    ),
  }
}

/** `qn.workspace.v2` → the `display` section (docs/STATE.md P12). */
const section: LegacySection = {
  section: "display",
  keys: [WORKSPACE_STORAGE_KEY],
  collect: (storage: KeyValueStore | null) =>
    toSection("display", readDisplayPrefs(readLegacyPrefs(storage))),
}

export default section
