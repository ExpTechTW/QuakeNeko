import { expect, it } from "vitest"

import type { EventView, Station } from "@/engine/client.ts"
import type { WaveRow } from "@/state/workspace.ts"
import {
  commonKind,
  componentRank,
  distanceKm,
  epicentreOf,
  labelCaption,
  ROW_MIN_PX,
  rowAtY,
  rowLayout,
  sameOrder,
  sortRows,
  visibleRange,
} from "./rows.ts"

function rows(...nslcs: string[]): WaveRow[] {
  return nslcs.map((nslc) => ({ nslc, kind: "wave" }))
}

it("shares the height between rows until a row would be under 48 px", () => {
  expect(ROW_MIN_PX).toBe(48)
  expect(rowLayout(8, 520)).toEqual({
    rowPx: 65,
    contentPx: 520,
    scrolls: false,
  })
  expect(rowLayout(10, 480)).toEqual({
    rowPx: 48,
    contentPx: 480,
    scrolls: false,
  })
  expect(rowLayout(11, 480)).toEqual({
    rowPx: 48,
    contentPx: 528,
    scrolls: true,
  })
  expect(rowLayout(30, 500)).toEqual({
    rowPx: 48,
    contentPx: 1440,
    scrolls: true,
  })
  expect(rowLayout(0, 500)).toEqual({ rowPx: 48, contentPx: 0, scrolls: false })
  expect(rowLayout(4, 0).contentPx).toBe(0)
})

it("applies fixed channel row heights with clamping and scrolling", () => {
  expect(rowLayout(4, 500, { fixedPx: 160 })).toEqual({
    rowPx: 160,
    contentPx: 640,
    scrolls: true,
  })
  expect(rowLayout(2, 500, { fixedPx: 120 })).toEqual({
    rowPx: 120,
    contentPx: 240,
    scrolls: false,
  })
  expect(rowLayout(3, 500, { fixedPx: 20 })).toEqual({
    rowPx: 48,
    contentPx: 144,
    scrolls: false,
  })
  expect(rowLayout(3, 500, { fixedPx: 999 })).toEqual({
    rowPx: 360,
    contentPx: 1080,
    scrolls: true,
  })
  expect(rowLayout(8, 520, { fixedPx: null })).toEqual({
    rowPx: 65,
    contentPx: 520,
    scrolls: false,
  })
})

it("finds the row under a height and the rows in view", () => {
  expect(rowAtY(0, 48, 3)).toBe(0)
  expect(rowAtY(47.9, 48, 3)).toBe(0)
  expect(rowAtY(48, 48, 3)).toBe(1)
  expect(rowAtY(143.9, 48, 3)).toBe(2)
  expect(rowAtY(144, 48, 3)).toBeNull()
  expect(rowAtY(-1, 48, 3)).toBeNull()
  expect(rowAtY(10, 0, 3)).toBeNull()
  // 30 rows of 48 px in a 500 px viewport scrolled by 100 px: rows 2..12.
  expect(visibleRange(100, 500, 48, 30)).toEqual({ first: 2, last: 12 })
  expect(visibleRange(0, 520, 65, 8)).toEqual({ first: 0, last: 7 })
  expect(visibleRange(1000, 500, 48, 30)).toEqual({ first: 20, last: 29 })
  expect(visibleRange(0, 500, 48, 0)).toEqual({ first: 0, last: -1 })
})

it("reports the view type the selected rows share", () => {
  const list: WaveRow[] = [
    { nslc: "TW.A..BHZ", kind: "wave" },
    { nslc: "TW.B..BHZ", kind: "wave" },
    { nslc: "TW.C..BHZ", kind: "spectrogram" },
  ]
  expect(commonKind(list, [])).toBeNull()
  expect(commonKind(list, ["TW.A..BHZ", "TW.B..BHZ"])).toBe("wave")
  expect(commonKind(list, ["TW.C..BHZ"])).toBe("spectrogram")
  expect(commonKind(list, ["TW.A..BHZ", "TW.C..BHZ"])).toBe("mixed")
  expect(commonKind(list, ["TW.GONE..BHZ"])).toBeNull()
})

const stations: Station[] = [
  {
    id: { net: "TW", sta: "NACB" },
    name: "",
    lat: 24.173,
    lon: 121.595,
    channels: [],
  },
  {
    id: { net: "TW", sta: "KMNB" },
    name: "",
    lat: 24.464,
    lon: 118.388,
    channels: [],
  },
  {
    id: { net: "TW", sta: "YULB" },
    name: "",
    lat: 23.392,
    lon: 121.298,
    channels: [],
  },
  {
    id: { net: "IU", sta: "TATO" },
    name: "",
    lat: 24.975,
    lon: 121.497,
    channels: [],
  },
  { id: { net: "TW", sta: "NOPOS" }, name: "", channels: [] },
]

it("sorts by station code with components Z, N, E", () => {
  const list = rows(
    "TW.YULB..BHE",
    "TW.KMNB..BHZ",
    "TW.YULB..BHZ",
    "IU.TATO.00.BHZ",
    "TW.YULB..BHN"
  )
  expect(
    sortRows(list, "station", { stations, epicentre: null, picks: [] }).map(
      (row) => row.nslc
    )
  ).toEqual([
    "TW.KMNB..BHZ",
    "IU.TATO.00.BHZ",
    "TW.YULB..BHZ",
    "TW.YULB..BHN",
    "TW.YULB..BHE",
  ])
  expect(componentRank("BHZ")).toBe(0)
  expect(componentRank("BH1")).toBe(1)
  expect(componentRank("HHE")).toBe(2)
  expect(componentRank("BHX")).toBe(3)
})

it("sorts by epicentral distance, unknown positions last", () => {
  const list = rows(
    "TW.KMNB..BHZ",
    "TW.NOPOS..BHZ",
    "IU.TATO.00.BHZ",
    "TW.NACB..BHN",
    "TW.NACB..BHZ",
    "TW.YULB..BHZ"
  )
  const hualien = { lat: 23.95, lon: 121.6 }
  expect(
    sortRows(list, "distance", { stations, epicentre: hualien, picks: [] }).map(
      (row) => row.nslc
    )
  ).toEqual([
    "TW.NACB..BHZ",
    "TW.NACB..BHN",
    "TW.YULB..BHZ",
    "IU.TATO.00.BHZ",
    "TW.KMNB..BHZ",
    "TW.NOPOS..BHZ",
  ])
  // Without an epicentre every distance is unknown: station-code order.
  expect(
    sortRows(list, "distance", { stations, epicentre: null, picks: [] }).map(
      (row) => row.nslc
    )
  ).toEqual(
    sortRows(list, "station", { stations, epicentre: null, picks: [] }).map(
      (row) => row.nslc
    )
  )
  expect(distanceKm({ lat: 0, lon: 0 }, { lat: 0, lon: 1 })).toBeCloseTo(
    111.19,
    1
  )
  expect(distanceKm(hualien, hualien)).toBe(0)
})

it("sorts by the station's first P, stations without P last", () => {
  const list = rows(
    "TW.KMNB..BHZ",
    "TW.YULB..BHZ",
    "TW.NACB..BHZ",
    "TW.NACB..BHE"
  )
  const picks = [
    { nslc: "TW.YULB..BHZ", phase: "P", time: 105 },
    { nslc: "TW.NACB..BHN", phase: "P", time: 101 },
    { nslc: "TW.NACB..BHZ", phase: "S", time: 99 },
    { nslc: "TW.YULB..BHZ", phase: "P", time: 104 },
  ]
  expect(
    sortRows(list, "p_time", { stations, epicentre: null, picks }).map(
      (row) => row.nslc
    )
  ).toEqual(["TW.NACB..BHZ", "TW.NACB..BHE", "TW.YULB..BHZ", "TW.KMNB..BHZ"])
  const same = rows("TW.A..BHZ")
  expect(sameOrder(same, [...same])).toBe(true)
  expect(sameOrder(same, rows("TW.A..BHZ"))).toBe(false)
})

it("takes the epicentre from the origin, else the catalogue reference", () => {
  const base = { origin: null, reference: null } as unknown as EventView
  expect(epicentreOf(null)).toBeNull()
  expect(epicentreOf(base)).toBeNull()
  const reference = {
    ...base,
    reference: {
      catalog_id: "x",
      time: 0,
      lat: 23.9,
      lon: 121.6,
      depth_km: 10,
      magnitude: 4,
      mag_type: "mb",
      place: "",
    },
  } as EventView
  expect(epicentreOf(reference)).toEqual({ lat: 23.9, lon: 121.6 })
  const located = {
    ...reference,
    origin: { lat: 24.0, lon: 121.7 },
  } as unknown as EventView
  expect(epicentreOf(located)).toEqual({ lat: 24.0, lon: 121.7 })
  const unlocated = {
    ...reference,
    origin: { lat: null, lon: null },
  } as unknown as EventView
  expect(epicentreOf(unlocated)).toEqual({ lat: 23.9, lon: 121.6 })
})

it("moves the most severe caption that does not fit to the label", () => {
  expect(labelCaption([])).toBeNull()
  expect(labelCaption([{ caption: "empty", fits: true }])).toBeNull()
  expect(
    labelCaption([
      { caption: "loading", fits: false },
      { caption: "empty", fits: false },
      { caption: "failed", fits: true },
    ])
  ).toBe("empty")
  expect(
    labelCaption([
      { caption: "failed", fits: false },
      { caption: "empty", fits: false },
    ])
  ).toBe("failed")
})
