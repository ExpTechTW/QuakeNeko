import { describe, expect, it } from "vitest"

import type { FieldPicture, TsunamiFault } from "@/engine/tsunami.ts"
import {
  areaRing,
  auxiliaryPlane,
  doubleCouple,
  faultRing,
  finestValue,
  imageCorners,
  lonNear,
  mercatorY,
  onMap,
  sourceArea,
  valueAt,
} from "./geo.ts"
import { markFeatures } from "./mapLayers.ts"
import { coveredPixels } from "./mapRasters.ts"

function picture(
  area: { west: number; east: number; south: number; north: number },
  width: number,
  height: number,
  data = Array.from({ length: width * height }, (_, i) => i)
): FieldPicture {
  return { ...area, width, height, time_s: null, data: new Float32Array(data) }
}

const FAULT: TsunamiFault = {
  lon: 142,
  lat: 38,
  depth_km: 10,
  reference: "top_corner",
  strike: 0,
  dip: 60,
  rake: 90,
  length_km: 111.195,
  width_km: 40,
  slip_m: 2,
  start_s: 0,
  rise_s: 0,
}

describe("areas on the map", () => {
  it("a picture's corners go clockwise from the north-west", () => {
    const area = { west: 118, east: 126, south: 20, north: 27 }
    expect(imageCorners(area)).toEqual([
      [118, 27],
      [126, 27],
      [126, 20],
      [118, 20],
    ])
    expect(areaRing(area)).toHaveLength(5)
  })

  it("an area across 180° keeps its width", () => {
    const pacific = { west: 150, east: 250, south: -10, north: 60 }
    expect(onMap(pacific)).toMatchObject({ west: -210, east: -110 })
    const near = { west: 140, east: 190, south: 0, north: 40 }
    expect(onMap(near)).toMatchObject({ west: 140, east: 190 })
    expect(lonNear(-170, 175)).toBe(190)
    expect(lonNear(190, -150)).toBe(-170)
  })

  it("Web Mercator's y is odd and grows faster than the latitude", () => {
    expect(mercatorY(0)).toBeCloseTo(0, 12)
    expect(mercatorY(-45)).toBeCloseTo(-mercatorY(45), 12)
    // ln(1 + √2) at 45°.
    expect(mercatorY(45)).toBeCloseTo(Math.log(1 + Math.SQRT2), 12)
  })
})

describe("the value under the pointer", () => {
  const area = { west: 170, east: 190, south: -40, north: 40 }

  it("reads rows from the north, even in Mercator's y", () => {
    const field = picture(area, 2, 4)
    expect(valueAt(field, 171, 39)).toBe(0)
    expect(valueAt(field, 189, 39)).toBe(1)
    expect(valueAt(field, 171, -39)).toBe(6)
    // The second of four rows ends at the equator, not at a quarter.
    expect(valueAt(field, 171, 0.1)).toBe(2)
    expect(valueAt(field, 171, -0.1)).toBe(4)
    const quarter = mercatorY(40) / 2
    const lat =
      (2 * Math.atan(Math.exp(quarter)) - Math.PI / 2) * (180 / Math.PI)
    expect(lat).toBeGreaterThan(20)
    expect(valueAt(field, 171, lat + 0.01)).toBe(0)
    expect(valueAt(field, 171, lat - 0.01)).toBe(2)
  })

  it("finds a place on the other side of 180°, and nothing outside", () => {
    const field = picture(area, 2, 1)
    expect(valueAt(field, -175, 0)).toBe(1)
    expect(valueAt(field, 160, 0)).toBeNull()
    expect(valueAt(field, 175, 50)).toBeNull()
  })

  it("the finest grid with a value counts", () => {
    const outer = picture(area, 1, 1, [1])
    const inner = picture({ west: 178, east: 182, south: -4, north: 4 }, 2, 1, [
      Number.NaN,
      5,
    ])
    expect(finestValue([outer, inner], -179, 0)).toBe(5)
    expect(finestValue([outer, inner], 179, 0)).toBe(1)
    expect(finestValue([outer, inner], 100, 0)).toBeNull()
  })
})

describe("pixels that a finer grid covers", () => {
  const outer = picture({ west: 0, east: 10, south: -5, north: 5 }, 10, 10)

  it("are only those that lie in it whole", () => {
    const inner = picture({ west: 2.5, east: 6, south: -5, north: 5 }, 1, 1)
    expect(coveredPixels(outer, inner)).toEqual([3, 0, 6, 10])
    const turned = picture({ west: 362, east: 366, south: -5, north: 5 }, 1, 1)
    expect(coveredPixels(outer, turned)).toEqual([2, 0, 6, 10])
  })

  it("are none for a grid that is smaller than a pixel or outside", () => {
    const small = picture({ west: 2.2, east: 2.8, south: 0, north: 1 }, 1, 1)
    expect(coveredPixels(outer, small)).toBeNull()
    const away = picture({ west: 20, east: 30, south: 0, north: 1 }, 1, 1)
    expect(coveredPixels(outer, away)).toBeNull()
  })
})

describe("a fault seen from above", () => {
  it("dips to the right of its strike, from the upper edge", () => {
    const [start, end, far, back, close] = faultRing(FAULT)
    expect(start).toEqual([142, 38])
    // Northwards by one degree.
    expect(end![0]).toBeCloseTo(142, 10)
    expect(end![1]).toBeCloseTo(39, 4)
    // 40 km down a dip of 60° is 20 km across, to the east.
    const east = 20 / (111.195 * Math.cos((38 * Math.PI) / 180))
    expect(far![0]).toBeCloseTo(142 + east, 4)
    expect(back![1]).toBeCloseTo(38, 6)
    expect(close).toEqual(start)
  })

  it("lies where its reference point says", () => {
    const middle = (fault: TsunamiFault) => {
      const ring = faultRing(fault).slice(0, 4)
      return [0, 1].map(
        (k) => ring.reduce((sum, corner) => sum + corner[k]!, 0) / 4
      )
    }
    const [lon, lat] = middle({ ...FAULT, reference: "centre", strike: 211 })
    expect(lon).toBeCloseTo(142, 10)
    expect(lat).toBeCloseTo(38, 10)
    const [start, end] = faultRing({ ...FAULT, reference: "top_centre" })
    expect((start![1] + end![1]) / 2).toBeCloseTo(38, 10)
    expect(start![0]).toBeCloseTo(142, 10)
  })

  it("its area has as much sea again around it", () => {
    const area = sourceArea([FAULT])!
    expect(area.south).toBeCloseTo(37, 3)
    expect(area.north).toBeCloseTo(40, 3)
    expect(area.west).toBeCloseTo(141, 3)
    expect(sourceArea([])).toBeNull()
    const point = sourceArea([{ ...FAULT, length_km: 1, width_km: 1 }])!
    expect(point.north - point.south).toBeGreaterThan(0.6)
    // Rectangles on both sides of 180° are one source.
    const across = sourceArea([
      { ...FAULT, lon: 179.9 },
      { ...FAULT, lon: -179.9 },
    ])!
    expect(across.east - across.west).toBeLessThan(4)
  })
})

describe("mechanisms", () => {
  /** The moment tensor of a plane from its normal and slip, as a reference. */
  const tensor = (strike: number, dip: number, rake: number) => {
    const [s, d, r] = [strike, dip, rake].map((v) => (v * Math.PI) / 180)
    const normal = [
      -Math.sin(d!) * Math.sin(s!),
      Math.sin(d!) * Math.cos(s!),
      -Math.cos(d!),
    ]
    const slip = [
      Math.cos(r!) * Math.cos(s!) + Math.cos(d!) * Math.sin(r!) * Math.sin(s!),
      Math.cos(r!) * Math.sin(s!) - Math.cos(d!) * Math.sin(r!) * Math.cos(s!),
      -Math.sin(r!) * Math.sin(d!),
    ]
    const at = (i: number, j: number) =>
      normal[i]! * slip[j]! + normal[j]! * slip[i]!
    return [at(0, 0), at(1, 1), at(2, 2), at(0, 1), at(0, 2), at(1, 2)]
  }
  const PLANES = [
    [57, 61, 104],
    [211, 32, 66],
    [0, 90, 0],
    [193, 14, 81],
    [300, 45, -90],
    [10, 70, -160],
  ] as const

  it("the tensor is the one of the plane's normal and slip", () => {
    for (const [strike, dip, rake] of PLANES) {
      doubleCouple(strike, dip, rake).forEach((v, i) => {
        expect(v).toBeCloseTo(tensor(strike, dip, rake)[i]!, 10)
      })
    }
  })

  it("the other plane has the same tensor and leads back", () => {
    for (const [strike, dip, rake] of PLANES) {
      const other = auxiliaryPlane(strike, dip, rake)
      doubleCouple(other.strike, other.dip, other.rake).forEach((v, i) => {
        expect(v).toBeCloseTo(doubleCouple(strike, dip, rake)[i]!, 6)
      })
      expect(other.dip).toBeGreaterThanOrEqual(0)
      expect(other.dip).toBeLessThanOrEqual(90 + 1e-9)
    }
    // GCMT's Tohoku solution: 203/10/88 and 25/80/90.
    const tohoku = auxiliaryPlane(203, 10, 88)
    expect(tohoku.strike).toBeCloseTo(25, 0)
    expect(tohoku.dip).toBeCloseTo(80, 0)
    expect(tohoku.rake).toBeCloseTo(90.4, 0)
  })
})

describe("the marks of a run", () => {
  it("lie on the outer grid's side of 180° with their class and index", () => {
    const features = markFeatures({
      epicentre: { lat: 0, lon: 170 },
      faults: [{ ...FAULT, lon: -179 }],
      grids: [{ west: 160, east: 200, south: -10, north: 10 }],
      coast: [
        { lat: 1, lon: -175, height_m: 2, arrival_s: 60, cell_km: 1 },
        { lat: 1, lon: 165, height_m: 0.1, arrival_s: null, cell_km: 1 },
      ],
      zones: [
        {
          id: "z",
          name: "Z",
          name_en: "",
          country: "TW",
          height_m: 0.5,
          class: "tw_0_3_to_1",
          mean_m: 0.3,
          max_m: 4,
          max_lat: 2,
          max_lon: -178,
          arrival_s: 60,
          points: 3,
        },
      ],
      gauges: [],
    })
    // The outer grid's middle, 180°, is drawn at −180°.
    const lons = features.coast.features.map(
      (f) => (f.geometry as GeoJSON.Point).coordinates[0]
    )
    expect(lons).toEqual([-175, -195])
    expect(features.coast.features.map((f) => f.properties?.cls)).toEqual([
      2, 0,
    ])
    // A zone is drawn in the class the engine gave it, not in that of its peak.
    expect(features.zones.features[0]?.properties).toEqual({ index: 0, cls: 1 })
    expect(features.fault.features).toHaveLength(3)
  })
})
