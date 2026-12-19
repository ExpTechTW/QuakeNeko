import { createElement } from "react"
import { renderToStaticMarkup } from "react-dom/server"
import { expect, it } from "vitest"

import { translate } from "@/i18n/index.ts"
import { LocaleContext } from "@/state/contexts.ts"
import { MapLegend } from "./MapLegend.tsx"
import { catalogRadius, MAGNITUDE_KEY } from "./overlay.ts"
import { MARKS } from "./style.ts"

function legend(props: { live: boolean; catalog: boolean; circles: boolean }) {
  const t = (key: string) => translate("en", key)
  return renderToStaticMarkup(
    createElement(
      LocaleContext.Provider,
      { value: { locale: "en", setLocale: () => {}, t } },
      createElement(MapLegend, props)
    )
  )
}

function entries(html: string): string[] {
  return [...html.matchAll(/data-map-legend-entry="([^"]+)"/g)].map(
    (m) => m[1] ?? ""
  )
}

it("keys the live map's events, stations and the magnitude sizes", () => {
  const html = legend({ live: true, catalog: true, circles: true })
  expect(entries(html)).toEqual([
    "origin",
    "erh",
    "reference",
    "source",
    "auto",
    "auto-newest",
    "catalog",
    "circle-p",
    "circle-s",
    "station-shown",
    "station-hidden",
    "station-located",
    "station-mag",
  ])
  expect(
    [...html.matchAll(/data-map-legend-health="([^"]+)"/g)].map((m) => m[1])
  ).toEqual(["ok", "warn", "danger", "none"])
  // The size key: catalogue circles at M3, M5, M7, as large as on the map.
  expect(
    [...html.matchAll(/data-map-legend-magnitude="([^"]+)"/g)].map((m) => m[1])
  ).toEqual(MAGNITUDE_KEY.map(String))
  for (const magnitude of MAGNITUDE_KEY) {
    expect(html).toContain(`r="${catalogRadius(magnitude)}"`)
  }
  expect(html).toContain(">M3<")
  expect(html).toContain(translate("en", "map.legend_size"))
})

it("leaves out what the window or a toggle does not draw", () => {
  const html = legend({ live: false, catalog: false, circles: false })
  expect(entries(html)).toEqual([
    "origin",
    "erh",
    "reference",
    "workspace-current",
    "workspace",
    "station-shown",
    "station-hidden",
    "station-located",
    "station-mag",
  ])
})

it("draws each swatch in the layer's tokens, the accent only for the current event", () => {
  const html = legend({ live: true, catalog: true, circles: true })
  const swatch = (entry: string) =>
    html.split(`data-map-legend-entry="${entry}"`)[1]?.split("</li>")[0] ?? ""
  expect(swatch("origin")).toContain('fill="var(--accent)"')
  expect(swatch("erh")).toContain('stroke="var(--accent)"')
  expect(swatch("catalog")).not.toContain("var(--accent)")
  expect(swatch("auto")).not.toContain("var(--accent)")
  expect(swatch("auto-newest")).not.toContain("var(--accent)")
  expect(swatch("station-located")).not.toContain("var(--accent)")
  expect(swatch("station-mag")).not.toContain("var(--accent)")
  expect(swatch("circle-p")).toContain('stroke="var(--phase-p)"')
  expect(swatch("circle-s")).toContain(
    `stroke-dasharray="${MARKS.arrival.dash.join(" ")}"`
  )
  // The MapLibre stroke sits outside the radius: the SVG ring is half a
  // stroke larger.
  expect(swatch("station-located")).toContain(
    `r="${MARKS.locatedRing.radius + MARKS.locatedRing.ring / 2}"`
  )
})
