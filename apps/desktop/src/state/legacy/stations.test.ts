import { expect, it } from "vitest"

import { defaultConfigView } from "@/engine/client.ts"
import type { KeyValueStore } from "../workspace.ts"
import { LEGACY_SECTIONS, legacyImportOf } from "./index.ts"
import section, {
  HISTORY_SELECTION_KEY,
  PICKER_MODE_KEY,
  isHistoryKey,
  readHistorySelection,
} from "./stations.section.ts"

function storageWith(values: Record<string, string>): KeyValueStore {
  return {
    getItem: (key) => values[key] ?? null,
    setItem: () => {},
  }
}

it("is found by the loader and imports the selection and picker mode", () => {
  expect(LEGACY_SECTIONS).toContain(section)
  const storage = storageWith({
    [HISTORY_SELECTION_KEY]: JSON.stringify([
      "earthscope-tw-fdsn|TW.NACB",
      "backup|TW.YULB",
    ]),
    [PICKER_MODE_KEY]: "list",
  })
  expect(
    legacyImportOf(defaultConfigView(), LEGACY_SECTIONS, storage)
  ).toContainEqual({
    section: "stations",
    data: {
      history_selection: ["earthscope-tw-fdsn|TW.NACB", "backup|TW.YULB"],
      picker_mode: "list",
      favourites: [],
    },
  })
})

it("imports the defaults when nothing usable was saved", () => {
  const defaults = { history_selection: [], picker_mode: "map", favourites: [] }
  const saved: Record<string, string>[] = [
    {},
    { [HISTORY_SELECTION_KEY]: "not json", [PICKER_MODE_KEY]: "grid" },
    { [HISTORY_SELECTION_KEY]: '{"a": 1}', [PICKER_MODE_KEY]: "map" },
  ]
  for (const values of saved) {
    expect(section.collect(storageWith(values))).toEqual(defaults)
  }
  expect(section.collect(null)).toEqual(defaults)
  const throwing: KeyValueStore = {
    getItem: () => {
      throw new Error("blocked")
    },
    setItem: () => {},
  }
  expect(section.collect(throwing)).toEqual(defaults)
})

it("keeps only keys the engine accepts, once each", () => {
  expect(
    readHistorySelection(
      storageWith({
        [HISTORY_SELECTION_KEY]: JSON.stringify([
          "src|TW.NACB",
          "src|TW.NACB",
          42,
          "TW.NACB",
          "|TW.NACB",
          "src|NACB",
          "src|TW.NA CB",
          "src|.NACB",
          "src|TW.",
          "src|TW.NACB.00",
          "src-2-fdsn|IU.TATO",
        ]),
      })
    )
  ).toEqual(["src|TW.NACB", "src-2-fdsn|IU.TATO"])
  expect(isHistoryKey("a|TW.NACB")).toBe(true)
  expect(isHistoryKey("a b|TW.NACB")).toBe(true)
  expect(isHistoryKey("a|TW .NACB")).toBe(false)
})
