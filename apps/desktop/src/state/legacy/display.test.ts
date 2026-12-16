import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import { expect, it } from "vitest"

import { defaultConfigView } from "@/engine/client.ts"
import type { KeyValueStore } from "../workspace.ts"
import { WORKSPACE_STORAGE_KEY as STORAGE_KEY } from "./storage.ts"
import section, { readDisplayPrefs } from "./display.section.ts"
import { LEGACY_SECTIONS, legacyImportOf } from "./index.ts"

/** A legacy `localStorage` fixture of the engine's port of these readers. */
function fixture(name: string): KeyValueStore {
  const text = readFileSync(
    resolve(
      dirname(fileURLToPath(import.meta.url)),
      "../../../../../crates/qn-engine/tests/fixtures/settings/legacy",
      name
    ),
    "utf8"
  )
  const items = JSON.parse(text) as Record<string, string>
  return { getItem: (key) => items[key] ?? null, setItem: () => {} }
}

function withPrefs(prefs: unknown): KeyValueStore {
  const text = JSON.stringify({ prefs })
  return {
    getItem: (key) => (key === STORAGE_KEY ? text : null),
    setItem: () => {},
  }
}

it("is found by the loader and imports the workspace's display prefs in snake_case", () => {
  expect(LEGACY_SECTIONS).toContain(section)
  const storage = withPrefs({
    pickDisplay: "current",
    rowHeightPx: 96,
    startupSpanS: 3600,
    spectroPalette: "swarm",
    spectroDb: { mode: "manual", min: 15, max: 85 },
    spectroWindowS: 10,
  })
  expect(
    legacyImportOf(defaultConfigView(), LEGACY_SECTIONS, storage)
  ).toContainEqual({
    section: "display",
    data: {
      pick_display: "current",
      row_height_px: 96,
      startup_span_s: 3600,
      spectro_palette: "swarm",
      spectro_db: { mode: "manual", min: 15, max: 85 },
      spectro_window_s: 10,
    },
  })
})

it("matches the engine's port on its fixtures", () => {
  // crates/qn-engine/tests/config.rs: the_all_keys_fixture_imports_into_every_section
  expect(section.collect(fixture("all-keys.json"))).toEqual({
    pick_display: "current",
    row_height_px: 120,
    startup_span_s: 900,
    spectro_palette: "viridis",
    spectro_db: { mode: "manual", min: -20, max: 80 },
    spectro_window_s: 2,
  })
  // broken_legacy_values_fall_back_field_by_field: clamped as the page did,
  // then to the engine's one day; a broken range keeps its mode.
  expect(section.collect(fixture("invalid-values.json"))).toEqual({
    pick_display: "all",
    row_height_px: 360,
    startup_span_s: 86_400,
    spectro_palette: "inferno",
    spectro_db: { mode: "manual", min: 0, max: 100 },
    spectro_window_s: 5,
  })
  const defaults = defaultConfigView().display
  expect(section.collect(fixture("empty.json"))).toEqual(defaults)
  expect(section.collect(null)).toEqual(defaults)
})

it("reads each field as the page did, on its own", () => {
  expect(readDisplayPrefs({ rowHeightPx: null, startupSpanS: 0.1 })).toEqual({
    pickDisplay: "all",
    rowHeightPx: null,
    startupSpanS: 0.5,
    spectroPalette: "inferno",
    spectroDb: { mode: "auto", min: 0, max: 100 },
    spectroWindowS: 5,
  })
  const read = readDisplayPrefs({
    rowHeightPx: 10,
    startupSpanS: "long",
    spectroWindowS: 0.1,
    spectroDb: { mode: "manual", min: -500, max: 30 },
  })
  expect(read.rowHeightPx).toBe(48)
  expect(read.startupSpanS).toBe(600)
  expect(read.spectroWindowS).toBe(0.25)
  expect(read.spectroDb).toEqual({ mode: "manual", min: -240, max: 30 })
})
