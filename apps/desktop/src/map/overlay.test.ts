import { expect, it } from "vitest"

import {
  emptyEventView,
  type AutoEventItem,
  type EventView,
  type Station,
  type WorkspaceEvent,
} from "@/engine/client.ts"
import {
  arrivalCirclesCollection,
  AUTO_MAP_WINDOW_S,
  autoCollection,
  catalogCollection,
  catalogRadius,
  circleRing,
  eventCollection,
  eventFocus,
  FIT_START,
  fitTrigger,
  focusBounds,
  FOCUS_MIN_KM,
  locateStations,
  magnitudeStations,
  shownStations,
  starPoints,
  stationBounds,
  stationClickChannels,
  stationCollection,
  stationTip,
  workspaceCollection,
} from "./overlay.ts"

const NACB: Station = {
  id: { net: "TW", sta: "NACB" },
  name: "Nanao",
  lat: 24.17,
  lon: 121.6,
  channels: [
    { loc: "", cha: "BHE" },
    { loc: "", cha: "BHN" },
    { loc: "", cha: "BHZ" },
    { loc: "", cha: "HHZ" },
    { loc: "", cha: "HHN" },
    { loc: "", cha: "HHE" },
  ],
}

const YHNB: Station = {
  id: { net: "TW", sta: "YHNB" },
  name: "YHNB",
  lat: 24.67,
  lon: 121.76,
  channels: [{ loc: "", cha: "BH1" }],
}

const KMNB: Station = {
  id: { net: "TW", sta: "KMNB" },
  name: "Kinmen",
  lat: 24.46,
  lon: 118.39,
  channels: [],
}

const UNPLACED: Station = {
  id: { net: "TW", sta: "SSLB" },
  name: "Shuili",
  channels: [{ loc: "", cha: "BHZ" }],
}

/** Great-circle distance in km. */
function km(a: [number, number], b: [number, number]): number {
  const rad = Math.PI / 180
  const dlat = (b[1] - a[1]) * rad
  const dlon = (b[0] - a[0]) * rad
  const h =
    Math.sin(dlat / 2) ** 2 +
    Math.cos(a[1] * rad) * Math.cos(b[1] * rad) * Math.sin(dlon / 2) ** 2
  return 2 * 6371 * Math.asin(Math.sqrt(h))
}

function located(extra: Partial<NonNullable<EventView["origin"]>> = {}) {
  return {
    time: 100,
    lat: 23.95,
    lon: 121.6,
    depth_km: 14.6,
    depth_fixed: false,
    depth_source: "free" as const,
    rms: 0.1,
    erh_km: 1.8,
    erz_km: 2.6,
    gap_deg: 140,
    dmin_km: 8,
    quality: "B",
    quality_fit: "A",
    quality_geometry: "B",
    n_stations: 7,
    n_p: 7,
    n_s: 5,
    velocity_model: "taiwan_h14_1d",
    unreliable: false,
    arrivals: [],
    ...extra,
  }
}

const REFERENCE: NonNullable<EventView["reference"]> = {
  catalog_id: "us7000qn1a",
  time: 90,
  lat: 23.9,
  lon: 121.62,
  depth_km: 14,
  magnitude: 4.6,
  mag_type: "mb",
  place: "13 km SSE of Hualien City, Taiwan",
}

it("fills stations that have a wave row and outlines the rest", () => {
  const shown = shownStations([
    { nslc: "TW.NACB..BHN" },
    { nslc: "IU.TATO.00.BHZ" },
  ])
  expect([...shown]).toEqual(["TW.NACB", "IU.TATO"])
  const collection = stationCollection([NACB, UNPLACED, YHNB], shown)
  expect(collection.features).toEqual([
    {
      type: "Feature",
      geometry: { type: "Point", coordinates: [121.76, 24.67] },
      properties: {
        code: "TW.YHNB",
        shown: false,
        health: "none",
        mag: false,
        located: false,
        anomaly: false,
        status: "unused",
      },
    },
    {
      type: "Feature",
      geometry: { type: "Point", coordinates: [121.6, 24.17] },
      properties: {
        code: "TW.NACB",
        shown: true,
        health: "none",
        mag: false,
        located: false,
        anomaly: false,
        status: "used",
      },
    },
  ])
  expect(
    stationCollection([NACB]).features.map((item) => item.properties.shown)
  ).toEqual([false])

  // With an active event: located only -> accent ring, magnitude -> accent
  // halo, QC anomaly on top; each ringed in its health.
  const withEvent = stationCollection(
    [NACB, YHNB, KMNB],
    new Set(["TW.NACB", "TW.YHNB", "TW.KMNB"]),
    new Set(["TW.YHNB"]),
    new Set(["TW.NACB", "TW.YHNB"]),
    { "TW.KMNB": "baseline_drift" },
    new Map([
      ["TW.NACB", { level: "ok" as const }],
      ["TW.YHNB", { level: "warn" as const }],
      ["TW.KMNB", { level: "danger" as const }],
    ])
  )
  expect(withEvent.features.map((f) => f.properties)).toEqual([
    {
      code: "TW.NACB",
      shown: true,
      health: "ok",
      mag: false,
      located: true,
      anomaly: false,
      status: "used",
    },
    {
      code: "TW.YHNB",
      shown: true,
      health: "warn",
      mag: true,
      located: false,
      anomaly: false,
      status: "mag",
    },
    {
      code: "TW.KMNB",
      shown: true,
      health: "danger",
      mag: false,
      located: false,
      anomaly: true,
      status: "anomaly",
    },
  ])
  // Unused stations stay unused even if shown as wave rows once an event is active.
  const unusedWithEvent = stationCollection(
    [NACB, YHNB],
    new Set(["TW.NACB", "TW.YHNB"]),
    new Set(["TW.YHNB"])
  )
  expect(unusedWithEvent.features.map((f) => f.properties.status)).toEqual([
    "unused",
    "mag",
  ])
  const ev = {
    ...emptyEventView(),
    origin: located({
      arrivals: [
        {
          nslc: "TW.NACB..BHZ",
          phase: "P",
          distance_km: 10,
          azimuth: 0,
          residual: 0.1,
          weight: 1,
          used: true,
        },
        {
          nslc: "TW.KMNB..BHZ",
          phase: "P",
          distance_km: 200,
          azimuth: 270,
          residual: 4.5,
          weight: 0,
          used: false,
        },
      ],
    }),
    magnitudes: [
      {
        mag_type: "ML",
        value: 2.6,
        uncertainty: 0.2,
        n_used: 2,
        stations: ["TW.NACB", "TW.YULB"],
      },
    ],
  }
  expect([...locateStations(ev, null)]).toEqual(["TW.NACB"])
  expect([...magnitudeStations(ev, null)]).toEqual(["TW.NACB", "TW.YULB"])
  // The headline the engine marks: here an Mwp read on distant stations.
  const headline = {
    ...ev,
    magnitudes: [
      { ...ev.magnitudes[0], preferred: false },
      {
        mag_type: "Mwp",
        value: 7.15,
        uncertainty: 0.1,
        n_used: 2,
        stations: ["IU.ANMO", "IU.MAJO"],
        preferred: true,
      },
    ],
  }
  expect([...magnitudeStations(headline, null)]).toEqual(["IU.ANMO", "IU.MAJO"])
  expect([
    ...magnitudeStations(null, {
      event_id: "auto-1",
      lat: 23.7,
      lon: 121.8,
      depth_km: 20,
      erh_km: 5,
      circles: [],
      magnitude_stations: ["TW.SSLB"],
    }),
  ]).toEqual(["TW.SSLB"])
})

it("a station recording teleseismic waves is not excluded", () => {
  const collection = stationCollection(
    [NACB, YHNB],
    new Set(["TW.NACB", "TW.YHNB"]),
    new Set(["TW.YHNB"]),
    new Set(["TW.NACB", "TW.YHNB"]),
    { "TW.NACB": "teleseismic", "TW.YHNB": "teleseismic" },
    new Map([
      ["TW.NACB", { level: "warn" as const }],
      ["TW.YHNB", { level: "warn" as const }],
    ])
  )
  expect(collection.features.map((f) => f.properties)).toEqual([
    {
      code: "TW.NACB",
      shown: true,
      health: "warn",
      mag: false,
      located: true,
      anomaly: false,
      status: "used",
    },
    {
      code: "TW.YHNB",
      shown: true,
      health: "warn",
      mag: true,
      located: false,
      anomaly: false,
      status: "mag",
    },
  ])
})

it("toggles the vertical channel on click, else the first channel", () => {
  expect(stationClickChannels(NACB)).toEqual(["TW.NACB..BHZ"])
  expect(stationClickChannels(YHNB)).toEqual(["TW.YHNB..BH1"])
  expect(stationClickChannels(KMNB)).toEqual([])
})

it("describes a station by code, name and instruments", () => {
  expect(stationTip(NACB)).toEqual({
    code: "TW.NACB",
    name: "Nanao",
    channels: "BH ZNE · HH ZNE",
  })
  // A name that only repeats the code is dropped.
  expect(stationTip(YHNB)).toEqual({
    code: "TW.YHNB",
    name: "",
    channels: "BH 1",
  })
  expect(stationTip(KMNB).channels).toBe("")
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

it("skips earthquakes without a position and marks the loaded one", () => {
  const items = [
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
  ]
  expect(catalogCollection(items, "ok").features).toEqual([
    {
      type: "Feature",
      geometry: { type: "Point", coordinates: [121.2, 23.1] },
      properties: {
        id: "none",
        magnitude: null,
        time: 10,
        place: "Taitung",
        radius: 4,
        loaded: false,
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
        loaded: true,
      },
    },
  ])
  expect(
    catalogCollection(items).features.some((item) => item.properties.loaded)
  ).toBe(false)
})

it("draws a closed circle at the given radius", () => {
  const ring = circleRing(23.95, 121.6, 10, 32)
  expect(ring).toHaveLength(33)
  expect(ring[0]).toEqual(ring[32])
  for (const point of ring) {
    expect(km([121.6, 23.95], point)).toBeCloseTo(10, 6)
  }
  // The first point is due north.
  expect(ring[0]?.[0]).toBeCloseTo(121.6, 9)
  expect(ring[0]?.[1]).toBeGreaterThan(23.95)
})

/** `circleRing` as first written (sines and cosines inside the loop). */
function circleRingReference(
  lat: number,
  lon: number,
  radiusKm: number,
  steps = 64
): [number, number][] {
  const angular = radiusKm / 6371
  const phi = (lat * Math.PI) / 180
  const lambda = (lon * Math.PI) / 180
  const ring: [number, number][] = []
  for (let i = 0; i < steps; i += 1) {
    const bearing = (2 * Math.PI * i) / steps
    const phi2 = Math.asin(
      Math.sin(phi) * Math.cos(angular) +
        Math.cos(phi) * Math.sin(angular) * Math.cos(bearing)
    )
    const lambda2 =
      lambda +
      Math.atan2(
        Math.sin(bearing) * Math.sin(angular) * Math.cos(phi),
        Math.cos(angular) - Math.sin(phi) * Math.sin(phi2)
      )
    ring.push([(lambda2 * 180) / Math.PI, (phi2 * 180) / Math.PI])
  }
  const first = ring[0]
  if (first) {
    ring.push([first[0], first[1]])
  }
  return ring
}

it("draws circles bit for bit as the first implementation", () => {
  const cases: [number, number, number, number | undefined][] = [
    [23.95, 121.6, 10, 32],
    [23.95, 121.6, 1.8, undefined],
    [-41.3, 174.8, 350, 96],
    [89.9, -12.5, 25, 16],
    [0, 180, 4000, 64],
    [24.17, 121.6, 0, 8],
  ]
  for (const [lat, lon, radius, steps] of cases) {
    const ring = circleRing(lat, lon, radius, steps)
    const want = circleRingReference(lat, lon, radius, steps)
    expect(ring).toHaveLength(want.length)
    ring.forEach((point, index) => {
      expect(Object.is(point[0], want[index]?.[0])).toBe(true)
      expect(Object.is(point[1], want[index]?.[1])).toBe(true)
    })
  }
})

it("draws the ERH circle, the reference and the origin star", () => {
  expect(eventCollection(null).features).toEqual([])
  expect(eventCollection(emptyEventView()).features).toEqual([])

  const both = eventCollection({ origin: located(), reference: REFERENCE })
  expect(both.features.map((item) => item.properties.kind)).toEqual([
    "erh",
    "reference",
    "origin",
  ])
  const [erh, reference, origin] = both.features
  expect(reference?.geometry).toEqual({
    type: "Point",
    coordinates: [121.62, 23.9],
  })
  expect(origin?.geometry).toEqual({
    type: "Point",
    coordinates: [121.6, 23.95],
  })
  expect(erh?.properties).toEqual({ kind: "erh", radius_km: 1.8 })
  if (erh?.geometry.type === "Polygon") {
    const ring = erh.geometry.coordinates[0] ?? []
    expect(ring.length).toBeGreaterThan(8)
    expect(km([121.6, 23.95], ring[0] ?? [0, 0])).toBeCloseTo(1.8, 6)
  } else {
    expect.unreachable("the ERH feature is a polygon")
  }

  // No horizontal error: the star alone.
  expect(
    eventCollection({
      origin: located({ erh_km: null }),
      reference: null,
    }).features.map((item) => item.properties.kind)
  ).toEqual(["origin"])
  expect(
    eventCollection({ origin: located({ erh_km: 0 }), reference: null })
      .features
  ).toHaveLength(1)
  // An unlocated origin draws nothing; the reference still shows.
  expect(
    eventCollection({
      origin: located({ lat: null }),
      reference: REFERENCE,
    }).features.map((item) => item.properties.kind)
  ).toEqual(["reference"])
})

it("fits all stations and the event with a minimum radius", () => {
  expect(stationBounds([NACB, UNPLACED, KMNB, YHNB])).toEqual([
    [118.39, 24.17],
    [121.76, 24.67],
  ])
  expect(stationBounds([UNPLACED])).toBeNull()
  expect(stationBounds([])).toBeNull()

  expect(eventFocus(null)).toBeNull()
  expect(eventFocus(emptyEventView())).toBeNull()
  // The origin wins over the reference; a small ERH still shows 25 km.
  expect(eventFocus({ origin: located(), reference: REFERENCE })).toEqual({
    lat: 23.95,
    lon: 121.6,
    radiusKm: FOCUS_MIN_KM,
  })
  expect(
    eventFocus({ origin: located({ erh_km: 40 }), reference: null })?.radiusKm
  ).toBe(40)
  expect(
    eventFocus({ origin: located({ lon: null }), reference: REFERENCE })
  ).toEqual({ lat: 23.9, lon: 121.62, radiusKm: FOCUS_MIN_KM })

  const [[west, south], [east, north]] = focusBounds({
    lat: 23.95,
    lon: 121.6,
    radiusKm: 25,
  })
  expect(km([121.6, 23.95], [121.6, north])).toBeCloseTo(25, 3)
  expect(km([121.6, 23.95], [121.6, south])).toBeCloseTo(25, 3)
  expect(km([121.6, 23.95], [east, 23.95])).toBeCloseTo(25, 0)
  expect(km([121.6, 23.95], [west, 23.95])).toBeCloseTo(25, 0)
})

it("fits once when a catalogue event loads or an origin first appears", () => {
  const empty = emptyEventView()
  let step = fitTrigger(FIT_START, empty)
  expect(step.fit).toBe(false)
  expect(step.memo).toBe(FIT_START)

  // Loading a catalogue earthquake fits to its reference.
  const loaded = { ...empty, reference: REFERENCE }
  step = fitTrigger(step.memo, loaded)
  expect(step.fit).toBe(true)
  // The same event again does not.
  const again: EventView = { ...loaded, revision: 4 }
  step = fitTrigger(step.memo, again)
  expect(step.fit).toBe(false)

  // The first origin fits; a relocation does not.
  step = fitTrigger(step.memo, { ...loaded, origin: located() })
  expect(step.fit).toBe(true)
  step = fitTrigger(step.memo, { ...loaded, origin: located({ lat: 24.1 }) })
  expect(step.fit).toBe(false)

  // Another catalogue earthquake fits even with an origin present.
  step = fitTrigger(step.memo, {
    ...loaded,
    reference: { ...REFERENCE, catalog_id: "other" },
    origin: null,
  })
  expect(step.fit).toBe(true)

  // A new event clears the memo and flags exited so the map can focus the latest auto event.
  step = fitTrigger(step.memo, empty)
  expect(step.fit).toBe(false)
  expect(step.exited).toBe(true)
  expect(step.memo).toEqual(FIT_START)
  step = fitTrigger(step.memo, {
    ...empty,
    current_id: "e1",
    origin: located(),
  })
  expect(step.fit).toBe(true)
  expect(step.exited).toBe(false)

  // Switching directly between two located auto/workspace events refits the map.
  step = fitTrigger(step.memo, {
    ...empty,
    current_id: "e2",
    auto_id: "auto-2",
    origin: located({ lat: 22.8, lon: 121.1 }),
  })
  expect(step.fit).toBe(true)
  expect(step.exited).toBe(false)

  // Relocating the same auto event does not refit.
  step = fitTrigger(step.memo, {
    ...empty,
    current_id: "e2",
    auto_id: "auto-2",
    origin: located({ lat: 22.82, lon: 121.12 }),
  })
  expect(step.fit).toBe(false)
  expect(step.exited).toBe(false)

  // Exiting back to an empty event signals `exited: true`.
  step = fitTrigger(step.memo, empty)
  expect(step.fit).toBe(false)
  expect(step.exited).toBe(true)
})

it("draws a five-pointed star with the first tip up", () => {
  const points = starPoints(10, 10, 8, 3)
  expect(points).toHaveLength(10)
  expect(points[0]?.[0]).toBeCloseTo(10)
  expect(points[0]?.[1]).toBeCloseTo(2)
  points.forEach(([x, y], index) => {
    expect(Math.hypot(x - 10, y - 10)).toBeCloseTo(index % 2 === 0 ? 8 : 3)
  })
})

const NOW = 1_794_145_800

function auto(
  id: string,
  ageS: number,
  extra: Partial<AutoEventItem> = {}
): AutoEventItem {
  return {
    id,
    status: "open",
    revision: 1,
    created_at: NOW - ageS + 20,
    updated_at: NOW - ageS + 20,
    origin: {
      time: NOW - ageS,
      lat: 23.85,
      lon: 121.6,
      depth_km: 12,
      depth_fixed: false,
      depth_source: "free",
      rms: 0.2,
      quality: "B",
    },
    magnitude: { value: 3.4, type: "ML" },
    picks: 14,
    stations: 8,
    place: null,
    path: null,
    ...extra,
  }
}

it("draws the automatic events of the last 24 h, withdrawn ones hidden", () => {
  const items = [
    auto("new", 60),
    auto("gone", 120, { status: "withdrawn" }),
    auto("final", 3600, { status: "final" }),
    auto("edge", AUTO_MAP_WINDOW_S, { status: "final" }),
    auto("old", AUTO_MAP_WINDOW_S + 1, { status: "final" }),
    auto("nowhere", 30, {
      origin: { ...auto("x", 30).origin, lat: Number.NaN },
    }),
  ]
  const collection = autoCollection(items, NOW)
  expect(collection.features.map((f) => f.properties.id)).toEqual([
    "edge",
    "final",
    "new",
  ])
  expect(collection.features.map((f) => f.properties.status)).toEqual([
    "final",
    "final",
    "open",
  ])
  expect(collection.features[2]?.geometry.coordinates).toEqual([121.6, 23.85])
})

it("marks the newest drawn event, whatever order the list has", () => {
  const items = [
    auto("b", 600, { status: "final" }),
    auto("a", 30, { status: "withdrawn" }),
    auto("c", 60),
    auto("d", 9000, { status: "final" }),
  ]
  const newest = autoCollection(items, NOW).features.filter(
    (f) => f.properties.newest
  )
  expect(newest.map((f) => f.properties.id)).toEqual(["c"])
  expect(autoCollection([], NOW).features).toEqual([])
})

it("rings the automatic event the current event was opened from", () => {
  const items = [auto("b", 600, { status: "final" }), auto("c", 60)]
  const opened = (openedId: string | null) =>
    autoCollection(items, NOW, openedId)
      .features.filter((f) => f.properties.opened)
      .map((f) => f.properties.id)
  expect(opened("b")).toEqual(["b"])
  expect(opened(null)).toEqual([])
  expect(opened("gone")).toEqual([])
  expect(
    autoCollection(items, NOW).features.some((f) => f.properties.opened)
  ).toBe(false)
})

it("sizes automatic circles by magnitude like the catalogue", () => {
  const collection = autoCollection(
    [
      auto("big", 10, { magnitude: { value: 5, type: "ML" } }),
      auto("none", 20, { magnitude: null }),
    ],
    NOW
  )
  const radius = Object.fromEntries(
    collection.features.map((f) => [f.properties.id, f.properties.radius])
  )
  expect(radius).toEqual({ big: catalogRadius(5), none: catalogRadius(null) })
  expect(
    collection.features.find((f) => f.properties.id === "none")?.properties
      .magnitude
  ).toBeNull()
})

it("draws nothing while the clock is unknown, and follows a replay clock", () => {
  expect(autoCollection([auto("a", 10)], Number.NaN).features).toEqual([])
  const replayNow = NOW - 400 * 86_400
  const old = auto("replayed", 400 * 86_400 + 60)
  expect(autoCollection([old], NOW).features).toEqual([])
  expect(
    autoCollection([old], replayNow).features.map((f) => f.properties.id)
  ).toEqual(["replayed"])
})

function workspaceEvent(
  id: string,
  number: number,
  extra: Partial<WorkspaceEvent> = {}
): WorkspaceEvent {
  return {
    id,
    number,
    time: 100 + number,
    lat: 23.8,
    lon: 121.6,
    depth_km: 12,
    depth_fixed: false,
    depth_source: "free",
    magnitude: { value: 3.4, type: "ML" },
    quality: "B",
    n_picks: 8,
    n_stations: 5,
    located: true,
    origin_stale: false,
    dirty: false,
    edited: false,
    reference: null,
    auto_id: null,
    path: null,
    ...extra,
  }
}

const UNLOCATED: Partial<WorkspaceEvent> = {
  lat: null,
  lon: null,
  depth_km: null,
  located: false,
  quality: null,
}

it("draws only the workspace events that have a position", () => {
  const collection = workspaceCollection(
    [
      workspaceEvent("e1", 1, { lat: 23.5, lon: 121.9 }),
      workspaceEvent("e2", 2, UNLOCATED),
      workspaceEvent("e3", 3, { lat: 24.1, lon: 121.4 }),
      workspaceEvent("e4", 4, { lat: Number.NaN }),
    ],
    "e1"
  )
  expect(collection.type).toBe("FeatureCollection")
  expect(collection.features.map((f) => f.properties.id)).toEqual(["e3", "e1"])
  expect(
    collection.features.find((f) => f.properties.id === "e3")?.geometry
  ).toEqual({ type: "Point", coordinates: [121.4, 24.1] })
  expect(workspaceCollection([], null).features).toEqual([])
  expect(
    workspaceCollection([workspaceEvent("e2", 2, UNLOCATED)], "e2").features
  ).toEqual([])
})

it("labels each workspace event #n and marks the current one", () => {
  const collection = workspaceCollection(
    [workspaceEvent("a", 1), workspaceEvent("b", 2), workspaceEvent("c", 12)],
    "b"
  )
  expect(
    collection.features.map((f) => [
      f.properties.id,
      f.properties.number,
      f.properties.label,
      f.properties.current,
    ])
  ).toEqual([
    ["a", 1, "#1", false],
    ["c", 12, "#12", false],
    ["b", 2, "#2", true],
  ])
  // No current event (or an unknown id): every one is muted, in list order.
  for (const currentId of [null, "gone"]) {
    const plain = workspaceCollection(
      [workspaceEvent("a", 1), workspaceEvent("b", 2)],
      currentId
    )
    expect(plain.features.map((f) => f.properties.id)).toEqual(["a", "b"])
    expect(plain.features.some((f) => f.properties.current)).toBe(false)
  }
})

it("draws the current workspace event last, on top of the others", () => {
  const ids = (currentId: string) =>
    workspaceCollection(
      [workspaceEvent("a", 1), workspaceEvent("b", 2), workspaceEvent("c", 3)],
      currentId
    ).features.map((f) => f.properties.id)
  expect(ids("a")).toEqual(["b", "c", "a"])
  expect(ids("b")).toEqual(["a", "c", "b"])
  expect(ids("c")).toEqual(["a", "b", "c"])
})

it("sizes workspace circles by magnitude like the catalogue", () => {
  const collection = workspaceCollection(
    [
      workspaceEvent("big", 1, { magnitude: { value: 5, type: "ML" } }),
      workspaceEvent("small", 2, { magnitude: { value: 2.1, type: "Mw" } }),
      workspaceEvent("none", 3, { magnitude: null }),
      workspaceEvent("nan", 4, {
        magnitude: { value: Number.NaN, type: "ML" },
      }),
    ],
    null
  )
  const radius = Object.fromEntries(
    collection.features.map((f) => [f.properties.id, f.properties.radius])
  )
  expect(radius).toEqual({
    big: catalogRadius(5),
    small: catalogRadius(2.1),
    none: catalogRadius(null),
    nan: catalogRadius(null),
  })
  expect(radius.big).toBe(10)
  expect(radius.none).toBe(4)
})

it("draws gdms-eq P (solid) and S (dashed) arrival location circles, S under P", () => {
  const byCode = new Map([
    ["TW.NACB", NACB],
    ["TW.KMNB", KMNB],
    ["TW.YHNB", YHNB],
    ["TW.NONE", UNPLACED],
  ])
  const origin = located({
    arrivals: [
      {
        nslc: "TW.NACB..BHZ",
        phase: "P",
        distance_km: 30,
        azimuth: 10,
        residual: 0.2,
        weight: 1,
        used: true,
        radius_km: 31.2,
      },
      {
        nslc: "TW.NACB..BHN",
        phase: "S",
        distance_km: 30,
        azimuth: 10,
        residual: -0.1,
        weight: 1,
        used: true,
        radius_km: 29.6,
      },
      {
        nslc: "TW.KMNB..BHZ",
        phase: "P",
        distance_km: 120,
        azimuth: 270,
        residual: 0,
        weight: 1,
        used: true,
      },
      {
        nslc: "TW.YHNB..BHZ",
        phase: "P",
        distance_km: 50,
        azimuth: 20,
        residual: 1.5,
        weight: 0,
        used: false,
        radius_km: 59,
      },
      {
        nslc: "TW.NONE..BHZ",
        phase: "P",
        distance_km: 40,
        azimuth: 0,
        residual: 0,
        weight: 1,
        used: true,
        radius_km: 40,
      },
    ],
  })

  // Toggle off: draws nothing.
  expect(
    arrivalCirclesCollection(origin, byCode, null, false).features
  ).toEqual([])

  const col = arrivalCirclesCollection(origin, byCode, null, true)
  // S first, then P (sorted by station); unused & unplaced omitted.
  expect(
    col.features.map((f) =>
      f.properties.kind === "arrival"
        ? `${f.properties.phase}:${f.properties.station}:${f.properties.radius_km}`
        : "erh"
    )
  ).toEqual(["S:TW.NACB:29.6", "P:TW.KMNB:120", "P:TW.NACB:31.2"])
  const first = col.features[0]
  if (first?.properties.kind === "arrival") {
    expect(first.properties.dense).toBe(false)
    expect(first.geometry.coordinates.length).toBe(129)
    expect(
      km(
        [NACB.lon ?? 0, NACB.lat ?? 0],
        first.geometry.coordinates[0] ?? [0, 0]
      )
    ).toBeCloseTo(29.6, 5)
  } else {
    expect.unreachable("expected arrival circle")
  }

  // Fallback to live auto-monitor circles + ERH when workspace has no origin.
  const autoCol = arrivalCirclesCollection(
    null,
    byCode,
    {
      event_id: "20261213055907",
      lat: 23.74,
      lon: 121.81,
      depth_km: 16.9,
      erh_km: 0.7,
      circles: [
        {
          station: "TW.NACB",
          lat: 24.17,
          lon: 121.6,
          phase: "P",
          distance_km: 52,
          residual: 0.1,
          radius_km: 52.6,
        },
        {
          station: "TW.NACB",
          lat: 24.17,
          lon: 121.6,
          phase: "S",
          distance_km: 52,
          residual: -0.1,
          radius_km: 51.6,
        },
      ],
    },
    true
  )
  expect(
    autoCol.features.map((f) =>
      f.properties.kind === "arrival" ? f.properties.phase : "erh"
    )
  ).toEqual(["S", "P", "erh"])
})
