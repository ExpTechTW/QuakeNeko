import { describe, expect, it } from "vitest"

import { FAULT_COLUMNS, faultsMw, parseFaults } from "./faults.ts"

const ROW = "143.2,38.1,5,193,14,81,40,25,12.5"

function faultsOf(text: string) {
  const parsed = parseFaults(text, "top_corner")
  if ("error" in parsed) {
    throw new Error(JSON.stringify(parsed.error))
  }
  return parsed.faults
}

const errorOf = (text: string) => {
  const parsed = parseFaults(text, "centre")
  return "error" in parsed ? parsed.error : null
}

describe("a pasted source model", () => {
  it("reads rows in the usual order, with any separator", () => {
    const [fault] = faultsOf(ROW)
    expect(fault).toEqual({
      lon: 143.2,
      lat: 38.1,
      depth_km: 5,
      strike: 193,
      dip: 14,
      rake: 81,
      length_km: 40,
      width_km: 25,
      slip_m: 12.5,
      start_s: 0,
      rise_s: 0,
      reference: "top_corner",
    })
    for (const separator of ["\t", " ", "; ", "   "]) {
      expect(faultsOf(ROW.replaceAll(",", separator))).toEqual([fault])
    }
  })

  it("takes the order from a first row with names", () => {
    const [fault] = faultsOf(
      [
        "Latitude,Longitude,Depth(km),Strike,Dip,Rake,Slip,Width,Length,note",
        "38.1,143.2,5,193,14,81,12.5,25,40,7",
      ].join("\r\n")
    )
    expect(fault).toEqual(faultsOf(ROW)[0])
  })

  it("skips blank lines and comments and reads the times", () => {
    const text = `# two\n\n${ROW},30,20\n${ROW}\n`
    expect(faultsOf(text).map((f) => [f.start_s, f.rise_s])).toEqual([
      [30, 20],
      [0, 0],
    ])
  })

  it("says what is wrong and where", () => {
    expect(errorOf(" \n# nothing\n")).toEqual({ kind: "empty" })
    expect(errorOf("lon,lat,strike\n1,2,3")).toEqual({
      kind: "column",
      column: "depth_km",
    })
    expect(errorOf(`${ROW}\n1,2,3`)).toEqual({ kind: "row", line: 2 })
    expect(errorOf(`${ROW}\n${ROW.replace("40", "x")}`)).toEqual({
      kind: "row",
      line: 2,
    })
    expect(errorOf(ROW.replace(",14,", ",95,"))).toEqual({
      kind: "range",
      line: 1,
      column: "dip",
    })
  })
})

it("adds up the moment of all rectangles", () => {
  const [fault] = faultsOf(ROW)
  // 30 GPa · 40 km · 25 km · 12.5 m = 3.75e20 N·m.
  expect(faultsMw([fault!], 30)).toBeCloseTo(
    (Math.log10(3.75e20) - 9.1) / 1.5,
    10
  )
  // Ten times the moment is 2/3 of a unit more.
  const ten = Array.from({ length: 10 }, () => fault!)
  expect(faultsMw(ten, 30) - faultsMw([fault!], 30)).toBeCloseTo(2 / 3, 10)
})

it("the usual order is the one the dialog shows", () => {
  expect(FAULT_COLUMNS.slice(0, 3)).toEqual(["lon", "lat", "depth_km"])
  expect(FAULT_COLUMNS).toHaveLength(11)
})
