import { expect, it } from "vitest"

import type { Station } from "./client.ts"
import {
  liveChannelKey,
  netStaKey,
  normalizeNslcKey,
  normLoc,
  nslcKey,
  stationId,
  stationKey,
  stationNslcs,
  stationOf,
  toNslc,
} from "./nslc.ts"

const NACB = { net: "TW", sta: "NACB", loc: "", cha: "BHZ" }
const TATO = { net: "IU", sta: "TATO", loc: "00", cha: "BH1" }

it("writes a key with two dots for an empty location", () => {
  expect(nslcKey(NACB)).toBe("TW.NACB..BHZ")
  expect(nslcKey(TATO)).toBe("IU.TATO.00.BH1")
})

it("round-trips keys and NSLCs", () => {
  for (const nslc of [NACB, TATO]) {
    expect(toNslc(nslcKey(nslc))).toEqual(nslc)
  }
  for (const key of ["TW.NACB..BHZ", "IU.TATO.00.BH1", ".STA..CHA"]) {
    const nslc = toNslc(key)
    expect(nslc).not.toBeNull()
    expect(nslcKey(nslc!)).toBe(key)
  }
})

it("reads a -- location as empty", () => {
  expect(toNslc("TW.NACB.--.BHZ")).toEqual(NACB)
  expect(nslcKey(toNslc("TW.NACB.--.BHZ")!)).toBe("TW.NACB..BHZ")
  expect(normalizeNslcKey("TW.NACB.--.BHZ")).toBe("TW.NACB..BHZ")
  expect(normLoc("--")).toBe("")
  expect(normLoc(" -- ")).toBe("")
  expect(
    liveChannelKey({ net: "TW", sta: "NACB", loc: "--", cha: "BHZ" })
  ).toBe("TW.NACB..BHZ")
})

it("rejects text that is not four parts with a station and a channel", () => {
  for (const text of [
    "",
    "TW.NACB.BHZ",
    "TW.NACB..BHZ.X",
    "TW..00.BHZ",
    "TW.NACB.00.",
  ]) {
    expect(toNslc(text)).toBeNull()
    expect(normalizeNslcKey(text)).toBeNull()
  }
})

it("parses as written: no trimming, no upper-casing, ?? kept", () => {
  expect(toNslc(" tw.nacb..bhz")).toEqual({
    net: " tw",
    sta: "nacb",
    loc: "",
    cha: "bhz",
  })
  expect(toNslc("TW.NACB.??.BHZ")?.loc).toBe("??")
  expect(nslcKey({ net: "tw", sta: "nacb", loc: "00", cha: "bhz" })).toBe(
    "tw.nacb.00.bhz"
  )
})

it("normalises user text by trimming the whole text only", () => {
  expect(normalizeNslcKey("  TW.NACB..BHZ  ")).toBe("TW.NACB..BHZ")
  expect(normalizeNslcKey("tw.nacb.00.bhz")).toBe("tw.nacb.00.bhz")
  expect(normalizeNslcKey("TW. NACB..BHZ")).toBe("TW. NACB..BHZ")
  expect(normalizeNslcKey("TW.NACB.??.BHZ")).toBe("TW.NACB.??.BHZ")
  expect(normalizeNslcKey("   ")).toBeNull()
})

it("upper-cases and trims every part of a live channel key", () => {
  expect(
    liveChannelKey({ net: " tw ", sta: "nacb ", loc: " 0a ", cha: "bhz" })
  ).toBe("TW.NACB.0A.BHZ")
  expect(liveChannelKey(TATO)).toBe("IU.TATO.00.BH1")
  expect(normLoc(" 0a ")).toBe("0A")
  expect(normLoc("")).toBe("")
})

it("reads a ?? location as empty in live channel keys only", () => {
  expect(normLoc("??")).toBe("")
  expect(normLoc(" ?? ")).toBe("")
  expect(normLoc("?")).toBe("?")
  expect(normLoc("???")).toBe("???")
  expect(
    liveChannelKey({ net: "TW", sta: "NACB", loc: "??", cha: "BHZ" })
  ).toBe("TW.NACB..BHZ")
  expect(
    liveChannelKey({ net: "TW", sta: "NACB", loc: " ?? ", cha: "bhz" })
  ).toBe("TW.NACB..BHZ")
})

it("takes NET.STA of a key, with or without a dot in the text", () => {
  for (const key of ["TW.NACB..BHZ", "IU.TATO.00.BH1", "TW.NACB"]) {
    const want = key.split(".").slice(0, 2).join(".")
    expect(stationKey(key)).toBe(want)
    expect(stationOf(key)).toBe(want)
  }
  expect(stationKey("TATO")).toBe("TATO")
  expect(stationOf("TATO")).toBe("TATO.")
  expect(stationKey("")).toBe("")
  expect(stationOf("")).toBe(".")
})

it("takes NET.STA and channel keys of a station", () => {
  const station: Station = {
    id: { net: "TW", sta: "YHNB" },
    name: "Yuanshan",
    channels: [
      { loc: "", cha: "BH1" },
      { loc: "00", cha: "HHZ" },
      { loc: "", cha: "BH1" },
    ],
  }
  expect(netStaKey({ net: "TW", sta: "NACB" })).toBe("TW.NACB")
  expect(stationId(station)).toBe("TW.YHNB")
  expect(stationNslcs(station)).toEqual([
    "TW.YHNB..BH1",
    "TW.YHNB.00.HHZ",
    "TW.YHNB..BH1",
  ])
  expect(stationNslcs({ ...station, channels: [] })).toEqual([])
})
