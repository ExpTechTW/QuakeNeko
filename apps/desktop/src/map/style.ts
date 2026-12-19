/// <reference types="geojson" />
import type {
  ExpressionSpecification,
  FilterSpecification,
  LayerSpecification,
  StyleSpecification,
} from "maplibre-gl"

import { token } from "@/lib/tokens.ts"

export type MapBase = "standard" | "terrain" | "streets"
export type MapTheme = "dark" | "light"

/** ExpTech vector basemap (`global`, `city`, `town`). */
export const BASEMAP_TILES =
  "https://static.lb.exptech.dev/api/v1/map/tiles/{z}/{x}/{y}.pbf"
/** Mapbox terrain-RGB tiles. */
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

/**
 * The colours a mark on the standard basemap can sit on in `theme`: the sea
 * and the land. A mark whose colour is below 3:1 on either gets the
 * low-contrast ring (docs/CHARTS.md section 1.3).
 */
export function basemapSurfaces(theme: MapTheme): readonly string[] {
  return [PALETTE[theme].background, PALETTE[theme].fill]
}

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

/** The colours the overlays draw with. */
export interface OverlayInk {
  accent: string
  muted: string
  foreground: string
  background: string
  phaseP: string
  phaseS: string
  ok: string
  warn: string
  danger: string
}

/**
 * The overlays' colours in `theme`, read from the page's tokens
 * (`src/index.css`) rather than copied: the accent is the current event
 * only (its star, ERH, circle and the ring on the catalogue or automatic
 * event it came from; docs/CHARTS.md section 1.2), P blue and S purple the
 * arrival circles, the status levels a station's health ring and badge, and
 * everything else the foreground or muted text colour.
 *
 * The arrival circles take the picked phase colours (`--phase-p`,
 * `--phase-s`), not the theoretical ones (`--phase-*-pred`): each is drawn
 * around a station for one of its used picks, with the radius its observed
 * time gives (`dist_km + residual / dtdd`, `circle_radius` in
 * `qn-pipeline/src/locate.rs`), not a predicted wavefront.
 */
export function overlayInk(theme: MapTheme): OverlayInk {
  return {
    accent: token(theme, "--accent"),
    muted: token(theme, "--muted-foreground"),
    foreground: token(theme, "--foreground"),
    background: token(theme, "--background"),
    phaseP: token(theme, "--phase-p"),
    phaseS: token(theme, "--phase-s"),
    ok: token(theme, "--ok"),
    warn: token(theme, "--warn"),
    danger: token(theme, "--danger"),
  }
}

/** `overlayInk` for both themes: index it with the theme being drawn. */
export const OVERLAY_COLORS: Record<MapTheme, OverlayInk> = {
  dark: overlayInk("dark"),
  light: overlayInk("light"),
}

/** A station's health ring colour (`StationCollection`'s `health`). */
export function healthInk(ink: OverlayInk): ExpressionSpecification {
  return expression([
    "match",
    ["get", "health"],
    "ok",
    ink.ok,
    "warn",
    ink.warn,
    "danger",
    ink.danger,
    ink.muted,
  ])
}

/** The image the `origin` symbol layer draws; `MapStage` registers it. */
export const ORIGIN_STAR = "qn-origin-star"

/**
 * The images of the `stations-health` badges, by health level: the shape
 * beside the ring, so a station's health is not told by colour alone
 * (docs/CHARTS.md section 1.2). `MapStage` registers them.
 */
export const HEALTH_BADGES = {
  warn: "qn-health-warn",
  danger: "qn-health-danger",
} as const

/**
 * The overlay marks' geometry in CSS px and their opacities. The layers draw
 * with these and the legend's swatches (`MapLegend`) copy them, so a swatch
 * is the mark it names.
 */
export const MARKS = {
  /** A station's dot: filled with a wave row, hollow without; ring = health. */
  station: { radius: 4.5, hollowRadius: 4, ring: 2, hollowRingOpacity: 0.8 },
  /** The health badge, centred this far right of and above the dot. */
  badge: { size: 9, offset: 6 },
  /** Used in the event's magnitude: a halo. */
  magRing: { radius: 9.5, ring: 1.5, fillOpacity: 0.14, ringOpacity: 0.85 },
  /** Used in the event's location only: a ring. */
  locatedRing: { radius: 8.5, ring: 1.5, ringOpacity: 0.85 },
  /** A catalogue earthquake: muted, sized by magnitude (`catalogRadius`). */
  catalog: { fillOpacity: 0.5, ring: 1, ringOpacity: 0.6 },
  /** An automatic event: final solid, open outlined. */
  auto: { opacity: 0.85, finalRing: 1, openRing: 2 },
  /** The newest automatic event: a halo this far outside its circle. */
  newest: { gap: 3, ring: 1.5, ringOpacity: 0.9 },
  /** The ring on the event the current one came from (catalogue or automatic). */
  source: { gap: 4, ring: 2.5 },
  /** Another workspace event, and the current one. */
  workspace: { fillOpacity: 0.3, ring: 1.5 },
  current: { fillOpacity: 0.3, ring: 2 },
  /** The arrival circles: P solid, S dashed. */
  arrival: { width: 1.2, opacityP: 0.78, opacityS: 0.72, dash: [5, 3] },
  /** The current origin's ERH: a tint inside a dashed line. */
  erh: { fillOpacity: 0.14, width: 1, dash: [2, 2] },
  /** The catalogue reference of the current event: a hollow circle. */
  reference: { radius: 7, ring: 2 },
  /** The origin star's image, CSS px square. */
  star: { size: 22 },
} as const

/** Overlay layer ids, bottom to top. */
export const OVERLAY_LAYERS = [
  "catalog",
  "catalog-loaded",
  "auto",
  "auto-newest",
  "auto-opened",
  "workspace",
  "workspace-current",
  "arrival-s",
  "arrival-p",
  "arrival-erh",
  "origin-erh",
  "origin-erh-line",
  "stations-mag-ring",
  "stations-located-ring",
  "stations",
  "stations-health",
  "reference",
  "origin",
] as const

function kindIs(kind: string): FilterSpecification {
  return filter(["==", ["get", "kind"], kind])
}

function overlayLayers(theme: MapTheme): LayerSpecification[] {
  const ink = OVERLAY_COLORS[theme]
  const shown = ["==", ["get", "shown"], true]
  const m = MARKS
  return [
    {
      // Catalogue events: reference data, neutral.
      id: "catalog",
      type: "circle",
      source: "catalog",
      paint: {
        "circle-radius": expression(["get", "radius"]),
        "circle-color": ink.muted,
        "circle-opacity": m.catalog.fillOpacity,
        "circle-stroke-width": m.catalog.ring,
        "circle-stroke-color": ink.foreground,
        "circle-stroke-opacity": m.catalog.ringOpacity,
      },
    },
    {
      // The current event was loaded from this earthquake: the accent ring.
      id: "catalog-loaded",
      type: "circle",
      source: "catalog",
      filter: filter(["==", ["get", "loaded"], true]),
      paint: {
        "circle-radius": expression(["+", ["get", "radius"], m.source.gap]),
        "circle-color": "rgba(0,0,0,0)",
        "circle-stroke-width": m.source.ring,
        "circle-stroke-color": ink.accent,
      },
    },
    {
      // Automatic events: final solid, open outlined, in the foreground.
      id: "auto",
      type: "circle",
      source: "auto",
      paint: {
        "circle-radius": expression(["get", "radius"]),
        "circle-color": expression([
          "case",
          ["==", ["get", "status"], "final"],
          ink.foreground,
          "rgba(0,0,0,0)",
        ]),
        "circle-opacity": m.auto.opacity,
        "circle-stroke-width": expression([
          "case",
          ["==", ["get", "status"], "final"],
          m.auto.finalRing,
          m.auto.openRing,
        ]),
        "circle-stroke-color": expression([
          "case",
          ["==", ["get", "status"], "final"],
          ink.background,
          ink.foreground,
        ]),
      },
    },
    {
      // The newest automatic event: a foreground halo, not the accent (the
      // accent is the current event only).
      id: "auto-newest",
      type: "circle",
      source: "auto",
      filter: filter(["==", ["get", "newest"], true]),
      paint: {
        "circle-radius": expression(["+", ["get", "radius"], m.newest.gap]),
        "circle-color": "rgba(0,0,0,0)",
        "circle-stroke-width": m.newest.ring,
        "circle-stroke-color": ink.foreground,
        "circle-stroke-opacity": m.newest.ringOpacity,
      },
    },
    {
      // The current event was opened from this automatic event: the accent ring.
      id: "auto-opened",
      type: "circle",
      source: "auto",
      filter: filter(["==", ["get", "opened"], true]),
      paint: {
        "circle-radius": expression(["+", ["get", "radius"], m.source.gap]),
        "circle-color": "rgba(0,0,0,0)",
        "circle-stroke-width": m.source.ring,
        "circle-stroke-color": ink.accent,
      },
    },
    {
      // Workspace events other than the current one: muted, translucent.
      id: "workspace",
      type: "circle",
      source: "workspace",
      filter: filter(["!=", ["get", "current"], true]),
      paint: {
        "circle-radius": expression(["get", "radius"]),
        "circle-color": ink.muted,
        "circle-opacity": m.workspace.fillOpacity,
        "circle-stroke-width": m.workspace.ring,
        "circle-stroke-color": ink.muted,
      },
    },
    {
      // The current workspace event, in the accent.
      id: "workspace-current",
      type: "circle",
      source: "workspace",
      filter: filter(["==", ["get", "current"], true]),
      paint: {
        "circle-radius": expression(["get", "radius"]),
        "circle-color": ink.accent,
        "circle-opacity": m.current.fillOpacity,
        "circle-stroke-width": m.current.ring,
        "circle-stroke-color": ink.accent,
      },
    },
    {
      // gdms-eq S arrival location circles (dashed, drawn under P).
      id: "arrival-s",
      type: "line",
      source: "circles",
      filter: filter(["==", ["get", "phase"], "S"]),
      paint: {
        "line-color": ink.phaseS,
        "line-dasharray": [...m.arrival.dash],
        "line-width": expression([
          "case",
          ["get", "dense"],
          0.8,
          m.arrival.width,
        ]),
        "line-opacity": expression([
          "case",
          ["get", "dense"],
          0.48,
          m.arrival.opacityS,
        ]),
      },
    },
    {
      // gdms-eq P arrival location circles (solid, drawn on top of S).
      id: "arrival-p",
      type: "line",
      source: "circles",
      filter: filter(["==", ["get", "phase"], "P"]),
      paint: {
        "line-color": ink.phaseP,
        "line-width": expression([
          "case",
          ["get", "dense"],
          0.8,
          m.arrival.width,
        ]),
        "line-opacity": expression([
          "case",
          ["get", "dense"],
          0.48,
          m.arrival.opacityP,
        ]),
      },
    },
    {
      // Dotted ERH circle for the live auto-monitor event's circles fallback.
      id: "arrival-erh",
      type: "line",
      source: "circles",
      filter: kindIs("erh"),
      paint: {
        "line-color": ink.foreground,
        "line-dasharray": [1.5, 2.5],
        "line-width": 1,
        "line-opacity": 0.7,
      },
    },
    {
      id: "origin-erh",
      type: "fill",
      source: "origin",
      filter: kindIs("erh"),
      paint: { "fill-color": ink.accent, "fill-opacity": m.erh.fillOpacity },
    },
    {
      id: "origin-erh-line",
      type: "line",
      source: "origin",
      filter: kindIs("erh"),
      paint: {
        "line-color": ink.accent,
        "line-dasharray": [...m.erh.dash],
        "line-width": m.erh.width,
      },
    },
    {
      // Used in the active event's magnitude: a foreground halo.
      id: "stations-mag-ring",
      type: "circle",
      source: "stations",
      filter: filter(["==", ["get", "mag"], true]),
      paint: {
        "circle-radius": m.magRing.radius,
        "circle-color": ink.foreground,
        "circle-opacity": m.magRing.fillOpacity,
        "circle-stroke-width": m.magRing.ring,
        "circle-stroke-color": ink.foreground,
        "circle-stroke-opacity": m.magRing.ringOpacity,
      },
    },
    {
      // Used in the active event's location only: a foreground ring.
      id: "stations-located-ring",
      type: "circle",
      source: "stations",
      filter: filter(["==", ["get", "located"], true]),
      paint: {
        "circle-radius": m.locatedRing.radius,
        "circle-color": "rgba(0,0,0,0)",
        "circle-stroke-width": m.locatedRing.ring,
        "circle-stroke-color": ink.foreground,
        "circle-stroke-opacity": m.locatedRing.ringOpacity,
      },
    },
    {
      // The dot: filled while the station has a wave row, hollow otherwise;
      // its ring is the station's health (ok, warn, danger, neutral), the
      // same in both windows.
      id: "stations",
      type: "circle",
      source: "stations",
      paint: {
        "circle-radius": expression([
          "case",
          shown,
          m.station.radius,
          m.station.hollowRadius,
        ]),
        "circle-color": expression([
          "case",
          shown,
          ink.foreground,
          "rgba(0,0,0,0)",
        ]),
        "circle-stroke-width": m.station.ring,
        "circle-stroke-color": healthInk(ink),
        "circle-stroke-opacity": expression([
          "case",
          shown,
          1,
          m.station.hollowRingOpacity,
        ]),
      },
    },
    {
      // A warn or danger station's shape beside its ring (⚠ triangle, ✕).
      id: "stations-health",
      type: "symbol",
      source: "stations",
      filter: filter([
        "in",
        ["get", "health"],
        ["literal", ["warn", "danger"]],
      ]),
      layout: {
        "icon-image": expression([
          "match",
          ["get", "health"],
          "warn",
          HEALTH_BADGES.warn,
          HEALTH_BADGES.danger,
        ]),
        "icon-offset": [m.badge.offset, -m.badge.offset],
        "icon-allow-overlap": true,
        "icon-ignore-placement": true,
      },
    },
    {
      id: "reference",
      type: "circle",
      source: "origin",
      filter: kindIs("reference"),
      paint: {
        "circle-radius": m.reference.radius,
        "circle-color": "rgba(0,0,0,0)",
        "circle-stroke-width": m.reference.ring,
        "circle-stroke-color": ink.foreground,
      },
    },
    {
      id: "origin",
      type: "symbol",
      source: "origin",
      filter: kindIs("origin"),
      layout: {
        "icon-image": ORIGIN_STAR,
        "icon-allow-overlap": true,
        "icon-ignore-placement": true,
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
    catalog: { type: "geojson", data: EMPTY },
    auto: { type: "geojson", data: EMPTY },
    workspace: { type: "geojson", data: EMPTY },
    circles: { type: "geojson", data: EMPTY },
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
