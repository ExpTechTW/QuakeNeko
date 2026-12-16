import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import { expect, it } from "vitest"

import { defaultConfigView } from "@/engine/client.ts"
import type { KeyValueStore } from "../workspace.ts"
import { WORKSPACE_STORAGE_KEY as STORAGE_KEY } from "./storage.ts"
import { LEGACY_SECTIONS, legacyImportOf } from "./index.ts"
import section, { readLocatePrefs } from "./locate.section.ts"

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

it("is found by the loader and imports the workspace's locate prefs", () => {
  expect(LEGACY_SECTIONS).toContain(section)
  const storage = withPrefs({
    method: "sta_lta",
    model: "taiwan_1d",
    stationTerms: false,
  })
  expect(
    legacyImportOf(defaultConfigView(), LEGACY_SECTIONS, storage)
  ).toContainEqual({
    section: "locate",
    data: { method: "sta_lta", model: "taiwan_1d", station_terms: false },
  })
})

it("matches the engine's port on its fixtures", () => {
  // crates/qn-engine/tests/config.rs: the_all_keys_fixture_imports_into_every_section
  expect(section.collect(fixture("all-keys.json"))).toEqual({
    method: "phasenet",
    model: "tw_ps_h14",
    station_terms: true,
  })
  // broken_legacy_values_fall_back_field_by_field, and the empty storage:
  // the defaults of defaults-v1.json.
  const defaults = defaultConfigView().locate
  expect(section.collect(fixture("invalid-values.json"))).toEqual(defaults)
  expect(section.collect(fixture("empty.json"))).toEqual(defaults)
  expect(section.collect(null)).toEqual(defaults)
})

it("drops a method or model the engine does not know, field by field", () => {
  // The page kept any non-empty text; the engine would refuse the section.
  expect(
    readLocatePrefs({
      method: "magic",
      model: "tw_ps_h14",
      stationTerms: false,
    })
  ).toEqual({ method: "phasenet", model: "tw_ps_h14", stationTerms: false })
  expect(
    readLocatePrefs({ method: "sta_lta", model: "iasp91", stationTerms: "no" })
  ).toEqual({ method: "sta_lta", model: "taiwan_h14_1d", stationTerms: true })
})
