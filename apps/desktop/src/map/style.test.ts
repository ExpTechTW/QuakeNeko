import { expect, it } from "vitest"

import { mapStyle, type MapBase, type MapTheme } from "./style.ts"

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

it("ends every style with the catalogue, stations, and origin", () => {
  for (const base of BASES) {
    for (const theme of THEMES) {
      const style = mapStyle(base, theme)
      const ids = style.layers.map((layer) => layer.id)
      expect(ids.slice(-3)).toEqual(["catalog", "stations", "origin"])
      expect(style.sources.catalog?.type).toBe("geojson")
      expect(style.sources.stations?.type).toBe("geojson")
      expect(style.sources.origin?.type).toBe("geojson")
    }
  }
})
