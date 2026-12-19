import { expect, it } from "vitest"

import { token } from "@/lib/tokens.ts"
import {
  basemapSurfaces,
  HEALTH_BADGES,
  mapStyle,
  MARKS,
  ORIGIN_STAR,
  OVERLAY_COLORS,
  OVERLAY_LAYERS,
  type MapBase,
  type MapTheme,
} from "./style.ts"

const BASES: MapBase[] = ["standard", "terrain", "streets"]
const THEMES: MapTheme[] = ["dark", "light"]

const BASEMAP_TILES =
  "https://static.lb.exptech.dev/api/v1/map/tiles/{z}/{x}/{y}.pbf"
const TERRAIN_TILES =
  "https://static.lb.exptech.dev/api/v1/map/terrain/{z}/{x}/{y}.png"
const GSI_TILES = "https://static.lb.exptech.dev/api/v1/map/gsi/{z}/{x}/{y}.pbf"

function vectorTiles(style: ReturnType<typeof mapStyle>, id: string) {
  const source = style.sources[id]
  expect(source?.type).toBe("vector")
  if (source?.type !== "vector") {
    return []
  }
  return source.tiles ?? []
}

it("standard has no terrain or gsi source", () => {
  for (const theme of THEMES) {
    const style = mapStyle("standard", theme)
    expect(style.sources.terrain).toBeUndefined()
    expect(style.sources.gsi).toBeUndefined()
    expect(
      Object.values(style.sources).some(
        (source) => source.type === "raster-dem"
      )
    ).toBe(false)
    expect(style.layers.some((layer) => layer.type === "hillshade")).toBe(false)
  }
})

it("terrain has one mapbox raster-dem and one hillshade layer", () => {
  for (const theme of THEMES) {
    const style = mapStyle("terrain", theme)
    const dems = Object.values(style.sources).filter(
      (source) => source.type === "raster-dem"
    )
    expect(dems).toHaveLength(1)
    expect(dems[0]).toMatchObject({
      encoding: "mapbox",
      tiles: [TERRAIN_TILES],
      minzoom: 0,
      maxzoom: 11,
      tileSize: 512,
      bounds: [110, 10, 132, 35],
    })
    const hills = style.layers.filter((layer) => layer.type === "hillshade")
    expect(hills).toHaveLength(1)
    expect(hills[0]).toMatchObject({
      source: "terrain",
      paint: {
        "hillshade-shadow-color": "#000000",
        "hillshade-highlight-color": "#ffffff",
        "hillshade-accent-color": "#000000",
        "hillshade-exaggeration": 0.3,
        "hillshade-illumination-direction": 335,
      },
    })
    expect(style.sources.gsi).toBeUndefined()
  }
})

it("streets has the gsi source and no terrain", () => {
  for (const theme of THEMES) {
    const style = mapStyle("streets", theme)
    expect(style.sources.gsi?.type).toBe("vector")
    expect(style.sources.terrain).toBeUndefined()
    expect(
      Object.values(style.sources).some(
        (source) => source.type === "raster-dem"
      )
    ).toBe(false)
  }
})

it("uses the ExpTech tile urls", () => {
  for (const theme of THEMES) {
    expect(vectorTiles(mapStyle("standard", theme), "map")).toEqual([
      BASEMAP_TILES,
    ])
    expect(vectorTiles(mapStyle("terrain", theme), "map")).toEqual([
      BASEMAP_TILES,
    ])
    const terrain = mapStyle("terrain", theme).sources.terrain
    expect(terrain?.type).toBe("raster-dem")
    if (terrain?.type === "raster-dem") {
      expect(terrain.tiles).toEqual([TERRAIN_TILES])
    }
    expect(vectorTiles(mapStyle("streets", theme), "map")).toEqual([
      BASEMAP_TILES,
    ])
    expect(vectorTiles(mapStyle("streets", theme), "gsi")).toEqual([GSI_TILES])
  }
})

it("streets omits the park and boundary groups", () => {
  for (const theme of THEMES) {
    const layers = mapStyle("streets", theme).layers.filter(
      (layer) => "source" in layer && layer.source === "gsi"
    )
    const sourceLayers = layers.flatMap((layer) =>
      "source-layer" in layer && layer["source-layer"]
        ? [layer["source-layer"]]
        : []
    )
    const ids = layers.map((layer) => layer.id)
    for (const id of ["gsi-park", "gsi-park-outline", "gsi-boundary"]) {
      expect(ids).not.toContain(id)
    }
    expect(sourceLayers).not.toContain("boundary")
    expect(sourceLayers).not.toContain("park")
  }
})

it("ends every style with the catalogue, event and station overlays", () => {
  for (const base of BASES) {
    for (const theme of THEMES) {
      const style = mapStyle(base, theme)
      const ids = style.layers.map((layer) => layer.id)
      expect(ids.slice(-OVERLAY_LAYERS.length)).toEqual([...OVERLAY_LAYERS])
      expect(OVERLAY_LAYERS).toEqual([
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
      ])
      expect(style.sources.catalog?.type).toBe("geojson")
      expect(style.sources.auto?.type).toBe("geojson")
      expect(style.sources.workspace?.type).toBe("geojson")
      expect(style.sources.circles?.type).toBe("geojson")
      expect(style.sources.stations?.type).toBe("geojson")
      expect(style.sources.origin?.type).toBe("geojson")
    }
  }
})

it("draws a station dot filled for a wave row and ringed in its health, the event's stations with foreground halos", () => {
  for (const theme of THEMES) {
    const style = mapStyle("standard", theme)
    const layer = (id: string) => style.layers.find((item) => item.id === id)
    const ink = OVERLAY_COLORS[theme]
    const shown = ["==", ["get", "shown"], true]
    expect(layer("stations")).toMatchObject({
      type: "circle",
      source: "stations",
      paint: {
        "circle-color": ["case", shown, ink.foreground, "rgba(0,0,0,0)"],
        "circle-stroke-color": [
          "match",
          ["get", "health"],
          "ok",
          ink.ok,
          "warn",
          ink.warn,
          "danger",
          ink.danger,
          ink.muted,
        ],
      },
    })
    expect(layer("stations-mag-ring")).toMatchObject({
      type: "circle",
      source: "stations",
      filter: ["==", ["get", "mag"], true],
      paint: {
        "circle-radius": MARKS.magRing.radius,
        "circle-color": ink.foreground,
        "circle-stroke-color": ink.foreground,
      },
    })
    expect(layer("stations-located-ring")).toMatchObject({
      type: "circle",
      source: "stations",
      filter: ["==", ["get", "located"], true],
      paint: {
        "circle-radius": MARKS.locatedRing.radius,
        "circle-color": "rgba(0,0,0,0)",
        "circle-stroke-color": ink.foreground,
      },
    })
  }
})

// docs/CHARTS.md section 1.2: a status is never told by colour alone.
it("gives a warn or danger station its badge beside the ring", () => {
  const style = mapStyle("standard", "dark")
  const ids = style.layers.map((item) => item.id)
  expect(
    style.layers.find((item) => item.id === "stations-health")
  ).toMatchObject({
    type: "symbol",
    source: "stations",
    filter: ["in", ["get", "health"], ["literal", ["warn", "danger"]]],
    layout: {
      "icon-image": [
        "match",
        ["get", "health"],
        "warn",
        HEALTH_BADGES.warn,
        HEALTH_BADGES.danger,
      ],
      "icon-offset": [MARKS.badge.offset, -MARKS.badge.offset],
      "icon-allow-overlap": true,
    },
  })
  // Over the dots, under the event's star.
  expect(ids.indexOf("stations-health")).toBe(ids.indexOf("stations") + 1)
  expect(ids.indexOf("stations-health")).toBeLessThan(ids.indexOf("origin"))
})

// docs/CHARTS.md section 1.2: the accent is the current event and its ERH
// only (its star, circle, ERH, and the ring on the event it came from).
it("keeps the accent to the current event's layers", () => {
  const CURRENT = new Set([
    "catalog-loaded",
    "auto-opened",
    "workspace-current",
    "origin-erh",
    "origin-erh-line",
  ])
  for (const theme of THEMES) {
    const ink = OVERLAY_COLORS[theme]
    const overlays = mapStyle("standard", theme).layers.slice(
      -OVERLAY_LAYERS.length
    )
    const accented = overlays
      .filter((layer) => JSON.stringify(layer).includes(ink.accent))
      .map((layer) => layer.id)
    expect(new Set(accented)).toEqual(CURRENT)
  }
})

it("names the basemap's sea and land as the surfaces a mark sits on", () => {
  expect(basemapSurfaces("dark")).toEqual(["#1f2025", "#3F4045"])
  expect(basemapSurfaces("light")).toEqual(["#E0E0E0", "#ADADAD"])
})

it("reads the overlay colours from the page tokens of each theme", () => {
  for (const theme of THEMES) {
    const ink = OVERLAY_COLORS[theme]
    expect(ink).toMatchObject({
      accent: token(theme, "--accent"),
      muted: token(theme, "--muted-foreground"),
      foreground: token(theme, "--foreground"),
      background: token(theme, "--background"),
      phaseP: token(theme, "--phase-p"),
      phaseS: token(theme, "--phase-s"),
      ok: token(theme, "--ok"),
      warn: token(theme, "--warn"),
      danger: token(theme, "--danger"),
    })
    // Every overlay colour is a token or transparent: nothing copied in as hex.
    const allowed = new Set([...Object.values(ink), "rgba(0,0,0,0)"])
    const overlays = mapStyle("standard", theme).layers.slice(
      -OVERLAY_LAYERS.length
    )
    const colours = JSON.stringify(overlays).match(
      /#[0-9a-fA-F]{3,8}\b|rgba?\([^)]*\)/g
    )
    expect([...new Set(colours)].filter((c) => !allowed.has(c))).toEqual([])
  }
  // The themes differ where the tokens differ.
  expect(OVERLAY_COLORS.light.phaseS).not.toBe(OVERLAY_COLORS.dark.phaseS)
})

// The arrival circles come from the picks (each used pick's observed time
// sets its radius), so they take the picked phase colours, not the
// theoretical arrivals' (docs/DESIGN.md, "Phase colours").
it("draws the arrival circles in the picked phase colours, not the theoretical ones", () => {
  for (const theme of THEMES) {
    const ink = OVERLAY_COLORS[theme]
    expect(ink.phaseP).not.toBe(token(theme, "--phase-p-pred"))
    expect(ink.phaseS).not.toBe(token(theme, "--phase-s-pred"))
  }
})

it("draws rows in the accent, the origin as the star image, the reference hollow", () => {
  for (const theme of THEMES) {
    const style = mapStyle("standard", theme)
    const layer = (id: string) => style.layers.find((item) => item.id === id)
    const ink = OVERLAY_COLORS[theme]
    expect(layer("catalog-loaded")).toMatchObject({
      filter: ["==", ["get", "loaded"], true],
      paint: { "circle-stroke-color": ink.accent },
    })
    expect(layer("origin")).toMatchObject({
      type: "symbol",
      source: "origin",
      filter: ["==", ["get", "kind"], "origin"],
      layout: { "icon-image": ORIGIN_STAR },
    })
    expect(layer("reference")).toMatchObject({
      type: "circle",
      filter: ["==", ["get", "kind"], "reference"],
      paint: { "circle-color": "rgba(0,0,0,0)" },
    })
    expect(layer("origin-erh")).toMatchObject({
      type: "fill",
      filter: ["==", ["get", "kind"], "erh"],
      paint: { "fill-color": ink.accent },
    })
    expect(layer("arrival-p")).toMatchObject({
      type: "line",
      source: "circles",
      filter: ["==", ["get", "phase"], "P"],
      paint: { "line-color": ink.phaseP },
    })
    expect(layer("arrival-s")).toMatchObject({
      type: "line",
      source: "circles",
      filter: ["==", ["get", "phase"], "S"],
      paint: {
        "line-color": ink.phaseS,
        "line-dasharray": [5, 3],
      },
    })
  }
})

it("draws automatic events final solid, open outlined, the newest with a foreground halo", () => {
  for (const theme of THEMES) {
    const style = mapStyle("standard", theme)
    const layer = style.layers.find((item) => item.id === "auto")
    const ink = OVERLAY_COLORS[theme]
    expect(layer).toMatchObject({
      type: "circle",
      source: "auto",
      paint: { "circle-radius": ["get", "radius"] },
    })
    if (layer?.type !== "circle") {
      throw new Error("auto is not a circle layer")
    }
    const paint = layer.paint ?? {}
    // Fill: the foreground when final, transparent while open.
    expect(paint["circle-color"]).toEqual([
      "case",
      ["==", ["get", "status"], "final"],
      ink.foreground,
      "rgba(0,0,0,0)",
    ])
    expect(paint["circle-stroke-color"]).toEqual([
      "case",
      ["==", ["get", "status"], "final"],
      ink.background,
      ink.foreground,
    ])
    // The newest: a halo outside its circle, not the accent.
    expect(
      style.layers.find((item) => item.id === "auto-newest")
    ).toMatchObject({
      type: "circle",
      source: "auto",
      filter: ["==", ["get", "newest"], true],
      paint: {
        "circle-radius": ["+", ["get", "radius"], MARKS.newest.gap],
        "circle-color": "rgba(0,0,0,0)",
        "circle-stroke-color": ink.foreground,
      },
    })
    expect(paint["circle-stroke-width"]).toEqual([
      "case",
      ["==", ["get", "status"], "final"],
      1,
      2,
    ])
    expect(
      style.layers.find((item) => item.id === "auto-opened")
    ).toMatchObject({
      type: "circle",
      source: "auto",
      filter: ["==", ["get", "opened"], true],
      paint: {
        "circle-color": "rgba(0,0,0,0)",
        "circle-stroke-color": ink.accent,
      },
    })
    // Above the catalogue, below the stations.
    const ids = style.layers.map((item) => item.id)
    expect(ids.indexOf("auto")).toBeGreaterThan(ids.indexOf("catalog-loaded"))
    expect(ids.indexOf("auto")).toBeLessThan(ids.indexOf("stations"))
  }
})

it("draws the workspace events muted and the current one in the accent", () => {
  for (const theme of THEMES) {
    const style = mapStyle("standard", theme)
    const layer = (id: string) => style.layers.find((item) => item.id === id)
    const ink = OVERLAY_COLORS[theme]
    expect(layer("workspace")).toMatchObject({
      type: "circle",
      source: "workspace",
      filter: ["!=", ["get", "current"], true],
      paint: {
        "circle-radius": ["get", "radius"],
        "circle-color": ink.muted,
        "circle-stroke-color": ink.muted,
      },
    })
    expect(layer("workspace-current")).toMatchObject({
      type: "circle",
      source: "workspace",
      filter: ["==", ["get", "current"], true],
      paint: {
        "circle-radius": ["get", "radius"],
        "circle-stroke-color": ink.accent,
      },
    })
    // Translucent fills: the basemap and the auto layer show through.
    for (const id of ["workspace", "workspace-current"]) {
      const item = layer(id)
      if (item?.type !== "circle") {
        throw new Error(`${id} is not a circle layer`)
      }
      expect(item.paint?.["circle-opacity"]).toBeLessThan(0.5)
    }
    // Above the automatic events, below the current origin's ERH and the stations.
    const ids = style.layers.map((item) => item.id)
    expect(ids.indexOf("workspace")).toBeGreaterThan(ids.indexOf("auto-opened"))
    expect(ids.indexOf("workspace-current")).toBe(ids.indexOf("workspace") + 1)
    expect(ids.indexOf("workspace-current")).toBeLessThan(
      ids.indexOf("origin-erh")
    )
  }
})
