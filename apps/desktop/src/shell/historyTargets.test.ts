import { expect, it } from "vitest"

import type { HistorySourceCatalog, Station } from "@/engine/client.ts"
import type { HistorySourceOption, SourceProtocol } from "@/engine/sources.ts"
import {
  buildHistoryTargets,
  historyKeySource,
  historyStationKey,
  listedHistoryKeys,
} from "./historyTargets.ts"

function station(net: string, sta: string, chas: string[] = []): Station {
  return {
    id: { net, sta },
    name: "",
    channels: chas.map((cha) => ({ loc: "", cha })),
  }
}

function source(
  id: string,
  protocol: SourceProtocol = "fdsn"
): HistorySourceOption {
  return { id, name: id, protocol, endpoint: "", filter: "" }
}

function catalogs(
  entries: Record<string, Station[]>
): Map<string, HistorySourceCatalog> {
  return new Map(
    Object.entries(entries).map(([id, stations]) => [
      id,
      { id, stations, error: null },
    ])
  )
}

it("keys a station by source id and NET.STA", () => {
  expect(historyStationKey("cwa", station("TW", "NACB"))).toBe("cwa|TW.NACB")
  expect(historyStationKey("", station("TW", "NACB"))).toBe("|TW.NACB")
})

it("reads the source id back from a key, up to the first bar", () => {
  expect(historyKeySource("cwa|TW.NACB")).toBe("cwa")
  expect(historyKeySource(historyStationKey("a.b", station("X", "Y")))).toBe(
    "a.b"
  )
  expect(historyKeySource("a|b|c")).toBe("a")
  expect(historyKeySource("|TW.NACB")).toBe("")
  expect(historyKeySource("TW.NACB")).toBe("")
  expect(historyKeySource("")).toBe("")
})

it("keeps only the selected keys of listed sources", () => {
  const selected = new Set(["a|TW.A", "gone|TW.B", "b|TW.C", "TW.D", "|TW.E"])
  const listed = listedHistoryKeys([source("a"), source("b")], selected)
  expect([...listed]).toEqual(["a|TW.A", "b|TW.C"])
  expect(selected.size).toBe(5)
  expect(listedHistoryKeys([], selected).size).toBe(0)
  expect(listedHistoryKeys([source("a")], new Set()).size).toBe(0)
})

it("fetches the channels of selected catalog stations, per source in order", () => {
  const nacb = station("TW", "NACB", ["HHZ", "HHN", "HHE"])
  const yulb = station("TW", "YULB", ["HHZ"])
  const targets = buildHistoryTargets(
    [source("b", "winston"), source("a")],
    catalogs({ a: [nacb, yulb], b: [yulb] }),
    new Set(["a|TW.NACB", "b|TW.YULB"])
  )
  expect(targets).toEqual([
    { source_id: "b", channels: ["TW.YULB..HHZ"] },
    {
      source_id: "a",
      channels: ["TW.NACB..HHZ", "TW.NACB..HHN", "TW.NACB..HHE"],
    },
  ])
})

it("gives a channel to the first source naming it and drops emptied sources", () => {
  const nacb = station("TW", "NACB", ["HHZ", "HHZ", "HHN"])
  const targets = buildHistoryTargets(
    [source("a", "winston"), source("b", "winston")],
    catalogs({ a: [nacb], b: [nacb] }),
    new Set(["a|TW.NACB", "b|TW.NACB"])
  )
  expect(targets).toEqual([
    { source_id: "a", channels: ["TW.NACB..HHZ", "TW.NACB..HHN"] },
  ])
})

it("asks an FDSN source for a whole station its catalog does not list", () => {
  const nacb = station("TW", "NACB", ["HHZ"])
  const targets = buildHistoryTargets(
    [source("f"), source("g"), source("w", "winston")],
    catalogs({ f: [nacb] }),
    new Set([
      "f|TW.NACB",
      "f|JP.ABC",
      "f|NODOT",
      "g|JP.ABC",
      "g|TW.NACB",
      "w|JP.XYZ",
    ])
  )
  // `JP.ABC` goes to `f` only; `g` has no catalog, so `TW.NACB` is a
  // wildcard there; a station key without a dot and a non-FDSN source get
  // none.
  expect(targets).toEqual([
    { source_id: "f", channels: ["TW.NACB..HHZ", "JP.ABC.*.*"] },
    { source_id: "g", channels: ["TW.NACB.*.*"] },
  ])
})

it("fetches nothing for unselected or channel-less stations", () => {
  const empty = station("TW", "EMPT")
  const nacb = station("TW", "NACB", ["HHZ"])
  expect(
    buildHistoryTargets(
      [source("f")],
      catalogs({ f: [empty, nacb] }),
      new Set(["f|TW.EMPT"])
    )
  ).toEqual([])
  expect(
    buildHistoryTargets([source("f")], catalogs({ f: [nacb] }), new Set())
  ).toEqual([])
  expect(buildHistoryTargets([], catalogs({ f: [nacb] }), new Set())).toEqual(
    []
  )
})
