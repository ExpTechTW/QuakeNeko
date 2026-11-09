import { expect, it } from "vitest"

import { originCollection, stationCollection } from "./overlay.ts"

it("drops stations without coordinates and keeps the code", () => {
  const collection = stationCollection([
    {
      id: { net: "TW", sta: "NACB" },
      name: "NACB",
      channels: [],
    },
    {
      id: { net: "TW", sta: "YHNB" },
      name: "Yilan",
      lat: 24.67,
      lon: 121.76,
      channels: [],
    },
  ])
  expect(collection.features).toEqual([
    {
      type: "Feature",
      geometry: { type: "Point", coordinates: [121.76, 24.67] },
      properties: { code: "TW.YHNB" },
    },
  ])
})

it("draws an origin only when both coordinates exist", () => {
  expect(originCollection(null).features).toEqual([])
  expect(originCollection({ lat: null, lon: 121 }).features).toEqual([])
  expect(originCollection({ lat: 23.7, lon: 121.2 }).features).toEqual([
    {
      type: "Feature",
      geometry: { type: "Point", coordinates: [121.2, 23.7] },
      properties: { code: "" },
    },
  ])
})
