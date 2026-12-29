/// <reference types="geojson" />
import {
  GeoJSONSource,
  type LayerSpecification,
  type Map as MaplibreMap,
} from "maplibre-gl"

import type {
  CoastPoint,
  CoastZone,
  TsunamiArea,
  TsunamiFault,
  TsunamiGauge,
} from "@/engine/tsunami.ts"
import { SCALE_RING } from "@/lib/intensityScale.ts"
import { token, type ThemeName } from "@/lib/tokens.ts"
import {
  COAST_CLASS_EDGES,
  coastClass,
  coastClassColour,
  zoneClass,
} from "@/lib/tsunamiScale.ts"
import { areaRing, faultRing, lonNear } from "./geo.ts"

/** The marks over the fields: outlines, the epicentre and the results' points. */

export interface MapMarks {
  epicentre: { lat: number; lon: number } | null
  faults: readonly TsunamiFault[]
  /** The areas of the grids, the outer one first. */
  grids: readonly TsunamiArea[]
  coast: readonly CoastPoint[]
  zones: readonly CoastZone[]
  gauges: readonly TsunamiGauge[]
}

/** What a mark on the map is, for the tip under the pointer. */
export type MarkHit =
  | { kind: "coast"; index: number }
  | { kind: "zone"; index: number }
  | { kind: "gauge"; index: number }

const SOURCES = ["fault", "grids", "coast", "zones", "gauges"] as const
type MarkSource = (typeof SOURCES)[number]

export const sourceId = (name: MarkSource) => `tsunami-${name}`
export const HIT_LAYERS = [
  sourceId("gauges"),
  sourceId("zones"),
  sourceId("coast"),
]

const COAST_RADII = [2, 3, 3.5, 4.5, 5.5, 7]
/** From this zoom level on every station is drawn, also over another. */
const GAUGES_ALL_ZOOM = 7
/** Zoom levels between which the points of the coast grow to their size. */
const COAST_ZOOMS = [5, 9] as const

function collection(features: GeoJSON.Feature[]): GeoJSON.FeatureCollection {
  return { type: "FeatureCollection", features }
}

function point(
  lon: number,
  lat: number,
  properties: Record<string, unknown>
): GeoJSON.Feature {
  return {
    type: "Feature",
    geometry: { type: "Point", coordinates: [lon, lat] },
    properties,
  }
}

function line(
  coordinates: [number, number][],
  properties: Record<string, unknown>
): GeoJSON.Feature {
  return {
    type: "Feature",
    geometry: { type: "LineString", coordinates },
    properties,
  }
}

/** The features of each source; longitudes are those of the outer grid's side. */
export function markFeatures(
  marks: MapMarks
): Record<MarkSource, GeoJSON.FeatureCollection> {
  const outer = marks.grids[0]
  const ring = outer === undefined ? null : areaRing(outer)
  const middle =
    ring === null
      ? (marks.epicentre?.lon ?? 0)
      : (ring[0]![0] + ring[1]![0]) / 2
  const near = (lon: number) => lonNear(lon, middle)
  return {
    fault: collection(
      marks.faults.flatMap((fault) => {
        const corners = faultRing({ ...fault, lon: near(fault.lon) })
        return [
          {
            type: "Feature",
            geometry: { type: "Polygon", coordinates: [corners] },
            properties: { part: "area" },
          } satisfies GeoJSON.Feature,
          line(corners, { part: "edge" }),
          line(corners.slice(0, 2), { part: "top" }),
        ]
      })
    ),
    grids: collection(
      marks.grids.map((area, i) =>
        line(
          areaRing(area).map(([lon, lat]) => [near(lon), lat]),
          { outer: i === 0 }
        )
      )
    ),
    coast: collection(
      marks.coast.map((p, index) =>
        point(near(p.lon), p.lat, { index, cls: coastClass(p.height_m) })
      )
    ),
    zones: collection(
      marks.zones.map((z, index) =>
        point(near(z.max_lon), z.max_lat, { index, cls: zoneClass(z).cls })
      )
    ),
    gauges: collection(
      marks.gauges.map((g, index) => point(near(g.lon), g.lat, { index }))
    ),
  }
}

/** `["match", ["get", "cls"], 0, …]` over the classes of coastal height. */
function byClass<T>(value: (cls: number) => T): unknown {
  const classes = COAST_CLASS_EDGES.map((_, cls) => cls)
  return [
    "match",
    ["get", "cls"],
    ...classes.slice(1).flatMap((cls) => [cls, value(cls)]),
    value(0),
  ]
}

const GAUGE_ICON = "tsunami-gauge"
const GAUGE_SIZE = 11

/** A triangle with its point down on the place, as a tide gauge is drawn. */
export const GAUGE_PATH = "M1 1.5H10L5.5 10Z"

function addGaugeIcon(map: MaplibreMap, theme: ThemeName) {
  const canvas = document.createElement("canvas")
  canvas.width = GAUGE_SIZE * 2
  canvas.height = GAUGE_SIZE * 2
  const context = canvas.getContext("2d")
  if (!context || map.hasImage(GAUGE_ICON)) {
    return
  }
  context.scale(2, 2)
  const path = new Path2D(GAUGE_PATH)
  context.fillStyle = token(theme, "--foreground")
  context.fill(path)
  context.lineWidth = 1
  context.lineJoin = "round"
  context.strokeStyle = token(theme, "--background")
  context.stroke(path)
  map.addImage(
    GAUGE_ICON,
    context.getImageData(0, 0, canvas.width, canvas.height),
    { pixelRatio: 2 }
  )
}

function layers(theme: ThemeName): LayerSpecification[] {
  const ink = token(theme, "--foreground")
  const halo = token(theme, "--background")
  const colour = byClass(
    (cls) => coastClassColour(theme, cls) ?? token(theme, "--muted-foreground")
  )
  const fault = sourceId("fault")
  const grids = sourceId("grids")
  return [
    {
      id: grids,
      type: "line",
      source: grids,
      paint: {
        "line-color": ink,
        "line-opacity": ["case", ["get", "outer"], 0.7, 0.5],
        "line-width": 1,
      },
    },
    {
      id: `${fault}-area`,
      type: "fill",
      source: fault,
      filter: ["==", ["get", "part"], "area"],
      paint: { "fill-color": ink, "fill-opacity": 0.12 },
    },
    {
      id: `${fault}-halo`,
      type: "line",
      source: fault,
      filter: ["==", ["get", "part"], "edge"],
      paint: { "line-color": halo, "line-width": 3.5, "line-opacity": 0.7 },
    },
    {
      id: `${fault}-edge`,
      type: "line",
      source: fault,
      filter: ["==", ["get", "part"], "edge"],
      paint: { "line-color": ink, "line-width": 1.2 },
    },
    {
      id: `${fault}-top`,
      type: "line",
      source: fault,
      filter: ["==", ["get", "part"], "top"],
      paint: { "line-color": ink, "line-width": 3 },
    },
    {
      id: sourceId("coast"),
      type: "circle",
      source: sourceId("coast"),
      layout: { "circle-sort-key": ["get", "cls"] },
      paint: {
        // From afar the calm coast stays a thin line of dots.
        "circle-radius": [
          "interpolate",
          ["linear"],
          ["zoom"],
          COAST_ZOOMS[0],
          byClass((cls) => (cls === 0 ? 0.5 : COAST_RADII[cls]! * 0.8)),
          COAST_ZOOMS[1],
          byClass((cls) => COAST_RADII[cls]!),
        ] as unknown as number,
        "circle-color": colour as string,
        // Class 0 is a hollow ring.
        "circle-opacity": byClass((cls) => (cls === 0 ? 0 : 1)) as number,
        "circle-stroke-width": [
          "interpolate",
          ["linear"],
          ["zoom"],
          COAST_ZOOMS[0],
          byClass((cls) => (cls === 0 ? 0.6 : 0.3)),
          COAST_ZOOMS[1],
          1,
        ] as unknown as number,
        "circle-stroke-color": byClass((cls) =>
          cls === 0 ? token(theme, "--muted-foreground") : ink
        ) as string,
        "circle-stroke-opacity": SCALE_RING.alpha,
      },
    },
    {
      id: sourceId("zones"),
      type: "circle",
      source: sourceId("zones"),
      layout: { "circle-sort-key": ["get", "cls"] },
      paint: {
        "circle-radius": byClass((cls) => COAST_RADII[cls]! + 3) as number,
        "circle-color": colour as string,
        "circle-opacity": byClass((cls) => (cls === 0 ? 0 : 1)) as number,
        "circle-stroke-width": 2,
        "circle-stroke-color": ink,
      },
    },
    {
      id: sourceId("gauges"),
      type: "symbol",
      source: sourceId("gauges"),
      layout: {
        "icon-image": GAUGE_ICON,
        // From afar only the stations that have room.
        "icon-allow-overlap": ["step", ["zoom"], false, GAUGES_ALL_ZOOM, true],
        "icon-offset": [0, -4],
      },
    },
  ]
}

/** Adds the sources and layers of the marks to a new style. */
export function addMarkLayers(map: MaplibreMap, theme: ThemeName) {
  addGaugeIcon(map, theme)
  for (const name of SOURCES) {
    map.addSource(sourceId(name), {
      type: "geojson",
      data: collection([]),
    })
  }
  // Below the epicentre's star, which the style draws last.
  const star = map.getLayer("origin") ? "origin" : undefined
  for (const layer of layers(theme)) {
    map.addLayer(layer, star)
  }
  // Smaller where a whole ocean is in view, so that the fault shows beside it.
  if (star !== undefined) {
    map.setLayoutProperty(star, "icon-size", [
      "interpolate",
      ["linear"],
      ["zoom"],
      3,
      0.6,
      8,
      1,
    ])
  }
}

export function setMarks(map: MaplibreMap, marks: MapMarks) {
  const features = markFeatures(marks)
  const set = (id: string, data: GeoJSON.FeatureCollection) => {
    const source = map.getSource(id)
    if (source instanceof GeoJSONSource) {
      source.setData(data)
    }
  }
  for (const name of SOURCES) {
    set(sourceId(name), features[name])
  }
  set(
    "origin",
    collection(
      marks.epicentre === null
        ? []
        : [point(marks.epicentre.lon, marks.epicentre.lat, { kind: "origin" })]
    )
  )
}

/** The mark under a point of the map, the topmost first. */
export function hitMark(
  map: MaplibreMap,
  { x, y }: { x: number; y: number }
): MarkHit | null {
  const present = HIT_LAYERS.filter((id) => map.getLayer(id))
  const found = map.queryRenderedFeatures(
    [
      [x - 4, y - 4],
      [x + 4, y + 4],
    ],
    { layers: present }
  )
  const hit = found[0]
  const index = hit?.properties?.index as unknown
  if (hit === undefined || typeof index !== "number") {
    return null
  }
  const kind =
    hit.layer.id === sourceId("gauges")
      ? "gauge"
      : hit.layer.id === sourceId("zones")
        ? "zone"
        : "coast"
  return { kind, index }
}
