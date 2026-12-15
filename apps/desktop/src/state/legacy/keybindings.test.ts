import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import { expect, it } from "vitest"

import { defaultConfigView } from "@/engine/client.ts"
import type { KeyValueStore } from "../workspace.ts"
import { LEGACY_SECTIONS, legacyImportOf } from "./index.ts"
import section, {
  KEYBINDINGS_STORAGE_KEY,
  readKeybindingOverrides,
} from "./keybindings.section.ts"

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

function withOverrides(text: string): KeyValueStore {
  return {
    getItem: (key) => (key === KEYBINDINGS_STORAGE_KEY ? text : null),
    setItem: () => {},
  }
}

it("is found by the loader and imports the overrides, each as the recorder saved it", () => {
  expect(LEGACY_SECTIONS).toContain(section)
  const storage = withOverrides(
    JSON.stringify({
      "wave.zoom_in": { key: "=", mod: true, shift: false, anyShift: true },
      "global.save": { key: "s", mod: true, shift: true },
      "no.such.action": { key: "x" },
    })
  )
  expect(
    legacyImportOf(defaultConfigView(), LEGACY_SECTIONS, storage)
  ).toContainEqual({
    section: "keybindings",
    // Only the modifiers that are on; `anyShift` belongs to the defaults.
    data: {
      overrides: {
        "wave.zoom_in": { key: "=", mod: true },
        "global.save": { key: "s", mod: true, shift: true },
      },
    },
  })
})

it("matches the engine's port on its fixtures", () => {
  // crates/qn-engine/tests/config.rs: the_all_keys_fixture_imports_into_every_section
  expect(section.collect(fixture("all-keys.json"))).toEqual({
    overrides: {
      "global.save": { key: "s", mod: true, shift: true },
      "wave.pick_p": { key: "q" },
      "wave.zoom_in": { key: "=", mod: true },
    },
  })
  // broken_legacy_values_fall_back_field_by_field
  expect(section.collect(fixture("invalid-values.json"))).toEqual({
    overrides: {},
  })
  expect(section.collect(fixture("empty.json"))).toEqual(
    defaultConfigView().keybindings
  )
  expect(section.collect(null)).toEqual({ overrides: {} })
})

it("gives no overrides for a broken or unreadable key", () => {
  expect(readKeybindingOverrides(withOverrides("{broken"))).toEqual({})
  expect(readKeybindingOverrides(withOverrides("[1,2]"))).toEqual({})
  expect(
    readKeybindingOverrides({
      getItem: () => {
        throw new Error("denied")
      },
      setItem: () => {},
    })
  ).toEqual({})
})
