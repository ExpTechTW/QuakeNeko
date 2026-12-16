import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import { expect, it } from "vitest"

import { defaultConfigView } from "@/engine/client.ts"
import type { KeyValueStore } from "../workspace.ts"
import { WORKSPACE_STORAGE_KEY as STORAGE_KEY } from "./storage.ts"
import { LEGACY_SECTIONS, legacyImportOf } from "./index.ts"
import section, { DEFAULT_MAP, readMap } from "./map.section.ts"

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

it("is found by the loader and imports the workspace's map slice in snake_case", () => {
  expect(LEGACY_SECTIONS).toContain(section)
  const text = JSON.stringify({
    map: {
      base: "streets",
      showCatalog: false,
      showLabels: true,
      showCircles: false,
    },
  })
  const storage: KeyValueStore = {
    getItem: (key) => (key === STORAGE_KEY ? text : null),
    setItem: () => {},
  }
  expect(
    legacyImportOf(defaultConfigView(), LEGACY_SECTIONS, storage)
  ).toContainEqual({
    section: "map",
    data: {
      base: "streets",
      show_catalog: false,
      show_labels: true,
      show_circles: false,
    },
  })
})

it("matches the engine's port on its fixtures", () => {
  // crates/qn-engine/tests/config.rs: the_all_keys_fixture_imports_into_every_section
  expect(section.collect(fixture("all-keys.json"))).toEqual({
    base: "terrain",
    show_catalog: true,
    show_labels: false,
    show_circles: true,
  })
  // broken_legacy_values_fall_back_field_by_field
  const defaults = defaultConfigView().map
  expect(section.collect(fixture("invalid-values.json"))).toEqual(defaults)
  expect(section.collect(fixture("empty.json"))).toEqual(defaults)
  expect(section.collect(null)).toEqual(defaults)
})

it("reads each toggle on its own", () => {
  expect(readMap({ base: "terrain", showLabels: "no" })).toEqual({
    ...DEFAULT_MAP,
    base: "terrain",
  })
  expect(readMap([true])).toEqual(DEFAULT_MAP)
  expect(readMap(null)).toEqual(DEFAULT_MAP)
})
