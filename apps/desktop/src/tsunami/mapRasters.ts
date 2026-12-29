import { CanvasSource, type Map as MaplibreMap } from "maplibre-gl"

import type { FieldPicture } from "@/engine/tsunami.ts"
import { hexRgba, type ThemeName } from "@/lib/tokens.ts"
import { paintField, type FieldScale } from "@/lib/tsunamiScale.ts"
import { basemapSurfaces } from "@/map/style.ts"
import { imageCorners, lonNear, mercatorY } from "./geo.ts"

/**
 * The fields on the map: a canvas per grid, the finer ones on top. Rows are
 * even in Web Mercator's y, so the four corners place a canvas exactly.
 *
 * Below the basemap's own land lies the land of the simulation in the same
 * colour: the map can be read without the tile server, and shows where the
 * coast is as the model sees it.
 */

/** A window in pixels: left, top, right, bottom. */
type Box = [number, number, number, number]

/** The pixels of `outer` that `inner` covers whole; null when there are none. */
export function coveredPixels(
  outer: FieldPicture,
  inner: FieldPicture
): Box | null {
  const middle = (outer.west + outer.east) / 2
  const shift = lonNear(inner.west, middle) - inner.west
  const column = (lon: number) =>
    ((lon + shift - outer.west) / (outer.east - outer.west)) * outer.width
  const top = mercatorY(outer.north)
  const row = (lat: number) =>
    ((top - mercatorY(lat)) / (top - mercatorY(outer.south))) * outer.height
  const box: Box = [
    Math.max(0, Math.ceil(column(inner.west) - 1e-6)),
    Math.max(0, Math.ceil(row(inner.north) - 1e-6)),
    Math.min(outer.width, Math.floor(column(inner.east) + 1e-6)),
    Math.min(outer.height, Math.floor(row(inner.south) + 1e-6)),
  ]
  return box[2] > box[0] && box[3] > box[1] ? box : null
}

/** Empties the pixels of picture `i` that a finer grid draws. */
function cutOut(
  context: CanvasRenderingContext2D,
  pictures: readonly FieldPicture[],
  i: number
) {
  for (const finer of pictures.slice(i + 1)) {
    const box = coveredPixels(pictures[i]!, finer)
    if (box !== null) {
      context.clearRect(box[0], box[1], box[2] - box[0], box[3] - box[1])
    }
  }
}

type Painter = (picture: FieldPicture, out: Uint8ClampedArray) => void

/** A stack of canvases in one place among the map's layers. */
class RasterStack {
  private readonly map: MaplibreMap
  private readonly name: string
  private readonly before: string
  private readonly canvases: HTMLCanvasElement[] = []

  constructor(map: MaplibreMap, name: string, before: string) {
    this.map = map
    this.name = name
    this.before = before
  }

  private id(i: number): string {
    return `tsunami-${this.name}-${i}`
  }

  draw(pictures: readonly FieldPicture[], paint: Painter) {
    pictures.forEach((picture, i) => {
      const canvas = (this.canvases[i] ??= document.createElement("canvas"))
      const { width, height } = picture
      if (canvas.width !== width || canvas.height !== height) {
        canvas.width = width
        canvas.height = height
      }
      const context = canvas.getContext("2d")
      if (context === null) {
        return
      }
      const image = context.createImageData(width, height)
      paint(picture, image.data)
      context.putImageData(image, 0, 0)
      cutOut(context, pictures, i)
      this.show(i, canvas, picture)
    })
    for (let i = pictures.length; i < this.canvases.length; i += 1) {
      if (this.map.getLayer(this.id(i))) {
        this.map.setLayoutProperty(this.id(i), "visibility", "none")
      }
    }
  }

  private show(i: number, canvas: HTMLCanvasElement, picture: FieldPicture) {
    const id = this.id(i)
    const coordinates = imageCorners(picture)
    const source = this.map.getSource(id)
    if (source instanceof CanvasSource) {
      source.setCoordinates(coordinates)
      // Takes the canvas over once: it is read only while it "plays".
      source.play()
      source.pause()
      this.map.setLayoutProperty(id, "visibility", "visible")
      return
    }
    this.map.addSource(id, {
      type: "canvas",
      canvas,
      coordinates,
      animate: false,
    })
    this.map.addLayer(
      {
        id,
        type: "raster",
        source: id,
        paint: { "raster-fade-duration": 0 },
      },
      this.map.getLayer(this.before) ? this.before : undefined
    )
  }
}

export interface FieldScene {
  /** The field on each grid, the outer one first. */
  pictures: readonly FieldPicture[]
  scale: FieldScale
  /** The depths of the same grids; null during a run, which does not say them. */
  depths: readonly FieldPicture[] | null
}

export class MapRasters {
  private readonly theme: ThemeName
  private readonly land: RasterStack
  private readonly field: RasterStack
  private landOf: readonly FieldPicture[] | null = null

  constructor(map: MaplibreMap, theme: ThemeName) {
    this.theme = theme
    this.land = new RasterStack(map, "land", "global")
    this.field = new RasterStack(map, "field", "town-outline")
  }

  draw(scene: FieldScene | null) {
    if (scene === null) {
      this.land.draw([], () => undefined)
      this.field.draw([], () => undefined)
      this.landOf = null
      return
    }
    // Without the depths, land is where the wave field has no value.
    const ground = scene.depths ?? scene.pictures
    const isLand =
      scene.depths === null
        ? (value: number) => Number.isNaN(value)
        : (depth: number) => !(depth > 0)
    if (this.landOf !== ground) {
      this.landOf = ground
      this.land.draw(ground, ({ data }, out) =>
        paintLand(data, isLand, this.theme, out)
      )
    }
    this.field.draw(scene.pictures, (picture, out) =>
      paintField(picture.data, picture.width, scene.scale, this.theme, out)
    )
  }
}

function paintLand(
  data: Float32Array,
  isLand: (value: number) => boolean,
  theme: ThemeName,
  out: Uint8ClampedArray
) {
  const colour = hexRgba(basemapSurfaces(theme)[1]!)
  if (colour === null) {
    return
  }
  const [r, g, b, a] = colour.map((v) => Math.round(v * 255))
  for (let i = 0; i < data.length; i += 1) {
    if (isLand(data[i]!)) {
      out[i * 4] = r!
      out[i * 4 + 1] = g!
      out[i * 4 + 2] = b!
      out[i * 4 + 3] = a!
    }
  }
}
