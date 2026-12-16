import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import { expect, it } from "vitest"

import { defaultConfigView, MockEngine } from "@/engine/client.ts"
import { ConfigMirror } from "../config.ts"
import { pageChannelPrefs } from "../prefs.ts"
import type { KeyValueStore } from "../workspace.ts"
import { WORKSPACE_STORAGE_KEY as STORAGE_KEY } from "./storage.ts"
import section, {
  channelPrefsSection,
  readChannelPrefs,
} from "./channel_prefs.section.ts"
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

const PREFS = {
  spectroDb: { mode: "manual", min: -20, max: 80 },
  channelSpectroDb: {
    "TW.NACB..BHZ": { mode: "manual", min: -10, max: 60 },
    "IU.TATO.00.BHZ": { mode: "auto" },
  },
  channelSpectroWindowS: { "TW.NACB..BHZ": 4, "TW.SSLB..BHZ": 10 },
}

it("is found by the loader and keys channels as the store does", () => {
  expect(LEGACY_SECTIONS).toContain(section)
  expect(
    legacyImportOf(defaultConfigView(), LEGACY_SECTIONS, withPrefs(PREFS))
  ).toContainEqual({
    section: "channel_prefs",
    data: {
      channels: {
        "TW.NACB.--.BHZ": {
          spectro_db: { mode: "manual", min: -10, max: 60 },
          spectro_window_s: 4,
        },
        // A partial range takes the global range's bounds, as the page read it.
        "IU.TATO.00.BHZ": { spectro_db: { mode: "auto", min: -20, max: 80 } },
        "TW.SSLB.--.BHZ": { spectro_window_s: 10 },
      },
    },
  })
})

it("matches the engine's port on its fixtures", () => {
  // crates/qn-engine/tests/config.rs: the_all_keys_fixture_imports_into_every_section
  expect(section.collect(fixture("all-keys.json"))).toEqual({
    channels: {
      "TW.NACB.--.BHZ": { spectro_window_s: 10 },
      "TW.SSLB.--.BHZ": {
        spectro_db: { mode: "manual", min: -10, max: 60 },
        spectro_window_s: 4,
      },
    },
  })
  // broken_legacy_values_fall_back_field_by_field: a key that is not an NSLC,
  // a range that is not an object and a window of 0 are all dropped.
  expect(section.collect(fixture("invalid-values.json"))).toEqual({
    channels: {},
  })
  expect(section.collect(fixture("empty.json"))).toEqual({ channels: {} })
  expect(section.collect(null)).toEqual({ channels: {} })
})

it("upper-cases keys and merges the two spellings of one channel", () => {
  const prefs = {
    channelSpectroDb: { "tw.nacb..bhz": { mode: "manual", min: 1, max: 9 } },
    channelSpectroWindowS: { "TW.NACB.--.BHZ": 8, "no.dots": 2 },
  }
  expect(Object.keys(readChannelPrefs(prefs).channelSpectroWindowS)).toEqual([
    "TW.NACB.--.BHZ",
    "no.dots",
  ])
  expect(channelPrefsSection(prefs)).toEqual({
    channels: {
      "TW.NACB.--.BHZ": {
        spectro_db: { mode: "manual", min: 1, max: 9 },
        spectro_window_s: 8,
      },
    },
  })
})

it("the imported overrides apply to the page's row keys again", async () => {
  // The page's rows keep an empty location as `..`: the settings a user
  // tuned before P12 still reach those rows after the import.
  const engine = new MockEngine()
  const mirror = new ConfigMirror(() => null)
  mirror.receiveView(
    await engine.config({
      type: "import_legacy",
      sections: [
        { section: "channel_prefs", data: section.collect(withPrefs(PREFS)) },
      ],
    })
  )
  const page = pageChannelPrefs(mirror.getState().view.channel_prefs)
  expect(page.channelSpectroDb["TW.NACB..BHZ"]).toEqual({
    mode: "manual",
    min: -10,
    max: 60,
  })
  expect(page.channelSpectroWindowS).toEqual({
    "TW.NACB..BHZ": 4,
    "TW.SSLB..BHZ": 10,
  })
})
