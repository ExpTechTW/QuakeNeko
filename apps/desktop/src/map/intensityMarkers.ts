import type { Map as MaplibreMap } from "maplibre-gl"

import { SCALE_RING, scaleNeedsRing } from "@/lib/intensityScale.ts"
import { tokenCss } from "@/lib/tokens.ts"
import { uiFontPx, uiFontVar } from "@/lib/uiFont.ts"
import type { IntensityPoint } from "./intensity.ts"
import { basemapSurfaces, OVERLAY_COLORS, type MapTheme } from "./style.ts"

/** A ball's diameter in `micro` type sizes: about 19 px in compact density. */
const BALL_EM = 1.9
/** A grey dot's diameter in `micro` type sizes. */
const DOT_EM = 0.75

/**
 * Whether a mark filled with `fill` needs the low-contrast ring on the
 * basemap of `theme` (docs/CHARTS.md section 1.3): below 3:1 on the sea or
 * the land, e.g. CWA 1 `#003264` on the dark land, the pale MMI levels and
 * the grey below-scale dot on the light one.
 */
export function markNeedsRing(fill: string, theme: MapTheme): boolean {
  return basemapSurfaces(theme).some((surface) => scaleNeedsRing(fill, surface))
}

/**
 * A mark's outline as a CSS `box-shadow`: the 1.5 px `--foreground` ring at
 * 60 % where the class colour is low-contrast, else a 1 px background
 * keyline; both over a soft drop shadow.
 */
export function markShadow(fill: string, theme: MapTheme): string {
  const drop = "0 1px 2px rgb(0 0 0 / 0.45)"
  if (markNeedsRing(fill, theme)) {
    const ring = tokenCss(theme, "--foreground", SCALE_RING.alpha)
    return `0 0 0 ${SCALE_RING.widthPx}px ${ring}, ${drop}`
  }
  return `0 0 0 1px ${OVERLAY_COLORS[theme].background}, ${drop}`
}

interface Drawn {
  point: IntensityPoint
  el: HTMLSpanElement
  x: number
  y: number
  transform: string
}

function markElement(point: IntensityPoint, theme: MapTheme): HTMLSpanElement {
  const el = document.createElement("span")
  const { mark } = point
  el.dataset.intensityStation = point.code
  el.dataset.intensityMark = mark.kind
  el.style.position = "absolute"
  el.style.left = "0"
  el.style.top = "0"
  el.style.pointerEvents = "none"
  el.style.boxSizing = "border-box"
  el.style.borderRadius = "9999px"
  el.style.backgroundColor = mark.style.bg
  el.style.boxShadow = markShadow(mark.style.bg, theme)
  if (markNeedsRing(mark.style.bg, theme)) {
    el.dataset.scaleRing = ""
  }
  if (mark.kind === "dot") {
    const size = `calc(${uiFontVar("micro")} * ${DOT_EM})`
    el.style.width = size
    el.style.height = size
    return el
  }
  const size = `calc(${uiFontVar("micro")} * ${BALL_EM})`
  el.dataset.intensityLevel = mark.label
  el.textContent = mark.label
  el.style.minWidth = size
  el.style.height = size
  el.style.padding = "0 2px"
  el.style.display = "flex"
  el.style.alignItems = "center"
  el.style.justifyContent = "center"
  el.style.color = mark.style.fg
  el.style.fontSize = uiFontVar("micro")
  el.style.fontWeight = "700"
  el.style.lineHeight = "1"
  el.style.whiteSpace = "nowrap"
  el.style.fontVariantNumeric = "tabular-nums"
  return el
}

/**
 * The 震度 mode's marks: one overlay layer over the canvas, as the station
 * codes are, placed by one `move` listener. The points come lowest first,
 * so the layer's children stack the higher levels on top. The marks take
 * no pointer events; `hit` finds the topmost one under a point for the
 * map's own hover and menu handlers.
 */
export class IntensityMarkers {
  private drawn: Drawn[] = []
  private points: readonly IntensityPoint[] | null = null
  private theme: MapTheme | null = null
  private map: MaplibreMap | null = null
  private readonly layer = document.createElement("div")
  private readonly onMove = () => this.place(false)
  private readonly onMoveEnd = () => this.place(true)

  constructor() {
    this.layer.dataset.intensityMarkers = ""
    this.layer.style.position = "absolute"
    this.layer.style.left = "0"
    this.layer.style.top = "0"
    this.layer.style.pointerEvents = "none"
  }

  update(map: MaplibreMap, points: readonly IntensityPoint[], theme: MapTheme) {
    this.attach(map)
    if (points === this.points && theme === this.theme) {
      return
    }
    for (const item of this.drawn) {
      item.el.remove()
    }
    this.drawn = points.map((point) => {
      const el = markElement(point, theme)
      this.layer.append(el)
      return { point, el, x: Number.NaN, y: Number.NaN, transform: "" }
    })
    this.points = points
    this.theme = theme
    this.place(true)
  }

  clear() {
    for (const item of this.drawn) {
      item.el.remove()
    }
    this.drawn = []
    this.points = null
    this.theme = null
    if (this.map) {
      this.map.off("move", this.onMove)
      this.map.off("moveend", this.onMoveEnd)
      this.map = null
    }
    this.layer.remove()
  }

  /** The code of the topmost mark under `(x, y)` (map pixels), or null. */
  hit(x: number, y: number): string | null {
    const micro = uiFontPx("micro")
    for (let i = this.drawn.length - 1; i >= 0; i -= 1) {
      const item = this.drawn[i]
      if (!item) {
        continue
      }
      const reach =
        (item.point.mark.kind === "dot" ? DOT_EM : BALL_EM) * micro * 0.5 + 2
      if (Math.hypot(item.x - x, item.y - y) <= reach) {
        return item.point.code
      }
    }
    return null
  }

  private attach(map: MaplibreMap) {
    if (this.map === map) {
      return
    }
    this.clear()
    this.map = map
    map.getCanvasContainer().append(this.layer)
    map.on("move", this.onMove)
    map.on("moveend", this.onMoveEnd)
  }

  private place(round: boolean) {
    const map = this.map
    if (!map) {
      return
    }
    for (const item of this.drawn) {
      const at = map.project([item.point.lng, item.point.lat])
      item.x = at.x
      item.y = at.y
      const x = round ? Math.round(at.x) : at.x
      const y = round ? Math.round(at.y) : at.y
      const transform = `translate(-50%,-50%) translate(${x}px, ${y}px)`
      if (item.transform !== transform) {
        item.transform = transform
        item.el.style.transform = transform
      }
    }
  }
}
