import { expect, it } from "vitest"

import {
  mapStyle,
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
        "auto-opened",
        "workspace",
        "workspace-current",
        "arrival-s",
        "arrival-p",
        "arrival-erh",
        "origin-erh",
        "origin-erh-line",
        "stations-mag-ring",
        "stations-anomaly-ring",
        "stations",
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

it("draws rows in the accent, the origin as the star image, the reference hollow", () => {
  for (const theme of THEMES) {
    const style = mapStyle("standard", theme)
    const layer = (id: string) => style.layers.find((item) => item.id === id)
    const ink = OVERLAY_COLORS[theme]
    expect(JSON.stringify(layer("stations"))).toContain(ink.accent)
    expect(JSON.stringify(layer("stations"))).toContain(ink.mag)
    expect(JSON.stringify(layer("stations"))).toContain(ink.danger)
    expect(JSON.stringify(layer("stations"))).toContain(ink.unused)
    expect(layer("stations-mag-ring")).toMatchObject({
      type: "circle",
      source: "stations",
      filter: ["==", ["get", "mag"], true],
      paint: { "circle-stroke-color": ink.mag },
    })
    expect(layer("stations-anomaly-ring")).toMatchObject({
      type: "circle",
      source: "stations",
      filter: ["==", ["get", "anomaly"], true],
      paint: { "circle-stroke-color": ink.danger },
    })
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
      paint: { "line-color": ink.circleP },
    })
    expect(layer("arrival-s")).toMatchObject({
      type: "line",
      source: "circles",
      filter: ["==", ["get", "phase"], "S"],
      paint: {
        "line-color": ink.circleS,
        "line-dasharray": [5, 3],
      },
    })
  }
})

it("draws automatic events final solid, open outlined, the newest in the accent", () => {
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
    // Fill: transparent unless final; a final newest one is accent.
    expect(paint["circle-color"]).toEqual([
      "case",
      ["!=", ["get", "status"], "final"],
      "rgba(0,0,0,0)",
      ["get", "newest"],
      ink.accent,
      ink.foreground,
    ])
    expect(paint["circle-stroke-color"]).toEqual([
      "case",
      ["get", "newest"],
      ink.accent,
      ["==", ["get", "status"], "final"],
      ink.background,
      ink.foreground,
    ])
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
