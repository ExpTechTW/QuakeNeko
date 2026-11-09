/// <reference types="geojson" />
import type {
  ExpressionSpecification,
  FilterSpecification,
  LayerSpecification,
  StyleSpecification,
} from "maplibre-gl"

export type MapBase = "standard" | "terrain" | "streets"
export type MapTheme = "dark" | "light"

/** ExpTech vector basemap (`global`, `city`, `town`). */
export const BASEMAP_TILES =
  "https://static.lb.exptech.dev/api/v1/map/tiles/{z}/{x}/{y}.pbf"
/** Mapbox terrain-RGB, from `qn-map` terrain.rs. */
export const TERRAIN_TILES =
  "https://static.lb.exptech.dev/api/v1/map/terrain/{z}/{x}/{y}.png"
/** DPIP OSM streets (`gsi` is the tile route name). */
export const GSI_TILES =
  "https://static.lb.exptech.dev/api/v1/map/gsi/{z}/{x}/{y}.pbf"

const BASEMAP_MAX_ZOOM = 9
const TERRAIN_MAX_ZOOM = 11
const GSI_MAX_ZOOM = 14

const EMPTY: GeoJSON.FeatureCollection = {
  type: "FeatureCollection",
  features: [],
}

/** TREM-Lite `COLOR.MAP` for dark, DPIP `MapColors.light` for light. */
const PALETTE = {
  dark: {
    background: "#1f2025",
    fill: "#3F4045",
    outline: "#a9b4bc",
    townOutline: "#6A6B72",
  },
  light: {
    background: "#E0E0E0",
    fill: "#ADADAD",
    outline: "#6B6B6B",
    townOutline: "#9A9A9A",
  },
} as const

const TEXT_FONT = ["Noto Sans TC Regular"]

function expression(value: unknown): ExpressionSpecification {
  return value as ExpressionSpecification
}

function filter(value: unknown): FilterSpecification {
  return value as FilterSpecification
}

function paintColor(theme: MapTheme, dark: string, light: string): string {
  return theme === "dark" ? dark : light
}

const NAME = expression([
  "coalesce",
  ["get", "name"],
  ["get", "name:en"],
  ["get", "name_int"],
])

/** DPIP `gsiStyleLayers`, layout properties split out for MapLibre. */
function gsiLayers(theme: MapTheme): LayerSpecification[] {
  const color = (dark: string, light: string) => paintColor(theme, dark, light)
  const halo = color("#212837", "#F2F3F5")
  const text = color("#E8ECF2", "#25282E")
  return [
    {
      id: "gsi-landcover",
      type: "fill",
      source: "gsi",
      "source-layer": "landcover",
      paint: {
        "fill-color": expression([
          "match",
          ["get", "class"],
          "wood",
          color("#1F3324", "#CFE3CA"),
          "grass",
          color("#233A26", "#DBE8C9"),
          color("#212C22", "#E5E8DD"),
        ]),
        "fill-opacity": 0.9,
      },
    },
    {
      id: "gsi-park",
      type: "fill",
      source: "gsi",
      "source-layer": "park",
      paint: {
        "fill-color": color("#274A2E", "#CFE8D2"),
        "fill-opacity": 0.55,
      },
    },
    {
      id: "gsi-park-outline",
      type: "line",
      source: "gsi",
      "source-layer": "park",
      paint: {
        "line-color": color("#3F7A4A", "#79A983"),
        "line-width": 1,
        "line-dasharray": [2, 2],
      },
    },
    {
      id: "gsi-landuse",
      type: "fill",
      source: "gsi",
      "source-layer": "landuse",
      paint: {
        "fill-color": expression([
          "match",
          ["get", "class"],
          "residential",
          color("#242830", "#E3E1DD"),
          "commercial",
          color("#332226", "#EADADC"),
          "industrial",
          color("#2A2436", "#DDD8E8"),
          "military",
          color("#2F2B33", "#D8D4DC"),
          "school",
          color("#332F1F", "#ECE6CC"),
          "university",
          color("#332F1F", "#ECE6CC"),
          "cemetery",
          color("#1F2C22", "#D6E4D7"),
          color("#242830", "#E3E1DD"),
        ]),
        "fill-opacity": 0.85,
      },
    },
    {
      id: "gsi-aeroway-fill",
      type: "fill",
      source: "gsi",
      "source-layer": "aeroway",
      filter: filter([
        "in",
        ["get", "class"],
        ["literal", ["apron", "aerodrome", "heliport"]],
      ]),
      paint: { "fill-color": color("#2E2C3D", "#DEDCE8") },
    },
    {
      id: "gsi-aeroway-line",
      type: "line",
      source: "gsi",
      "source-layer": "aeroway",
      filter: filter([
        "in",
        ["get", "class"],
        ["literal", ["runway", "taxiway"]],
      ]),
      paint: {
        "line-color": color("#5B5578", "#8F89A7"),
        "line-width": expression(["match", ["get", "class"], "runway", 8, 3]),
      },
    },
    {
      id: "gsi-water",
      type: "fill",
      source: "gsi",
      "source-layer": "water",
      paint: { "fill-color": "rgba(0, 0, 0, 0)" },
    },
    {
      id: "gsi-waterway",
      type: "line",
      source: "gsi",
      "source-layer": "waterway",
      paint: {
        "line-color": color("#2F6089", "#5F96C4"),
        "line-width": expression([
          "match",
          ["get", "class"],
          "river",
          2.5,
          "stream",
          1.2,
          1,
        ]),
      },
    },
    {
      id: "gsi-boundary",
      type: "line",
      source: "gsi",
      "source-layer": "boundary",
      paint: {
        "line-color": expression([
          "step",
          ["to-number", ["get", "admin_level"], 0],
          color("#C77BC0", "#8E4E8B"),
          3,
          color("#B579AE", "#885C84"),
          5,
          color("#8A6A8B", "#776174"),
          8,
          color("#5F5063", "#6C626D"),
        ]),
        "line-width": expression([
          "step",
          ["to-number", ["get", "admin_level"], 0],
          2.4,
          5,
          1.4,
          8,
          0.8,
        ]),
        "line-dasharray": [3, 2],
      },
    },
    {
      id: "gsi-building",
      type: "fill",
      source: "gsi",
      "source-layer": "building",
      minzoom: 13,
      paint: {
        "fill-color": color("#3A3A3F", "#D3D0CC"),
        "fill-outline-color": color("#55555C", "#AAA59F"),
      },
    },
    {
      id: "gsi-transportation-case",
      type: "line",
      source: "gsi",
      "source-layer": "transportation",
      filter: filter(["!=", ["get", "class"], "ferry"]),
      layout: { "line-cap": "round", "line-join": "round" },
      paint: {
        "line-color": color("#0C0E14", "#FFFFFF"),
        "line-width": expression([
          "interpolate",
          ["linear"],
          ["zoom"],
          8,
          [
            "match",
            ["get", "class"],
            "motorway",
            1.2,
            "trunk",
            1,
            "primary",
            0.8,
            0.4,
          ],
          16,
          [
            "match",
            ["get", "class"],
            "motorway",
            14,
            "trunk",
            11,
            "primary",
            9,
            ["match", ["get", "class"], "service", 3, "path", 2, 6],
          ],
        ]),
      },
    },
    {
      id: "gsi-transportation",
      type: "line",
      source: "gsi",
      "source-layer": "transportation",
      filter: filter(["!=", ["get", "class"], "ferry"]),
      layout: { "line-cap": "round", "line-join": "round" },
      paint: {
        "line-color": expression([
          "match",
          ["get", "class"],
          "motorway",
          color("#E8A33D", "#D4851F"),
          "trunk",
          color("#D99A4E", "#C7822D"),
          "primary",
          color("#C99A5F", "#B88942"),
          "secondary",
          color("#8F7A4F", "#9A8157"),
          "rail",
          color("#7A7A82", "#77777D"),
          "service",
          color("#3D3D44", "#C7C4BE"),
          "path",
          color("#5F5540", "#A89467"),
          color("#4A4A52", "#B7B3AD"),
        ]),
        "line-width": expression([
          "interpolate",
          ["linear"],
          ["zoom"],
          8,
          [
            "match",
            ["get", "class"],
            "motorway",
            1,
            "trunk",
            0.8,
            "primary",
            0.6,
            0.3,
          ],
          16,
          [
            "match",
            ["get", "class"],
            "motorway",
            11,
            "trunk",
            8,
            "primary",
            6.5,
            ["match", ["get", "class"], "service", 1.5, "path", 1, 4],
          ],
        ]),
      },
    },
    {
      id: "gsi-transportation-name",
      type: "symbol",
      source: "gsi",
      "source-layer": "transportation_name",
      minzoom: 13,
      layout: {
        "symbol-placement": "line",
        "text-field": NAME,
        "text-font": TEXT_FONT,
        "text-size": 11,
      },
      paint: {
        "text-color": color("#D9B877", "#725B25"),
        "text-halo-color": halo,
        "text-halo-width": 1.2,
      },
    },
    {
      id: "gsi-water-name",
      type: "symbol",
      source: "gsi",
      "source-layer": "water_name",
      layout: {
        "text-field": NAME,
        "text-font": TEXT_FONT,
        "text-size": 12,
        "text-letter-spacing": 0.05,
      },
      paint: {
        "text-color": color("#7CB3DE", "#326D9A"),
        "text-halo-color": halo,
        "text-halo-width": 1.2,
      },
    },
    {
      id: "gsi-mountain-peak",
      type: "symbol",
      source: "gsi",
      "source-layer": "mountain_peak",
      layout: {
        "text-field": expression([
          "format",
          NAME,
          {},
          "\n",
          {},
          ["concat", ["to-string", ["get", "ele"]], "m"],
          { "font-scale": 0.85 },
        ]),
        "text-font": TEXT_FONT,
        "text-size": 12,
        "text-anchor": "top",
        "text-offset": [0, 0.4],
        "text-justify": "center",
      },
      paint: {
        "text-color": color("#D99A6C", "#875332"),
        "text-halo-color": halo,
        "text-halo-width": 1.4,
      },
    },
    {
      id: "gsi-aerodrome-label",
      type: "symbol",
      source: "gsi",
      "source-layer": "aerodrome_label",
      layout: {
        "text-field": NAME,
        "text-font": TEXT_FONT,
        "text-size": 13,
      },
      paint: {
        "text-color": color("#A89ADB", "#66539C"),
        "text-halo-color": halo,
        "text-halo-width": 1.4,
      },
    },
    {
      id: "gsi-place",
      type: "symbol",
      source: "gsi",
      "source-layer": "place",
      layout: {
        "text-field": NAME,
        "text-font": TEXT_FONT,
        "text-size": expression([
          "match",
          ["get", "class"],
          "country",
          18,
          "city",
          15,
          "town",
          13,
          "village",
          11,
          10,
        ]),
      },
      paint: {
        "text-color": text,
        "text-halo-color": halo,
        "text-halo-width": 1.4,
      },
    },
    {
      id: "gsi-poi",
      type: "symbol",
      source: "gsi",
      "source-layer": "poi",
      minzoom: 14,
      layout: {
        "text-field": NAME,
        "text-font": TEXT_FONT,
        "text-size": 10,
        "text-offset": [0, 0.6],
        "text-anchor": "top",
      },
      paint: {
        "text-color": color("#A9B4C2", "#555D68"),
        "text-halo-color": halo,
        "text-halo-width": 1,
      },
    },
    {
      id: "gsi-housenumber",
      type: "symbol",
      source: "gsi",
      "source-layer": "housenumber",
      minzoom: 16,
      layout: {
        "text-field": expression(["get", "housenumber"]),
        "text-font": TEXT_FONT,
        "text-size": 9,
      },
      paint: { "text-color": color("#9A958A", "#6F6A5F") },
    },
  ]
}

function basemapLayers(theme: MapTheme): LayerSpecification[] {
  const colors = PALETTE[theme]
  return [
    {
      id: "background",
      type: "background",
      paint: { "background-color": colors.background },
    },
    {
      id: "global",
      type: "fill",
      source: "map",
      "source-layer": "global",
      paint: { "fill-color": colors.fill, "fill-opacity": 1 },
    },
    {
      id: "county",
      type: "fill",
      source: "map",
      "source-layer": "city",
      paint: { "fill-color": colors.fill, "fill-opacity": 1 },
    },
    {
      id: "town",
      type: "fill",
      source: "map",
      "source-layer": "town",
      paint: {
        "fill-color": expression([
          "coalesce",
          ["feature-state", "color"],
          colors.fill,
        ]),
        "fill-opacity": 1,
      },
    },
  ]
}

function frameLayers(theme: MapTheme): LayerSpecification[] {
  const colors = PALETTE[theme]
  return [
    {
      id: "town-outline",
      type: "line",
      source: "map",
      "source-layer": "town",
      paint: {
        "line-color": colors.townOutline,
        "line-width": 0.4,
        "line-opacity": 0.7,
      },
    },
    {
      id: "county-outline",
      type: "line",
      source: "map",
      "source-layer": "city",
      paint: { "line-color": colors.outline, "line-width": 1 },
    },
    {
      id: "tsunami",
      type: "line",
      source: "map",
      "source-layer": "tsunami",
      paint: { "line-opacity": 0, "line-width": 3 },
    },
  ]
}

function overlayLayers(theme: MapTheme): LayerSpecification[] {
  const dark = theme === "dark"
  return [
    {
      id: "stations",
      type: "circle",
      source: "stations",
      paint: {
        "circle-radius": 5.5,
        "circle-color": dark ? "#8ecbff" : "#0b3a82",
        "circle-stroke-width": 1.5,
        "circle-stroke-color": dark ? "#041018" : "#ffffff",
      },
    },
    {
      id: "origin",
      type: "circle",
      source: "origin",
      paint: {
        "circle-radius": 8,
        "circle-color": "#ffd166",
        "circle-stroke-width": 2,
        "circle-stroke-color": "#1a1200",
      },
    },
  ]
}

/** One ExpTech style: standard, standard plus hillshade, or standard plus streets. */
export function mapStyle(base: MapBase, theme: MapTheme): StyleSpecification {
  const sources: StyleSpecification["sources"] = {
    map: {
      type: "vector",
      tiles: [BASEMAP_TILES],
      minzoom: 0,
      maxzoom: BASEMAP_MAX_ZOOM,
      promoteId: { town: "CODE" },
    },
    stations: { type: "geojson", data: EMPTY },
    origin: { type: "geojson", data: EMPTY },
  }
  const layers = basemapLayers(theme)
  if (base === "terrain") {
    sources.terrain = {
      type: "raster-dem",
      tiles: [TERRAIN_TILES],
      encoding: "mapbox",
      tileSize: 512,
      minzoom: 0,
      maxzoom: TERRAIN_MAX_ZOOM,
      bounds: [110, 10, 132, 35],
    }
    layers.push({
      id: "terrain-hillshade",
      type: "hillshade",
      source: "terrain",
      paint: {
        "hillshade-illumination-direction": 335,
        "hillshade-exaggeration": 0.3,
        "hillshade-shadow-color": "#000000",
        "hillshade-highlight-color": "#ffffff",
        "hillshade-accent-color": "#000000",
      },
    })
  }
  if (base === "streets") {
    sources.gsi = {
      type: "vector",
      tiles: [GSI_TILES],
      minzoom: 0,
      maxzoom: GSI_MAX_ZOOM,
      bounds: [114.28579, 10.32677, 122.3283, 26.43722],
    }
    layers.push(...gsiLayers(theme))
  }
  layers.push(...frameLayers(theme), ...overlayLayers(theme))
  return { version: 8, name: "ExpTech", sources, layers }
}
