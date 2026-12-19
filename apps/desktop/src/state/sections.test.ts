import { expect, it } from "vitest"

import { defaultConfigView } from "@/engine/client.ts"
import {
  fromSection,
  toSection,
  type CaseSection,
  type ChannelPrefsPrefs,
  type DisplayPrefs,
  type GeneralPrefs,
  type KeybindingsPrefs,
  type LocatePrefs,
  type PageShape,
  type StoreShape,
  type WorkspaceLayout,
} from "./sections.ts"
import type { MapState } from "./workspace.ts"

/** The `map` section's defaults in the page's camelCase. */
const DEFAULT_MAP: MapState = {
  base: "standard",
  showCatalog: true,
  showLabels: true,
  showCircles: true,
  mode: "locate",
  intensityScale: "cwa",
}

const general: GeneralPrefs = {
  locale: "ja",
  timezone: "utc",
  theme: "dark",
  runInBackground: false,
  hardwareAcceleration: true,
}

const locate: LocatePrefs = {
  model: "tw_ps_h14",
  stationTerms: false,
}

const display: DisplayPrefs = {
  density: "spacious",
  pickDisplay: "current",
  rowHeightPx: 120,
  startupSpanS: 1800,
  spectroPalette: "viridis",
  spectroDb: { mode: "manual", min: -20, max: 30 },
  spectroWindowS: 4,
}

const channelPrefs: ChannelPrefsPrefs = {
  channelSpectroDb: {
    "TW.NACB..BHZ": { mode: "manual", min: -20, max: 30 },
    "TW.YULB.00.HHZ": { mode: "auto", min: 0, max: 100 },
  },
  channelSpectroWindowS: { "TW.NACB..BHZ": 4, "IU.TATO.00.BHZ": 8 },
}

const keybindings: KeybindingsPrefs = {
  overrides: {
    "wave.zoom_in": { key: "=", mod: true },
    "wave.pan_left": { key: "a", anyShift: true },
  },
}

const layout: WorkspaceLayout = {
  rows: [{ nslc: "TW.NACB..BHZ", kind: "spectrogram" }],
  liveSpan: 600,
  filter: { kind: "bandpass", low_hz: 1, high_hz: 10, order: 4 },
  lastFilter: { kind: "highpass", low_hz: 0.5 },
  left: { tab: "channels", collapsed: true },
  eventPanel: {
    tab: "event",
    collapsed: false,
    open: {
      summary: false,
      events: true,
      picks: false,
      locate: true,
      magnitude: false,
    },
  },
  mapLegend: { locate: false, intensity: true },
  leftWidthPx: 455,
  rightWidthPx: 612,
  heli: {
    nslc: "TW.NACB..BHZ",
    follow: true,
    line_s: 900,
    span_h: 12,
    filter: { kind: "none" },
    kind: "wave",
  },
  autoSeen: { "auto-20261215-1": 3 },
}

const pages: { [K in CaseSection]: PageShape<K> } = {
  general,
  locate,
  display,
  channel_prefs: channelPrefs,
  map: { ...DEFAULT_MAP, base: "terrain", showLabels: false },
  keybindings,
  workspace: layout,
}

const sectionNames = Object.keys(pages) as CaseSection[]

it("round-trips every section from the page's shape", () => {
  for (const name of sectionNames) {
    const page = pages[name]
    expect(fromSection(name, toSection(name, page)), name).toEqual(page)
  }
})

it("round-trips every section from the store's shape", () => {
  const view = defaultConfigView()
  const stores: { [K in CaseSection]: StoreShape<K> } = {
    general: view.general,
    locate: view.locate,
    display: view.display,
    channel_prefs: {
      channels: {
        "TW.NACB.--.BHZ": {
          spectro_db: { mode: "manual", min: -20, max: 30 },
          spectro_window_s: 4,
        },
      },
    },
    map: view.map,
    keybindings: { overrides: { "global.save": { key: "s", mod: true } } },
    workspace: toSection("workspace", layout) as StoreShape<"workspace">,
  }
  for (const name of sectionNames) {
    const store = stores[name]
    expect(toSection(name, fromSection(name, store)), name).toEqual(store)
  }
})

it("gives the store's field names", () => {
  expect(toSection("general", general)).toEqual({
    locale: "ja",
    timezone: "utc",
    theme: "dark",
    run_in_background: false,
    hardware_acceleration: true,
  })
  expect(toSection("locate", locate)).toEqual({
    model: locate.model,
    station_terms: false,
  })
  expect(Object.keys(toSection("display", display))).toEqual([
    "density",
    "pick_display",
    "row_height_px",
    "startup_span_s",
    "spectro_palette",
    "spectro_db",
    "spectro_window_s",
  ])
  expect(toSection("map", pages.map)).toEqual({
    base: "terrain",
    show_catalog: DEFAULT_MAP.showCatalog,
    show_labels: false,
    show_circles: DEFAULT_MAP.showCircles,
    mode: "locate",
    intensity_scale: "cwa",
  })
  expect(Object.keys(toSection("workspace", layout))).toEqual([
    "rows",
    "live_span_s",
    "filter",
    "last_filter",
    "left",
    "event_panel",
    "map_legend",
    "left_width_px",
    "right_width_px",
    "heli",
    "auto_seen",
  ])
  expect(toSection("workspace", layout)).toMatchObject({
    left_width_px: 455,
    right_width_px: 612,
  })
})

it("merges the per-channel maps into one entry per channel", () => {
  expect(toSection("channel_prefs", channelPrefs)).toEqual({
    channels: {
      "TW.NACB..BHZ": {
        spectro_db: { mode: "manual", min: -20, max: 30 },
        spectro_window_s: 4,
      },
      "TW.YULB.00.HHZ": { spectro_db: { mode: "auto", min: 0, max: 100 } },
      "IU.TATO.00.BHZ": { spectro_window_s: 8 },
    },
  })
})

it("leaves data keys and nested values as they are", () => {
  const store = toSection("keybindings", keybindings)
  expect(store).toEqual({
    overrides: {
      "wave.zoom_in": { key: "=", mod: true },
      "wave.pan_left": { key: "a", any_shift: true },
    },
  })
  const doc = toSection("workspace", layout)
  expect(doc.auto_seen).toBe(layout.autoSeen)
  expect(doc.heli).toBe(layout.heli)
  expect(doc.event_panel).toBe(layout.eventPanel)
  expect(doc.map_legend).toBe(layout.mapLegend)
})

it("keeps missing fields missing and drops unknown ones", () => {
  expect(toSection("display", { rowHeightPx: null })).toEqual({
    row_height_px: null,
  })
  expect(fromSection("map", { show_labels: true })).toEqual({
    showLabels: true,
  })
  const withExtras = {
    ...layout,
    top: { tab: "map", collapsed: false, fraction: 0.4 },
    prefs: { runInBackground: true, hardwareAcceleration: true },
  } as WorkspaceLayout
  expect(toSection("workspace", withExtras)).toEqual(
    toSection("workspace", layout)
  )
  expect(
    fromSection("general", {
      locale: "en",
      future_field: 1,
    } as Partial<StoreShape<"general">>)
  ).toEqual({ locale: "en" })
  expect(toSection("channel_prefs", {})).toEqual({})
  expect(fromSection("keybindings", {})).toEqual({})
})
