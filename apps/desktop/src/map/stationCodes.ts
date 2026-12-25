import type { Map as MaplibreMap, PaddingOptions } from "maplibre-gl"

import { canvasFont, uiFontPx, uiFontVar } from "@/lib/uiFont.ts"
import type { StationCollection } from "./overlay.ts"
import { OverlayLayer, type Mark } from "./overlayLayer.ts"
import { OVERLAY_COLORS, type MapTheme } from "./style.ts"

/** The flat padding of every fit, CSS px. */
export const FIT_PADDING = 28

type CodeFeature = StationCollection["features"][number]

/** One station-code label and what it was drawn from. */
interface CodeLabel extends Mark {
  code: string
  status: CodeFeature["properties"]["status"]
}

/** The code's left edge sits this far right of its dot, centred on it. */
const CODE_OFFSET_PX = 8
/** The codes' font family; their size is the `micro` type size. */
const CODE_FONT_FAMILY = 'ui-monospace, "SF Mono", Menlo, monospace'
/**
 * A monospace cell's advance in em, for measuring a code where the page has
 * no canvas to measure it with: SF Mono (`ui-monospace` on macOS) draws
 * about 0.62 em, Menlo 0.6 em; the wider one keeps the codes on the map.
 */
const MONO_ADVANCE_EM = 0.62

/** The text drawn for a station code: the station part of `NET.STA`. */
function codeText(code: string): string {
  return code.split(".").at(-1) ?? code
}

/** The codes of the magnitude stations and the excluded ones are bold. */
function codeWeight(status: CodeFeature["properties"]["status"]): number {
  return status === "mag" || status === "anomaly" ? 600 : 400
}

let measureContext: CanvasRenderingContext2D | null | undefined

/**
 * The widest of these station codes as the code labels draw it, in CSS px:
 * measured in the labels' own font (family, the `micro` size now, weight).
 */
function widestCodePx(features: readonly CodeFeature[]): number {
  if (measureContext === undefined) {
    measureContext = document.createElement("canvas").getContext("2d")
  }
  const context = measureContext
  let widest = 0
  for (const feature of features) {
    const text = codeText(feature.properties.code)
    let width: number
    if (context) {
      context.font = canvasFont(
        "micro",
        CODE_FONT_FAMILY,
        codeWeight(feature.properties.status)
      )
      width = context.measureText(text).width
    } else {
      width = text.length * MONO_ADVANCE_EM * uiFontPx("micro")
    }
    widest = Math.max(widest, width)
  }
  return widest
}

/**
 * The padding of a fit to every station while the codes are drawn: each code
 * hangs CODE_OFFSET_PX right of its dot, so the right side also leaves room
 * for that offset and the widest code, and the easternmost codes stay wholly
 * on the map. A code is centred on its dot's height and starts right of it,
 * so the top, bottom and left keep the flat padding.
 */
export function codesFitPadding(
  features: readonly CodeFeature[]
): PaddingOptions {
  return {
    top: FIT_PADDING,
    bottom: FIT_PADDING,
    left: FIT_PADDING,
    right: FIT_PADDING + CODE_OFFSET_PX + Math.ceil(widestCodePx(features)),
  }
}

function codeLabel(feature: CodeFeature, theme: MapTheme): CodeLabel {
  const code = feature.properties.code
  const el = document.createElement("span")
  el.dataset.stationCode = code
  el.dataset.ui = "label"
  el.textContent = codeText(code)
  el.style.position = "absolute"
  el.style.left = "0"
  el.style.top = "0"
  el.style.pointerEvents = "none"
  el.style.fontFamily = CODE_FONT_FAMILY
  el.style.fontSize = uiFontVar("micro")
  el.style.lineHeight = "1"
  el.style.whiteSpace = "nowrap"
  const ink = OVERLAY_COLORS[theme]
  const status = feature.properties.status
  // The codes follow the event's use: excluded in the danger token (and
  // bold), used (or shown, with no event) in the foreground, the rest muted.
  // The accent is the current event's alone (docs/CHARTS.md section 1.2).
  el.style.color =
    status === "anomaly"
      ? ink.danger
      : status === "mag" || status === "used"
        ? ink.foreground
        : ink.muted
  const weight = codeWeight(status)
  if (weight !== 400) {
    el.style.fontWeight = String(weight)
  }
  el.style.textShadow = `0 0 2px ${ink.background}, 0 0 2px ${ink.background}, 0 1px 1px ${ink.background}`
  const [lng, lat] = feature.geometry.coordinates
  return { code, status, lng, lat, el, transform: "" }
}

/**
 * The station codes beside the dots. Labels whose code, status, place and
 * theme are unchanged keep their node; the layer's children stay in feature
 * order (the stacking).
 */
export class StationCodes extends OverlayLayer<CodeLabel> {
  private theme: MapTheme | null = null

  constructor() {
    super("translate(0,-50%)", CODE_OFFSET_PX)
    this.layer.dataset.stationCodes = ""
  }

  update(map: MaplibreMap, stations: StationCollection, theme: MapTheme) {
    this.attach(map)
    const previous = new Map<string, CodeLabel>()
    if (theme === this.theme) {
      for (const label of this.marks) {
        previous.set(label.code, label)
      }
    }
    const next = stations.features.map((feature) => {
      const { code, status } = feature.properties
      const [lng, lat] = feature.geometry.coordinates
      const label = previous.get(code)
      if (
        label &&
        label.status === status &&
        label.lng === lng &&
        label.lat === lat
      ) {
        previous.delete(code)
        return label
      }
      return codeLabel(feature, theme)
    })
    const keep = new Set(next)
    for (const label of this.marks) {
      if (!keep.has(label)) {
        label.el.remove()
      }
    }
    next.forEach((label, index) => {
      const at = this.layer.children[index]
      if (at !== label.el) {
        this.layer.insertBefore(label.el, at ?? null)
      }
    })
    this.marks = next
    this.theme = theme
    this.place(true)
  }
}
