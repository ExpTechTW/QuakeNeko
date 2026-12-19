import type { Map as MaplibreMap } from "maplibre-gl"

import { starPoints } from "./overlay.ts"
import {
  HEALTH_BADGES,
  MARKS,
  ORIGIN_STAR,
  OVERLAY_COLORS,
  type MapTheme,
} from "./style.ts"

/**
 * The image marks of the map's symbol layers (the origin star, the health
 * badges), as geometry in CSS px. `MapStage` draws them into images for
 * MapLibre and the legend (`MapLegend`) draws the same geometry as SVG, so a
 * swatch is the mark it names.
 */

/** The origin star's outline in its `MARKS.star.size` square, 1 px below the centre. */
export function originStar(): [number, number][] {
  const size = MARKS.star.size
  return starPoints(size / 2, size / 2 + 1, size / 2 - 2, size / 5)
}

/** The star's outline in the background colour, CSS px. */
export const STAR_OUTLINE_PX = 1.5

export type BadgeLevel = keyof typeof HEALTH_BADGES

/**
 * Each health badge as an SVG path in its `MARKS.badge.size` square: warn a
 * filled triangle (the ⚠ of the status icons), danger a stroked ✕.
 */
export const BADGE_PATH: Record<BadgeLevel, string> = {
  warn: "M4.5 0.8L8.4 8.2H0.6Z",
  danger: "M2 2L7 7M7 2L2 7",
}

/**
 * Badge line widths, CSS px: the triangle's outline and the ✕ in the
 * background colour (`halo`) under the ✕ itself (`cross`), so both read on
 * any basemap.
 */
export const BADGE_STROKE = { outline: 1, halo: 3.4, cross: 1.8 } as const

/** Device pixels per CSS px of the images. */
const RATIO = 2

function canvasOf(size: number): CanvasRenderingContext2D | null {
  const canvas = document.createElement("canvas")
  canvas.width = size * RATIO
  canvas.height = size * RATIO
  const context = canvas.getContext("2d")
  context?.scale(RATIO, RATIO)
  return context
}

function register(
  map: MaplibreMap,
  id: string,
  context: CanvasRenderingContext2D
) {
  if (map.hasImage(id)) {
    map.removeImage(id)
  }
  const { width, height } = context.canvas
  map.addImage(id, context.getImageData(0, 0, width, height), {
    pixelRatio: RATIO,
  })
}

/** Registers the origin star for the `origin` symbol layer (styles drop images). */
export function addStar(map: MaplibreMap, theme: MapTheme) {
  const context = canvasOf(MARKS.star.size)
  if (!context) {
    return
  }
  const ink = OVERLAY_COLORS[theme]
  context.beginPath()
  originStar().forEach(([x, y], index) => {
    if (index === 0) {
      context.moveTo(x, y)
    } else {
      context.lineTo(x, y)
    }
  })
  context.closePath()
  context.fillStyle = ink.accent
  context.fill()
  context.lineWidth = STAR_OUTLINE_PX
  context.lineJoin = "round"
  context.strokeStyle = ink.background
  context.stroke()
  register(map, ORIGIN_STAR, context)
}

/** Registers the warn and danger badges for the `stations-health` layer. */
export function addHealthBadges(map: MaplibreMap, theme: MapTheme) {
  const ink = OVERLAY_COLORS[theme]
  for (const level of Object.keys(HEALTH_BADGES) as BadgeLevel[]) {
    const context = canvasOf(MARKS.badge.size)
    if (!context) {
      continue
    }
    const path = new Path2D(BADGE_PATH[level])
    context.lineJoin = "round"
    context.lineCap = "round"
    if (level === "warn") {
      context.fillStyle = ink.warn
      context.fill(path)
      context.lineWidth = BADGE_STROKE.outline
      context.strokeStyle = ink.background
      context.stroke(path)
    } else {
      context.lineWidth = BADGE_STROKE.halo
      context.strokeStyle = ink.background
      context.stroke(path)
      context.lineWidth = BADGE_STROKE.cross
      context.strokeStyle = ink.danger
      context.stroke(path)
    }
    register(map, HEALTH_BADGES[level], context)
  }
}

/** Whether `id` is one of the images this module draws. */
export function isMarkImage(id: string): boolean {
  return (
    id === ORIGIN_STAR ||
    (Object.values(HEALTH_BADGES) as string[]).includes(id)
  )
}
