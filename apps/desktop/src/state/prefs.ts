import { useContext, useMemo } from "react"

import type {
  ChannelPrefs,
  ConfigView,
  DisplaySettings,
  EngineClient,
  GeneralSettings,
  MapSettings,
} from "@/engine/client.ts"
import { normalizeNslcKey } from "@/engine/nslc.ts"
import { reportToEngine } from "@/engine/report.ts"
import {
  normalizeSpectroDb,
  normalizeSpectroWindowS,
  type SpectroDbRange,
} from "@/wave/spectro.ts"
import { clampRowHeightPx } from "@/wave/rows.ts"
import {
  configActions,
  configMirror,
  useSection,
  type ConfigMirror,
  type ConfigState,
} from "./config.ts"
import { EngineContext } from "./contexts.ts"
import { fromSection, type ChannelPrefsPrefs } from "./sections.ts"
import { clampSpan } from "./workspace.ts"

/**
 * The `locate`, `display` and `channel_prefs` sections (docs/STATE.md P12,
 * decision C6), and `general` and `map` (P18), which the engine keeps for
 * every window. Readers take the sections with `useSection` (`general` with
 * `useGeneral`); writers send `set` and `channel_prefs_set` through
 * `prefsActions`, normalised as the page always normalised them, and every
 * window draws what the engine sends back.
 */

export type LocateSettings = ConfigView["locate"]

/** Longest `display.startup_span_s` the engine accepts, s (format 4.8). */
export const MAX_STARTUP_SPAN_S = 86_400

const pageKeyed = new WeakMap<object, ChannelPrefsPrefs>()

/**
 * The per-channel overrides keyed as the page keys channels. The store keys
 * them as `NET.STA.--.CHA` for an empty location; the page's rows use
 * `NET.STA..CHA`. Cached per section object, so the maps keep their
 * identity while the section does not change.
 */
export function pageChannelPrefs(
  channels: Record<string, ChannelPrefs>
): ChannelPrefsPrefs {
  const cached = pageKeyed.get(channels)
  if (cached) {
    return cached
  }
  const keyed: Record<string, ChannelPrefs> = {}
  for (const [key, entry] of Object.entries(channels)) {
    const page = normalizeNslcKey(key)
    if (page !== null) {
      keyed[page] = entry
    }
  }
  const page = fromSection("channel_prefs", { channels: keyed })
  const out: ChannelPrefsPrefs = {
    channelSpectroDb: page.channelSpectroDb ?? {},
    channelSpectroWindowS: page.channelSpectroWindowS ?? {},
  }
  pageKeyed.set(channels, out)
  return out
}

/** `channel_prefs` keyed by the page's channel keys (see `pageChannelPrefs`). */
export function useChannelPrefs(
  mirror: ConfigMirror = configMirror
): ChannelPrefsPrefs {
  return pageChannelPrefs(useSection("channel_prefs", mirror))
}

/**
 * The startup span the main window opens on, once the engine's view holds
 * the `display` section: null before the first view.
 */
export function startupSpanOf(state: ConfigState): number | null {
  return state.ready ? state.view.display.startup_span_s : null
}

function sameDb(a: SpectroDbRange, b: SpectroDbRange): boolean {
  return a.mode === b.mode && a.min === b.min && a.max === b.max
}

/** The fields of `patch` that change `current`; null when none does. */
export function locatePatch(
  current: LocateSettings,
  patch: Partial<LocateSettings>
): Partial<LocateSettings> | null {
  const out: Partial<LocateSettings> = {}
  if (patch.method !== undefined && patch.method !== current.method) {
    out.method = patch.method
  }
  if (patch.model !== undefined && patch.model !== current.model) {
    out.model = patch.model
  }
  if (
    patch.station_terms !== undefined &&
    patch.station_terms !== current.station_terms
  ) {
    out.station_terms = patch.station_terms
  }
  return Object.keys(out).length > 0 ? out : null
}

/**
 * `patch` normalised as the page always did (row height 48–360 px, startup
 * span clamped, now also to the engine's one day; dB range and window
 * through the spectrogram normalisers; density and pick display as given),
 * without the fields that would not change `current`. Null when nothing
 * changes.
 */
export function displayPatch(
  current: DisplaySettings,
  patch: Partial<DisplaySettings>
): Partial<DisplaySettings> | null {
  const out: Partial<DisplaySettings> = {}
  if (patch.density !== undefined && patch.density !== current.density) {
    out.density = patch.density
  }
  if (
    patch.pick_display !== undefined &&
    patch.pick_display !== current.pick_display
  ) {
    out.pick_display = patch.pick_display
  }
  if (patch.row_height_px !== undefined) {
    const px =
      patch.row_height_px === null
        ? null
        : Number.isFinite(patch.row_height_px)
          ? clampRowHeightPx(patch.row_height_px)
          : current.row_height_px
    if (px !== current.row_height_px) {
      out.row_height_px = px
    }
  }
  if (
    patch.startup_span_s !== undefined &&
    Number.isFinite(patch.startup_span_s)
  ) {
    const span = Math.min(MAX_STARTUP_SPAN_S, clampSpan(patch.startup_span_s))
    if (span !== current.startup_span_s) {
      out.startup_span_s = span
    }
  }
  if (
    patch.spectro_palette !== undefined &&
    patch.spectro_palette !== current.spectro_palette
  ) {
    out.spectro_palette = patch.spectro_palette
  }
  if (patch.spectro_db !== undefined) {
    const db = normalizeSpectroDb(patch.spectro_db, current.spectro_db)
    if (!sameDb(db, current.spectro_db)) {
      out.spectro_db = db
    }
  }
  if (patch.spectro_window_s !== undefined) {
    const windowS = normalizeSpectroWindowS(
      patch.spectro_window_s,
      current.spectro_window_s
    )
    if (windowS !== current.spectro_window_s) {
      out.spectro_window_s = windowS
    }
  }
  return Object.keys(out).length > 0 ? out : null
}

/** The fields of `patch` that differ from `current`; null when none does. */
function changedFields<T extends object>(
  current: T,
  patch: Partial<T>
): Partial<T> | null {
  const out: Partial<T> = {}
  for (const key of Object.keys(patch) as (keyof T)[]) {
    const value = patch[key]
    if (value !== undefined && value !== current[key]) {
      out[key] = value
    }
  }
  return Object.keys(out).length > 0 ? out : null
}

/** The fields of `patch` that change `general`; null when none does. */
export function generalPatch(
  current: GeneralSettings,
  patch: Partial<GeneralSettings>
): Partial<GeneralSettings> | null {
  return changedFields(current, patch)
}

/** The fields of `patch` that change `map`; null when none does. */
export function mapPatch(
  current: MapSettings,
  patch: Partial<MapSettings>
): Partial<MapSettings> | null {
  return changedFields(current, patch)
}

/** A change of one channel's overrides: a value sets it, `null` clears it. */
export interface ChannelPrefsChange {
  spectro_db?: SpectroDbRange | null
  spectro_window_s?: number | null
}

/**
 * `change` for the channel `nslc` (a page key), normalised against its
 * current override or else the global value, as the page always did,
 * without the fields that change nothing. Null when nothing changes.
 */
export function channelPrefsPatch(
  view: Pick<ConfigView, "display" | "channel_prefs">,
  nslc: string,
  change: ChannelPrefsChange
): ChannelPrefsChange | null {
  const key = normalizeNslcKey(nslc)
  if (key === null) {
    return null
  }
  const { channelSpectroDb, channelSpectroWindowS } = pageChannelPrefs(
    view.channel_prefs
  )
  const db = channelSpectroDb[key]
  const windowS = channelSpectroWindowS[key]
  const out: ChannelPrefsChange = {}
  if (change.spectro_db === null) {
    if (db !== undefined) {
      out.spectro_db = null
    }
  } else if (change.spectro_db !== undefined) {
    const next = normalizeSpectroDb(
      change.spectro_db,
      db ?? view.display.spectro_db
    )
    if (db === undefined || !sameDb(db, next)) {
      out.spectro_db = next
    }
  }
  if (change.spectro_window_s === null) {
    if (windowS !== undefined) {
      out.spectro_window_s = null
    }
  } else if (change.spectro_window_s !== undefined) {
    const next = normalizeSpectroWindowS(
      change.spectro_window_s,
      windowS ?? view.display.spectro_window_s
    )
    if (next !== windowS) {
      out.spectro_window_s = next
    }
  }
  return Object.keys(out).length > 0 ? out : null
}

/**
 * Writers of the three sections. Each reads the latest view from the
 * mirror, sends only what changes, and resolves once the mirror holds the
 * engine's reply (or the engine refused it, which is logged): it never
 * rejects.
 */
export interface PrefsActions {
  /** Theme, locale, timezone and the shell's toggles, for every window. */
  setGeneral(patch: Partial<GeneralSettings>): Promise<void>
  setMap(patch: Partial<MapSettings>): Promise<void>
  setLocate(patch: Partial<LocateSettings>): Promise<void>
  setDisplay(patch: Partial<DisplaySettings>): Promise<void>
  /** `nslc` is a page key (`NET.STA..CHA` for an empty location). */
  setChannelPrefs(nslc: string, change: ChannelPrefsChange): Promise<void>
  /** Clears every channel's overrides. */
  clearChannelPrefs(): Promise<void>
}

export function prefsActions(
  engine: EngineClient,
  mirror: ConfigMirror = configMirror
): PrefsActions {
  const config = configActions(engine, mirror)
  const view = () => mirror.getState().view
  const settle = (what: string, sent: Promise<unknown>): Promise<void> =>
    sent.then(
      () => undefined,
      (error: unknown) => {
        reportToEngine("error", `${what}: ${String(error)}`)
      }
    )
  return {
    setGeneral: (patch) => {
      const changed = generalPatch(view().general, patch)
      return changed
        ? settle("general settings", config.set("general", changed))
        : Promise.resolve()
    },
    setMap: (patch) => {
      const changed = mapPatch(view().map, patch)
      return changed
        ? settle("map settings", config.set("map", changed))
        : Promise.resolve()
    },
    setLocate: (patch) => {
      const changed = locatePatch(view().locate, patch)
      return changed
        ? settle("locate settings", config.set("locate", changed))
        : Promise.resolve()
    },
    setDisplay: (patch) => {
      const changed = displayPatch(view().display, patch)
      return changed
        ? settle("display settings", config.set("display", changed))
        : Promise.resolve()
    },
    setChannelPrefs: (nslc, change) => {
      const changed = channelPrefsPatch(view(), nslc, change)
      return changed
        ? settle("channel settings", config.setChannelPrefs(nslc, changed))
        : Promise.resolve()
    },
    clearChannelPrefs: () =>
      Promise.all(
        Object.keys(view().channel_prefs).map((nslc) =>
          settle(
            "channel settings",
            config.setChannelPrefs(nslc, {
              spectro_db: null,
              spectro_window_s: null,
            })
          )
        )
      ).then(() => undefined),
  }
}

/** `prefsActions` for the window's engine. */
export function usePrefsActions(): PrefsActions {
  const engine = useContext(EngineContext)
  const actions = useMemo(
    () => (engine === null ? null : prefsActions(engine)),
    [engine]
  )
  if (actions === null) {
    throw new Error("usePrefsActions must be used inside WorkspaceProvider")
  }
  return actions
}

/**
 * Sets fields of `general` through the window's engine. Outside a
 * `WorkspaceProvider` (the log window) there is none, and it does nothing.
 */
export function useSetGeneral(): (patch: Partial<GeneralSettings>) => void {
  const engine = useContext(EngineContext)
  return useMemo(() => {
    if (engine === null) {
      return () => undefined
    }
    const actions = prefsActions(engine)
    return (patch: Partial<GeneralSettings>) => {
      void actions.setGeneral(patch)
    }
  }, [engine])
}
