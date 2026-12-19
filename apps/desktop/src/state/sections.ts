import type {
  ChannelPrefs,
  ConfigView,
  DisplaySettings,
  GeneralSettings,
  MapSettings,
  WaveFilter,
} from "@/engine/client.ts"
import type { AutoSeen } from "@/monitor/unread.ts"
import type { SpectroDbRange, SpectroPalette } from "@/wave/spectro.ts"
import type { KeyCombo } from "./keybindings.ts"
import type {
  EventPanelState,
  HeliState,
  LeftState,
  MapLegendState,
  MapState,
  PickDisplay,
  WaveRow,
} from "./workspace.ts"

/**
 * The one place that converts section documents between the page's
 * camelCase shapes and the store's snake_case ones (docs/STATE.md F5,
 * docs/SETTINGS_FORMAT.md section 4). Only field names change: values are
 * not checked, and data keys (NSLCs, binding ids, event ids) stay as they
 * are. A field that is missing on one side is missing on the other, and an
 * unknown field is dropped.
 */

/** `general` as the page keeps it. */
export interface GeneralPrefs {
  locale: GeneralSettings["locale"]
  timezone: GeneralSettings["timezone"]
  theme: GeneralSettings["theme"]
  runInBackground: boolean
  hardwareAcceleration: boolean
}

/** `locate` in the page's camelCase. */
export interface LocatePrefs {
  model: string
  stationTerms: boolean
}

/** `display` in the page's camelCase. */
export interface DisplayPrefs {
  density: DisplaySettings["density"]
  pickDisplay: PickDisplay
  /** `null` fits the rows to the view. */
  rowHeightPx: number | null
  startupSpanS: number
  spectroPalette: SpectroPalette
  spectroDb: SpectroDbRange
  spectroWindowS: number
}

/** `channel_prefs` as two maps keyed by the page's NSLC keys. */
export interface ChannelPrefsPrefs {
  channelSpectroDb: Record<string, SpectroDbRange>
  channelSpectroWindowS: Record<string, number>
}

export interface KeybindingsPrefs {
  overrides: Record<string, KeyCombo>
}

/** The persisted layout of the main window that the `workspace` section keeps. */
export interface WorkspaceLayout {
  rows: WaveRow[]
  liveSpan: number
  filter: WaveFilter
  lastFilter: WaveFilter
  left: LeftState
  eventPanel: EventPanelState
  mapLegend: MapLegendState
  /** The left column's width, CSS px. */
  leftWidthPx: number
  /** The right column's width, CSS px. */
  rightWidthPx: number
  heli: Omit<HeliState, "end">
  autoSeen: AutoSeen
}

/** A key combination as the store keeps it. */
export interface StoredKeyCombo {
  key: string
  mod?: boolean
  shift?: boolean
  alt?: boolean
  any_shift?: boolean
}

export interface WorkspaceDoc {
  rows: WaveRow[]
  live_span_s: number
  filter: WaveFilter
  last_filter: WaveFilter
  left: LeftState
  event_panel: EventPanelState
  map_legend: MapLegendState
  left_width_px: number
  right_width_px: number
  heli: Omit<HeliState, "end">
  auto_seen: AutoSeen
}

/** Each converted section: the page's shape and the store's. */
export interface SectionShapes {
  general: { page: GeneralPrefs; store: GeneralSettings }
  locate: { page: LocatePrefs; store: ConfigView["locate"] }
  display: { page: DisplayPrefs; store: DisplaySettings }
  channel_prefs: {
    page: ChannelPrefsPrefs
    store: { channels: Record<string, ChannelPrefs> }
  }
  map: { page: MapState; store: MapSettings }
  keybindings: {
    page: KeybindingsPrefs
    store: { overrides: Record<string, StoredKeyCombo> }
  }
  workspace: { page: WorkspaceLayout; store: WorkspaceDoc }
}

export type CaseSection = keyof SectionShapes
export type PageShape<K extends CaseSection> = SectionShapes[K]["page"]
export type StoreShape<K extends CaseSection> = SectionShapes[K]["store"]

/** `[page field, store field]` of the sections whose fields are renamed one to one. */
type FieldTable = readonly (readonly [string, string])[]

const FIELDS = {
  general: [
    ["locale", "locale"],
    ["timezone", "timezone"],
    ["theme", "theme"],
    ["runInBackground", "run_in_background"],
    ["hardwareAcceleration", "hardware_acceleration"],
  ],
  locate: [
    ["model", "model"],
    ["stationTerms", "station_terms"],
  ],
  display: [
    ["density", "density"],
    ["pickDisplay", "pick_display"],
    ["rowHeightPx", "row_height_px"],
    ["startupSpanS", "startup_span_s"],
    ["spectroPalette", "spectro_palette"],
    ["spectroDb", "spectro_db"],
    ["spectroWindowS", "spectro_window_s"],
  ],
  map: [
    ["base", "base"],
    ["showCatalog", "show_catalog"],
    ["showLabels", "show_labels"],
    ["showCircles", "show_circles"],
    ["mode", "mode"],
    ["intensityScale", "intensity_scale"],
  ],
  // The nested values (`filter`, `left`, `event_panel`, `map_legend`,
  // `heli`, `rows`, `auto_seen`) already have snake_case or data keys. `top` is dead and not
  // part of the section.
  workspace: [
    ["rows", "rows"],
    ["liveSpan", "live_span_s"],
    ["filter", "filter"],
    ["lastFilter", "last_filter"],
    ["left", "left"],
    ["eventPanel", "event_panel"],
    ["mapLegend", "map_legend"],
    ["leftWidthPx", "left_width_px"],
    ["rightWidthPx", "right_width_px"],
    ["heli", "heli"],
    ["autoSeen", "auto_seen"],
  ],
} as const satisfies Record<string, FieldTable>

const COMBO_FIELDS: FieldTable = [
  ["key", "key"],
  ["mod", "mod"],
  ["shift", "shift"],
  ["alt", "alt"],
  ["anyShift", "any_shift"],
]

type Doc = Record<string, unknown>

function isRecord(value: unknown): value is Doc {
  return typeof value === "object" && value !== null && !Array.isArray(value)
}

/** The fields of `table` that `value` has, renamed `from` → `to`. */
function rename(value: unknown, table: FieldTable, toStore: boolean): Doc {
  const out: Doc = {}
  if (!isRecord(value)) {
    return out
  }
  for (const [page, store] of table) {
    const [from, to] = toStore ? [page, store] : [store, page]
    if (Object.hasOwn(value, from)) {
      out[to] = value[from]
    }
  }
  return out
}

/** Each entry of a keyed map through `fn`; a map that is not an object gives `{}`. */
function mapEntries(value: unknown, fn: (entry: unknown) => unknown): Doc {
  const out: Doc = {}
  if (isRecord(value)) {
    for (const [key, entry] of Object.entries(value)) {
      out[key] = fn(entry)
    }
  }
  return out
}

function keybindings(value: unknown, toStore: boolean): Doc {
  if (!isRecord(value) || !Object.hasOwn(value, "overrides")) {
    return {}
  }
  return {
    overrides: mapEntries(value.overrides, (combo) =>
      rename(combo, COMBO_FIELDS, toStore)
    ),
  }
}

/** The two per-channel maps of `Prefs` → one map of entries. */
function channelPrefsToStore(value: unknown): Doc {
  if (
    !isRecord(value) ||
    !(
      Object.hasOwn(value, "channelSpectroDb") ||
      Object.hasOwn(value, "channelSpectroWindowS")
    )
  ) {
    return {}
  }
  const channels: Record<string, Doc> = {}
  const entry = (nslc: string): Doc => (channels[nslc] ??= {})
  for (const [nslc, db] of Object.entries(
    mapEntries(value.channelSpectroDb, (e) => e)
  )) {
    entry(nslc).spectro_db = db
  }
  for (const [nslc, windowS] of Object.entries(
    mapEntries(value.channelSpectroWindowS, (e) => e)
  )) {
    entry(nslc).spectro_window_s = windowS
  }
  return { channels }
}

/** One map of entries → the two per-channel maps of `Prefs`. */
function channelPrefsToPage(value: unknown): Doc {
  if (!isRecord(value) || !Object.hasOwn(value, "channels")) {
    return {}
  }
  const channelSpectroDb: Record<string, SpectroDbRange> = {}
  const channelSpectroWindowS: Record<string, number> = {}
  for (const [nslc, entry] of Object.entries(
    mapEntries(value.channels, (e) => e)
  )) {
    if (!isRecord(entry)) {
      continue
    }
    if (Object.hasOwn(entry, "spectro_db")) {
      channelSpectroDb[nslc] = entry.spectro_db as SpectroDbRange
    }
    if (Object.hasOwn(entry, "spectro_window_s")) {
      channelSpectroWindowS[nslc] = entry.spectro_window_s as number
    }
  }
  return { channelSpectroDb, channelSpectroWindowS }
}

/** The page's `value` as the section document (snake_case). */
export function toSection<K extends CaseSection>(
  section: K,
  value: Partial<PageShape<K>>
): Partial<StoreShape<K>> {
  switch (section) {
    case "channel_prefs":
      return channelPrefsToStore(value) as Partial<StoreShape<K>>
    case "keybindings":
      return keybindings(value, true) as Partial<StoreShape<K>>
    default:
      return rename(
        value,
        FIELDS[section as keyof typeof FIELDS],
        true
      ) as Partial<StoreShape<K>>
  }
}

/** The section document `doc` in the page's shape (camelCase). */
export function fromSection<K extends CaseSection>(
  section: K,
  doc: Partial<StoreShape<K>>
): Partial<PageShape<K>> {
  switch (section) {
    case "channel_prefs":
      return channelPrefsToPage(doc) as Partial<PageShape<K>>
    case "keybindings":
      return keybindings(doc, false) as Partial<PageShape<K>>
    default:
      return rename(
        doc,
        FIELDS[section as keyof typeof FIELDS],
        false
      ) as Partial<PageShape<K>>
  }
}
