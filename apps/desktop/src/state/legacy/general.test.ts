import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import { expect, it } from "vitest"

import { defaultConfigView } from "@/engine/client.ts"
import type { KeyValueStore } from "../workspace.ts"
import { WORKSPACE_STORAGE_KEY as STORAGE_KEY } from "./storage.ts"
import section, {
  readGeneral,
  readLocale,
  readTheme,
  readTimeZone,
} from "./general.section.ts"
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

function storageOf(items: Record<string, string>): KeyValueStore {
  return { getItem: (key) => items[key] ?? null, setItem: () => {} }
}

it("is found by the loader and imports the providers' keys and the shell's toggles", () => {
  expect(LEGACY_SECTIONS).toContain(section)
  const storage = storageOf({
    theme: "light",
    locale: "en",
    timezone: "utc",
    [STORAGE_KEY]: JSON.stringify({
      prefs: { runInBackground: false, hardwareAcceleration: false },
    }),
  })
  expect(
    legacyImportOf(defaultConfigView(), LEGACY_SECTIONS, storage)
  ).toContainEqual({
    section: "general",
    data: {
      locale: "en",
      timezone: "utc",
      theme: "light",
      run_in_background: false,
      hardware_acceleration: false,
    },
  })
})

it("matches the engine's port on its fixtures", () => {
  // crates/qn-engine/tests/config.rs: the_all_keys_fixture_imports_into_every_section
  expect(section.collect(fixture("all-keys.json"))).toEqual({
    locale: "ja",
    timezone: "utc",
    theme: "light",
    run_in_background: false,
    hardware_acceleration: true,
  })
  // broken_legacy_values_fall_back_field_by_field
  const defaults = defaultConfigView().general
  expect(section.collect(fixture("invalid-values.json"))).toEqual(defaults)
  expect(section.collect(fixture("empty.json"))).toEqual(defaults)
  expect(section.collect(null)).toEqual(defaults)
})

it("reads each key on its own; a theme never chosen is dark, as before the store", () => {
  const storage = storageOf({ theme: "system", locale: "xx", timezone: "utc" })
  expect(readTheme(storage)).toBe("system")
  expect(readLocale(storage)).toBe("zh-TW")
  expect(readTimeZone(storage)).toBe("utc")
  expect(readTimeZone(storageOf({ timezone: "Asia/Taipei" }))).toBe("taipei")
  expect(readTheme(storageOf({}))).toBe("dark")
  expect(readTheme(storageOf({ theme: "blue" }))).toBe("dark")
  const throwing: KeyValueStore = {
    getItem: () => {
      throw new Error("denied")
    },
    setItem: () => {},
  }
  expect(readGeneral(throwing)).toEqual({
    locale: "zh-TW",
    timezone: "taipei",
    theme: "dark",
    runInBackground: true,
    hardwareAcceleration: true,
  })
  expect(
    readGeneral(
      storageOf({
        [STORAGE_KEY]: JSON.stringify({ prefs: { runInBackground: 0 } }),
      })
    ).runInBackground
  ).toBe(true)
})
