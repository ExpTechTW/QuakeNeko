import { expect, it } from "vitest"

import {
  BUILTIN_SOURCES,
  defaultConfigView,
  MockEngine,
} from "@/engine/client.ts"
import { SOURCES_STORAGE_KEY } from "@/engine/sources.ts"
import type { KeyValueStore } from "../workspace.ts"
import { LEGACY_SECTIONS, legacyImportOf } from "./index.ts"
import section, { legacySources } from "./sources.section.ts"

function storageWith(text: string | null): KeyValueStore {
  return {
    getItem: (key) => (key === SOURCES_STORAGE_KEY ? text : null),
    setItem: () => {},
  }
}

const [EARTHSCOPE, EXPTECH] = BUILTIN_SOURCES.map(
  ({ streams: _streams, ...source }) => source
)

it("is found by the loader and imports qn.sources.v1", () => {
  expect(LEGACY_SECTIONS).toContain(section)
  const list = [{ ...EXPTECH!, enabled: false }, EARTHSCOPE!]
  expect(
    legacyImportOf(
      defaultConfigView(),
      LEGACY_SECTIONS,
      storageWith(JSON.stringify(list))
    )
  ).toContainEqual({ section: "sources", data: { sources: list } })
})

it("sends nothing to keep the engine's defaults for a missing or broken key", () => {
  for (const text of [null, "", "{", "{}", "[]", "[1, null]"]) {
    expect(section.collect(storageWith(text))).toEqual({})
  }
  expect(section.collect(null)).toEqual({})
})

it("keeps the order, the flags and the protocols, and clamps the poll interval", () => {
  const sources = legacySources(
    storageWith(
      JSON.stringify([
        { ...EARTHSCOPE!, enabled: false },
        { ...EXPTECH!, auto_connect: false },
        {
          id: "wws",
          name: "Local WWS",
          protocol: "winston",
          endpoint: "127.0.0.1:16022",
          poll_secs: 1,
        },
        { id: "no-endpoint", name: "Dropped", protocol: "seedlink" },
      ])
    )
  )
  expect(sources?.map((s) => s.id)).toEqual([
    "earthscope-tw",
    "exptech-studio",
    "wws",
  ])
  expect(sources?.[0]?.enabled).toBe(false)
  expect(sources?.[0]?.auto_connect).toBe(true)
  expect(sources?.[1]?.auto_connect).toBe(false)
  expect(sources?.[2]).toMatchObject({ protocol: "winston", poll_secs: 3 })
})

it("makes ids and names the engine accepts, so one bad entry cannot block the list", () => {
  const long = "x".repeat(70)
  const sources = legacySources(
    storageWith(
      JSON.stringify([
        { id: "my source/1", endpoint: "a.example:18000" },
        { id: "my source/1", endpoint: "b.example:18000" },
        { id: "", endpoint: "c.example:18000" },
        { id: long, name: "n".repeat(120), endpoint: "d.example:18000" },
        { id: "日本", endpoint: "e.example:18000" },
      ])
    )
  )
  const ids = sources?.map((s) => s.id) ?? []
  expect(ids).toEqual([
    "my-source-1",
    "my-source-1-2",
    "src-3",
    "x".repeat(64),
    "--",
  ])
  for (const id of ids) {
    expect(id).toMatch(/^[A-Za-z0-9._-]{1,64}$/)
  }
  expect(new Set(ids).size).toBe(ids.length)
  expect(sources?.[3]?.name).toHaveLength(100)
  expect(sources?.[0]?.name).toBe("a.example:18000")
})

it("an import lands in the mock store with the built-ins added back", async () => {
  const engine = new MockEngine()
  const view = await engine.config({
    type: "import_legacy",
    sections: [
      {
        section: "sources",
        data: section.collect(
          storageWith(
            JSON.stringify([{ id: "mine", endpoint: "127.0.0.1:18000" }])
          )
        ),
      },
    ],
  })
  expect(view.sources.map((s) => s.id)).toEqual([
    "mine",
    "earthscope-tw",
    "exptech-studio",
  ])
  expect(view.sources[0]?.streams).toEqual([])
  expect(view.legacy_pending).not.toContain("sources")
})
