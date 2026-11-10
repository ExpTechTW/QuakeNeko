import { expect, it } from "vitest"

import {
  catalogCollection,
  catalogRadius,
  originCollection,
  stationCollection,
} from "./overlay.ts"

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

it("sizes a catalogue circle from magnitude and clamps it", () => {
  expect(catalogRadius(null)).toBe(4)
  expect(catalogRadius(Number.NaN)).toBe(4)
  expect(catalogRadius(3)).toBe(4)
  expect(catalogRadius(0)).toBe(4)
  expect(catalogRadius(4.2)).toBeCloseTo(7.6)
  expect(catalogRadius(5)).toBe(10)
  expect(catalogRadius(8)).toBe(18)
  expect(catalogRadius(10)).toBe(18)
})

it("skips earthquakes without a position and keeps a null magnitude", () => {
  const collection = catalogCollection([
    {
      id: "bad",
      time: 1,
      lat: Number.NaN,
      lon: 121,
      depth_km: null,
      magnitude: 4.2,
      mag_type: "mb",
      place: "nowhere",
    },
    {
      id: "far",
      time: 2,
      lat: 23,
      lon: Number.POSITIVE_INFINITY,
      depth_km: null,
      magnitude: 4,
      mag_type: "mb",
      place: "nowhere",
    },
    {
      id: "none",
      time: 10,
      lat: 23.1,
      lon: 121.2,
      depth_km: null,
      magnitude: null,
      mag_type: null,
      place: "Taitung",
    },
    {
      id: "ok",
      time: 20,
      lat: 24,
      lon: 121.5,
      depth_km: 8,
      magnitude: 5,
      mag_type: "mb",
      place: "Hualien",
    },
  ])
  expect(collection.features).toEqual([
    {
      type: "Feature",
      geometry: { type: "Point", coordinates: [121.2, 23.1] },
      properties: {
        id: "none",
        magnitude: null,
        time: 10,
        place: "Taitung",
        radius: 4,
      },
    },
    {
      type: "Feature",
      geometry: { type: "Point", coordinates: [121.5, 24] },
      properties: {
        id: "ok",
        magnitude: 5,
        time: 20,
        place: "Hualien",
        radius: 10,
      },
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
