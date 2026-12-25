import { createElement } from "react"
import { renderToStaticMarkup } from "react-dom/server"
import { expect, it } from "vitest"

import type {
  IntensityMapView,
  IntensityScaleId,
  ScaleReading,
  StationIntensity,
  StationScales,
} from "@/engine/client.ts"
import { MockEngine } from "@/engine/client.ts"
import { translate } from "@/i18n/index.ts"
import {
  BELOW_SCALE_STYLE,
  cwaOldStyle,
  intensityStepStyle,
  lpgmClassStyle,
  romanLevelStyle,
} from "@/lib/intensityScale.ts"
import { LocaleContext } from "@/state/contexts.ts"
import { IntensityLegend } from "./IntensityLegend.tsx"
import {
  badgeLabel,
  INTENSITY_SCALES,
  intensityFrame,
  intensityMark,
  intensityPoints,
  legendSteps,
  LIVE_REFRESH_S,
  measuredWindow,
  overlaysForMode,
  SCALE_LABEL_KEYS,
  SCHEDULE_START,
  scheduleRequest,
  SETTLE_S,
  scaleReading,
  type MapOverlays,
} from "./intensity.ts"
import {
  catalogCollection,
  eventCollection,
  stationCollection,
  workspaceCollection,
} from "./overlay.ts"

function reading(value: number, cls: string, level: number): ScaleReading {
  return { value, class: cls, level }
}

const QUIET: StationScales = {
  cwa: reading(0, "0", 0),
  cwa_old: reading(0, "0", 0),
  jma: reading(0, "0", 0),
  lpgm: reading(0, "0", 0),
  mmi: reading(0.4, "I", 1),
  csis: reading(0.2, "I", 1),
  pga_gal: 0,
  pga_axis_gal: 0,
  pgv_cm_s: 0,
}

function station(
  code: string,
  scales: StationScales | null,
  status: StationIntensity["status"] = "ok"
): StationIntensity {
  return {
    station: code,
    name: code,
    lat: 24,
    lon: 121,
    instrument: `${code}..HN`,
    status,
    start: 0,
    end: 60,
    triaxial: true,
    scales,
  }
}

it("draws a ball for a felt CWA or JMA step, with TREM's sign labels", () => {
  for (const scale of ["cwa", "jma"] as const) {
    expect(intensityMark(reading(4.3, "4", 4), scale)).toEqual({
      kind: "ball",
      label: "4",
      style: intensityStepStyle("4"),
      rank: 4,
    })
    expect(intensityMark(reading(5.2, "5-", 5), scale)).toMatchObject({
      kind: "ball",
      label: "5⁻",
      rank: 5,
    })
    expect(intensityMark(reading(6.4, "6+", 8), scale)).toMatchObject({
      kind: "ball",
      label: "6⁺",
      style: intensityStepStyle("6+"),
      rank: 8,
    })
  }
})

it("draws a grey dot for a CWA or JMA reading above 0 but under step 1", () => {
  for (const scale of ["cwa", "jma"] as const) {
    expect(intensityMark(reading(0.3, "0", 0), scale)).toEqual({
      kind: "dot",
      style: BELOW_SCALE_STYLE,
      rank: -1,
    })
    // Nothing measured at all: no mark.
    expect(intensityMark(reading(0, "0", 0), scale)).toBeNull()
    expect(intensityMark(reading(-0.5, "0", 0), scale)).toBeNull()
    // A label the scale does not have: no mark.
    expect(intensityMark(reading(3, "5弱", 5), scale)).toBeNull()
  }
})

it("draws a ball for each CWA pre-2020 class 1–7, in the mapped TREM colours", () => {
  const classes = [1, 2, 3, 4, 5, 6, 7]
  expect(
    classes.map((cls) =>
      intensityMark(reading(cls - 0.2, String(cls), cls), "cwa_old")
    )
  ).toEqual(
    classes.map((cls) => ({
      kind: "ball",
      label: String(cls),
      style: cwaOldStyle(cls),
      rank: cls,
    }))
  )
  // 5 and 6 are coloured as the new scale's 5- and 6-; no sign on the badge.
  expect(intensityMark(reading(4.9, "5", 5), "cwa_old")).toMatchObject({
    label: "5",
    style: intensityStepStyle("5-"),
  })
  expect(intensityMark(reading(5.5, "6", 6), "cwa_old")).toMatchObject({
    label: "6",
    style: intensityStepStyle("6-"),
  })
  expect(intensityMark(reading(6.9, "7", 7), "cwa_old")?.style).toEqual(
    intensityStepStyle("7")
  )
})

it("dots a CWA pre-2020 class 0 above 0 and hides what was not measured", () => {
  expect(intensityMark(reading(0.3, "0", 0), "cwa_old")).toEqual({
    kind: "dot",
    style: BELOW_SCALE_STYLE,
    rank: -1,
  })
  expect(intensityMark(reading(0, "0", 0), "cwa_old")).toBeNull()
  expect(intensityMark(reading(Number.NaN, "3", 3), "cwa_old")).toBeNull()
  expect(intensityMark(null, "cwa_old")).toBeNull()
  // A label the old scale does not have: no mark.
  expect(intensityMark(reading(5.2, "5-", 5), "cwa_old")).toBeNull()
  expect(intensityMark(reading(7.2, "8", 8), "cwa_old")).toBeNull()
  expect(
    scaleReading(station("TW.NONE", null, "no_response"), "cwa_old")
  ).toBeNull()
  const view: IntensityMapView = {
    id: 1,
    t0: 0,
    t1: 60,
    total: 4,
    measured: 3,
    cached: false,
    stations: [
      station("TW.SIX", { ...QUIET, cwa_old: reading(5.6, "6", 6) }),
      station("TW.DOT", { ...QUIET, cwa_old: reading(0.2, "0", 0) }),
      station("TW.ZERO", QUIET),
      station("TW.SHORT", null, "too_short"),
    ],
  }
  expect(
    intensityPoints(view, "cwa_old").map((point) => [
      point.code,
      point.mark.kind,
    ])
  ).toEqual([
    ["TW.DOT", "dot"],
    ["TW.SIX", "ball"],
  ])
})

it("marks long-period classes 1–4 and dots class 0 with Sva above 0", () => {
  expect(intensityMark(reading(18, "2", 2), "lpgm")).toEqual({
    kind: "ball",
    label: "2",
    style: lpgmClassStyle(2),
    rank: 2,
  })
  expect(intensityMark(reading(150, "4", 4), "lpgm")).toMatchObject({
    label: "4",
    rank: 4,
  })
  expect(intensityMark(reading(0.8, "0", 0), "lpgm")?.kind).toBe("dot")
  expect(intensityMark(reading(0, "0", 0), "lpgm")).toBeNull()
})

it("dots MMI and CSIS level I and draws a ball from II up", () => {
  for (const scale of ["mmi", "csis"] as const) {
    expect(intensityMark(reading(1.2, "I", 1), scale)?.kind).toBe("dot")
    expect(intensityMark(reading(5.4, "V", 5), scale)).toEqual({
      kind: "ball",
      label: "V",
      style: romanLevelStyle(5),
      rank: 5,
    })
    expect(intensityMark(reading(0, "", 0), scale)).toBeNull()
  }
})

it("gives no mark to a non-finite reading or a station not read", () => {
  expect(intensityMark(null, "cwa")).toBeNull()
  expect(intensityMark(reading(Number.NaN, "4", 4), "cwa")).toBeNull()
  expect(scaleReading(station("TW.NONE", null, "no_response"), "cwa")).toBe(
    null
  )
  expect(scaleReading(station("TW.NOCSIS", QUIET), "csis")).toEqual(QUIET.csis)
  expect(
    scaleReading(station("TW.NOCSIS", { ...QUIET, csis: null }), "csis")
  ).toBeNull()
})

it("keeps the marked stations, lowest level first so the highest draws on top", () => {
  const view: IntensityMapView = {
    id: 1,
    t0: 0,
    t1: 60,
    total: 5,
    measured: 4,
    cached: false,
    stations: [
      station("TW.HIGH", {
        ...QUIET,
        cwa: reading(5.6, "5+", 6),
      }),
      station("TW.DOT", { ...QUIET, cwa: reading(0.2, "0", 0) }),
      station("TW.ZERO", QUIET),
      station("TW.LOW", { ...QUIET, cwa: reading(2.1, "2", 2) }),
      station("TW.SHORT", null, "too_short"),
    ],
  }
  const points = intensityPoints(view, "cwa")
  expect(points.map((point) => point.code)).toEqual([
    "TW.DOT",
    "TW.LOW",
    "TW.HIGH",
  ])
  expect(points[2]).toMatchObject({ lng: 121, lat: 24 })
  // Every quiet station is level I on MMI: a dot each, none hidden.
  expect(intensityPoints(view, "mmi").map((point) => point.mark.kind)).toEqual([
    "dot",
    "dot",
    "dot",
    "dot",
  ])
  expect(intensityPoints(null, "cwa")).toEqual([])
})

it("turns 5- 5+ 6- 6+ into TREM's superscript signs only", () => {
  expect(["5-", "5+", "6-", "6+", "4", "7", "II"].map(badgeLabel)).toEqual([
    "5⁻",
    "5⁺",
    "6⁻",
    "6⁺",
    "4",
    "7",
    "II",
  ])
})

it("lists each scale's felt steps for the legend, without level 0 or I", () => {
  const labels = (scale: IntensityScaleId) =>
    legendSteps(scale).map((step) => step.label)
  expect(labels("cwa")).toEqual([
    "1",
    "2",
    "3",
    "4",
    "5⁻",
    "5⁺",
    "6⁻",
    "6⁺",
    "7",
  ])
  expect(labels("jma")).toEqual(labels("cwa"))
  expect(labels("cwa_old")).toEqual(["1", "2", "3", "4", "5", "6", "7"])
  expect(legendSteps("cwa_old").map((step) => step.style)).toEqual(
    ["1", "2", "3", "4", "5-", "6-", "7"].map((step) =>
      intensityStepStyle(step)
    )
  )
  expect(labels("lpgm")).toEqual(["1", "2", "3", "4"])
  expect(labels("mmi")).toEqual([
    "II",
    "III",
    "IV",
    "V",
    "VI",
    "VII",
    "VIII",
    "IX",
    "X",
  ])
  expect(labels("csis")).toEqual([...labels("mmi"), "XI", "XII"])
  // The legend's colours are the marks' colours.
  expect(legendSteps("cwa")[3]?.style).toEqual(intensityStepStyle("4"))
  expect(legendSteps("lpgm")[0]?.style).toEqual(lpgmClassStyle(1))
  expect(legendSteps("csis")[10]?.style).toEqual(romanLevelStyle(12))
  expect(INTENSITY_SCALES.map((scale) => SCALE_LABEL_KEYS[scale])).toEqual([
    "map.scale_cwa",
    "map.scale_cwa_old",
    "map.scale_jma",
    "map.scale_lpgm",
    "map.scale_mmi",
    "map.scale_csis",
  ])
})

it("draws the CWA pre-2020 legend: classes 7 down to 1, then the grey dot", () => {
  const t = (key: string) => translate("zh-TW", key)
  const html = renderToStaticMarkup(
    createElement(
      LocaleContext.Provider,
      { value: { locale: "zh-TW", setLocale: () => {}, t } },
      createElement(IntensityLegend, { scale: "cwa_old", theme: "dark" })
    )
  )
  expect(html).toContain('data-intensity-legend="cwa_old"')
  expect(html).toContain(t("map.scale_cwa_old"))
  expect(
    [...html.matchAll(/data-intensity-legend-step="([^"]+)"/g)].map((m) => m[1])
  ).toEqual(["1", "2", "3", "4", "5", "6", "7"])
  for (const cls of [1, 2, 3, 4, 5, 6, 7]) {
    expect(html).toContain(`background-color:${cwaOldStyle(cls).bg}`)
  }
  expect(html).toContain(`background-color:${BELOW_SCALE_STYLE.bg}`)
  expect(html).toContain("未達 1")
})

it("rings a legend swatch whose colour is below 3:1 on the legend's panel", () => {
  const t = (key: string) => translate("en", key)
  const ringed = (scale: "cwa" | "mmi", theme: "dark" | "light") => {
    const html = renderToStaticMarkup(
      createElement(
        LocaleContext.Provider,
        { value: { locale: "en", setLocale: () => {}, t } },
        createElement(IntensityLegend, { scale, theme })
      )
    )
    return html
      .split("<li")
      .slice(1)
      .flatMap((item) => {
        const step = /data-intensity-legend-step="([^"]+)"/.exec(item)?.[1]
        return step && item.includes("data-scale-ring") ? [step] : []
      })
  }
  // CWA 1 (#003264) all but vanishes on the dark panel; 4 (#ffc800) does not.
  expect(ringed("cwa", "dark")).toContain("1")
  expect(ringed("cwa", "dark")).not.toContain("4")
  // The pale MMI levels need it on the light panel, not on the dark one.
  expect(ringed("mmi", "light")).toContain("II")
  expect(ringed("mmi", "dark")).not.toContain("II")
})

function locateOverlays(): MapOverlays {
  const nacb = {
    id: { net: "TW", sta: "NACB" },
    name: "Nanao",
    lat: 24.17,
    lon: 121.6,
    channels: [{ loc: "", cha: "HHZ" }],
  }
  return {
    stations: stationCollection([nacb], new Set(["TW.NACB"])),
    catalog: catalogCollection(
      [
        {
          id: "q1",
          time: 0,
          lat: 23.5,
          lon: 121.2,
          depth_km: 10,
          magnitude: 4.1,
          mag_type: "ML",
          place: "Hualien",
        },
      ],
      null
    ),
    origin: eventCollection({
      origin: { lat: 23.9, lon: 121.5, depth_km: 12, erh_km: 3 },
      reference: null,
    } as Parameters<typeof eventCollection>[0]),
    circles: {
      type: "FeatureCollection",
      features: [
        {
          type: "Feature",
          geometry: { type: "Polygon", coordinates: [] },
          properties: { kind: "erh" },
        },
      ],
    } as unknown as MapOverlays["circles"],
    auto: {
      type: "FeatureCollection",
      features: [{ type: "Feature" }],
    } as unknown as MapOverlays["auto"],
    workspace: workspaceCollection([], null),
  }
}

/** The sources 震度 empties: every overlay but the selected event's epicentre. */
const LOCATE_ONLY_SOURCES = [
  "stations",
  "catalog",
  "circles",
  "auto",
  "workspace",
] as const

it("震度 empties every locate-only source and keeps only the epicentre", () => {
  const all = locateOverlays()
  expect(all.stations.features).toHaveLength(1)
  expect(all.catalog.features).toHaveLength(1)
  expect(all.origin.features.map((f) => f.properties.kind)).toEqual([
    "erh",
    "origin",
  ])
  const clean = overlaysForMode("intensity", all)
  for (const id of LOCATE_ONLY_SOURCES) {
    expect(clean[id].features, id).toEqual([])
  }
  expect(clean.origin.features.map((f) => f.properties.kind)).toEqual([
    "origin",
  ])
  // The input is left as it was, for the switch back.
  expect(all.origin.features).toHaveLength(2)
  expect(all.stations.features).toHaveLength(1)
})

it("switching back to 定位 draws the very same collections", () => {
  const all = locateOverlays()
  overlaysForMode("intensity", all)
  const back = overlaysForMode("locate", all)
  expect(back).toBe(all)
  for (const id of [...LOCATE_ONLY_SOURCES, "origin"] as const) {
    expect(back[id]).toBe(all[id])
  }
  // An epicentre without an error circle is passed through unchanged.
  const noErh = {
    ...all,
    origin: eventCollection({
      origin: { lat: 23.9, lon: 121.5, depth_km: 12, erh_km: 0 },
      reference: null,
    } as Parameters<typeof eventCollection>[0]),
  }
  expect(overlaysForMode("intensity", noErh).origin).toBe(noErh.origin)
})

it("measures the window the waveform panel shows", () => {
  expect(measuredWindow({ kind: "fixed", t0: 100, t1: 160 }, 999)).toEqual({
    t0: 100,
    t1: 160,
    live: false,
  })
  expect(measuredWindow({ kind: "fixed", t0: 100, t1: 100 }, 999)).toBeNull()
  expect(measuredWindow({ kind: "live", span_s: 300 }, 1000)).toEqual({
    t0: 700,
    t1: 1000,
    live: true,
  })
  expect(measuredWindow({ kind: "live", span_s: 300 }, Number.NaN)).toBeNull()
})

it("reads a live window at most every 5 s and never over a running reading", () => {
  const live = (t1: number) => ({ t0: t1 - 60, t1, live: true })
  let step = scheduleRequest(SCHEDULE_START, live(100), 0)
  expect(step.ask).toBe(true)
  // Still running: never stacks another request.
  step = scheduleRequest(step.state, live(110), 10_000)
  expect(step.ask).toBe(false)
  const done = { ...step.state, pending: false }
  expect(scheduleRequest(done, live(101), 1_000).ask).toBe(false)
  const later = scheduleRequest(done, live(105), LIVE_REFRESH_S * 1000)
  expect(later.ask).toBe(true)
  expect(later.state.asked).toEqual({ t0: 45, t1: 105 })
})

it("reads a fixed window once it settles, and again every 5 s", () => {
  const fixed = { t0: 100, t1: 160, live: false }
  let step = scheduleRequest(SCHEDULE_START, fixed, 0)
  expect(step.ask).toBe(false)
  step = scheduleRequest(step.state, fixed, SETTLE_S * 1000 - 1)
  expect(step.ask).toBe(false)
  step = scheduleRequest(step.state, fixed, SETTLE_S * 1000)
  expect(step.ask).toBe(true)
  const asked = step.state.askedAt
  // A newer window replaces the running reading once it settles.
  const moved = { t0: 200, t1: 260, live: false }
  step = scheduleRequest(step.state, moved, asked + 50)
  expect(step.ask).toBe(false)
  step = scheduleRequest(step.state, moved, asked + 50 + SETTLE_S * 1000)
  expect(step.ask).toBe(true)
  const settled = { ...step.state, pending: false }
  expect(scheduleRequest(settled, moved, settled.askedAt + 100).ask).toBe(false)
  expect(
    scheduleRequest(settled, moved, settled.askedAt + LIVE_REFRESH_S * 1000).ask
  ).toBe(true)
  expect(scheduleRequest(settled, null, 0).ask).toBe(false)
})

it("the mock engine answers a reading with the stations it was given", async () => {
  const engine = new MockEngine()
  engine.intensityStations = [
    station("TW.A", { ...QUIET, cwa: reading(3.1, "3", 3) }),
    station("TW.B", null, "no_response"),
  ]
  const view = await engine.intensityMap(10, 70)
  expect(engine.intensityRequests).toEqual([{ t0: 10, t1: 70 }])
  expect(view).toMatchObject({ t0: 10, t1: 70, total: 2, measured: 1 })
  expect(intensityPoints(view, "cwa").map((point) => point.code)).toEqual([
    "TW.A",
  ])
})

it("frames the measured stations once per station set", () => {
  const at = (code: string, lat: number, lon: number, ok = true) => ({
    ...station(code, QUIET, ok ? "ok" : "no_response"),
    lat,
    lon,
  })
  const view = (stations: StationIntensity[]): IntensityMapView => ({
    id: 1,
    t0: 0,
    t1: 60,
    total: stations.length,
    measured: stations.length,
    cached: false,
    stations,
  })
  expect(intensityFrame(null)).toBeNull()
  expect(intensityFrame(view([at("JP.B", 43, 145, false)]))).toBeNull()
  const frame = intensityFrame(
    view([
      at("JP.B", 43.4, 145.1),
      at("JP.A", 42.8, 141.6),
      at("JP.C", 44, 147, false),
    ])
  )
  expect(frame).toEqual({
    key: "JP.A,JP.B",
    bounds: [
      [141.6, 42.8],
      [145.1, 43.4],
    ],
  })
  // The same stations in another order give the same key: no refit.
  expect(
    intensityFrame(view([at("JP.A", 42.8, 141.6), at("JP.B", 43.4, 145.1)]))
      ?.key
  ).toBe(frame?.key)
})
