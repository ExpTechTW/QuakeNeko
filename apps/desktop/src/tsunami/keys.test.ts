import { readFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"
import { expect, it } from "vitest"

import { mockEventRequest } from "@/engine/tsunamiMock.ts"
import { MOCK_CATALOG } from "@/engine/tsunamiMockCatalog.ts"
import { mockResolve } from "@/engine/tsunamiMockResolve.ts"
import {
  CAUTION_SECTION,
  METHOD_KEYS,
  PARAMETER_KEYS,
  WORD_KEYS,
} from "./keys.ts"

const HERE = dirname(fileURLToPath(import.meta.url))
const KEYS_RS = join(HERE, "../../../../crates/qn-tsunami/src/resolve/keys.rs")

it("the page knows every name the engine can send", () => {
  const source = readFileSync(KEYS_RS, "utf8")
  const list = (name: string) => {
    const body = new RegExp(`${name}: \\[&str; \\d+\\] = \\[([^\\]]*)\\]`).exec(
      source
    )?.[1]
    expect([name, body === undefined]).toEqual([name, false])
    return [...body!.matchAll(/"([^"]+)"/g)].map((m) => m[1]!).toSorted()
  }
  expect([...PARAMETER_KEYS].toSorted()).toEqual(list("PARAMETER_KEYS"))
  expect([...METHOD_KEYS].toSorted()).toEqual(list("METHOD_KEYS"))
  expect(Object.keys(CAUTION_SECTION).toSorted()).toEqual(list("CAUTION_KEYS"))
  // The names of the models and the relations come with the catalogue.
  const words = list("WORD_KEYS").filter(
    (word) =>
      !/^(tunami|jagurs|comcot|most|geo_|hy_|easy_|strasser|allen|blaser|murotani|thingbaijam|wells|yen)/.test(
        word
      )
  )
  expect([...WORD_KEYS].toSorted()).toEqual(words)
})

it("the mock speaks the engine's names", () => {
  const { setup } = mockResolve(mockEventRequest(), null)
  const names = new Set<string>(WORD_KEYS)
  for (const item of [...MOCK_CATALOG.models, ...MOCK_CATALOG.scalings]) {
    names.add(item.id)
  }
  for (const { key, method, value } of setup!.parameters) {
    expect(PARAMETER_KEYS).toContain(key)
    if (method !== "") {
      expect(METHOD_KEYS).toContain(method)
    }
    if (value.type === "word") {
      expect(names).toContain(value.value)
    }
  }
  for (const { key } of setup!.cautions) {
    expect(Object.keys(CAUTION_SECTION)).toContain(key)
  }
})
