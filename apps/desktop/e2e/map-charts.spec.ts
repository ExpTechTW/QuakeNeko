import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import type {
  CatalogItem,
  CmtFitView,
  CmtView,
  EventView,
  MockEngine,
  ScaleReading,
  StationIntensity,
  StationScales,
} from "../src/engine/client.ts"
import {
  event,
  LIVE_T0,
  openApp,
  origin,
  pick,
  pushCatalog,
  pushEvent,
  pushStations,
  reference,
  SPOTS,
} from "./helpers-event.ts"
import { showEventDetails } from "./helpers-shell.ts"
import {
  openWave,
  pushEvent as pushWaveEvent,
  running,
} from "./helpers-wave.ts"

/**
 * Pictures of the maps, the CMT card and the progress bar, to look at
 * before a chart change is done (docs/CHARTS.md section 6); there are no
 * pixel assertions. Every external request is answered empty
 * (`blockExternal`), so the basemap shows only its sea colour: the marks,
 * legend, scale bar and captions are what these pictures are for. The
 * intensity readings and the CMT solution are synthetic, handed to the page
 * through the mock engine.
 */

const SHOTS = `${process.env.QN_SHOTS_DIR ?? "test-results"}/map-charts`

const THEMES = ["dark", "light"] as const

const BIG = { width: 1600, height: 1000 }

test.beforeAll(() => {
  mkdirSync(SHOTS, { recursive: true })
})

/** Two frames: a change has been laid out and drawn. */
async function settle(page: Page) {
  await page.evaluate(
    () =>
      new Promise<void>((resolve) => {
        requestAnimationFrame(() => requestAnimationFrame(() => resolve()))
      })
  )
}

async function mapReady(page: Page) {
  await page.locator("[data-left-panel] [data-tab=map]").click()
  await expect(page.locator("[data-map] canvas")).toBeVisible()
  await page.waitForFunction(
    () => window.__QN_MAP?.isStyleLoaded() === true,
    null,
    {
      timeout: 20_000,
    }
  )
}

async function mapIdle(page: Page) {
  await page.waitForFunction(() => {
    const map = window.__QN_MAP
    return map !== undefined && !map.isMoving()
  })
  await page.evaluate(() => document.fonts.ready.then(() => undefined))
  await settle(page)
}

async function renderedCount(page: Page, layer: string): Promise<number> {
  return page.evaluate((id) => {
    const map = window.__QN_MAP
    if (!map?.getLayer(id)) {
      return -1
    }
    return map.queryRenderedFeatures({ layers: [id] }).length
  }, layer)
}

const QUAKES: CatalogItem[] = [
  [24.05, 122.2, 5.2, "East of Yilan, Taiwan"],
  [23.25, 121.62, 4.1, "Chenggong, Taiwan"],
  [22.6, 121.1, 3.2, "Taitung, Taiwan"],
  [24.6, 122.6, 6.4, "Off Yilan, Taiwan"],
].map(([lat, lon, magnitude, place], index) => ({
  id: `quake-${index}`,
  time: LIVE_T0 - 3600 * (index + 1),
  lat: lat as number,
  lon: lon as number,
  depth_km: 12,
  magnitude: magnitude as number,
  mag_type: "mb",
  place: place as string,
}))

/** NACB, HWAB, YULB, SSLB, TWGB: picked, located and in the magnitude (the first three). */
const USED = ["NACB", "HWAB", "YULB", "SSLB", "TWGB"]

function located(extra: Partial<EventView> = {}): EventView {
  const at = (sta: string) => SPOTS.find((s) => s.sta === sta)
  const picks = USED.flatMap((sta, i) => [
    pick(`TW.${sta}..BHZ`, "P", LIVE_T0 + 22 + i),
    pick(`TW.${sta}..BHZ`, "S", LIVE_T0 + 26 + 2 * i),
  ])
  return event({
    picks,
    origin: origin({
      erh_km: 6,
      arrivals: USED.flatMap((sta, i) => {
        const spot = at(sta)
        const km = spot
          ? Math.hypot((spot.lat - 23.952) * 111, (spot.lon - 121.604) * 101.7)
          : 20
        return [
          {
            nslc: `TW.${sta}..BHZ`,
            phase: "P",
            distance_km: km,
            azimuth: 40 * i,
            residual: 0.1,
            weight: 1,
            used: true,
            radius_km: km + 1.5,
          },
          {
            nslc: `TW.${sta}..BHZ`,
            phase: "S",
            distance_km: km,
            azimuth: 40 * i,
            residual: -0.2,
            weight: 1,
            used: true,
            radius_km: km - 2,
          },
        ]
      }),
    }),
    reference: reference({ catalog_id: "quake-0", lat: 24.05, lon: 122.2 }),
    magnitudes: [
      {
        mag_type: "ML",
        value: 5.3,
        uncertainty: 0.2,
        n_used: 3,
        stations: ["TW.NACB", "TW.HWAB", "TW.YULB"],
      },
      {
        mag_type: "Mw*",
        value: 5.1,
        uncertainty: null,
        n_used: 4,
        stations: [],
      },
    ],
    ...extra,
  })
}

for (const theme of THEMES) {
  test(`main map, locate mode with its legend and an event, ${theme}`, async ({
    page,
  }) => {
    await page.emulateMedia({ reducedMotion: "reduce" })
    await openApp(page, { size: BIG, theme, locale: "zh-TW" })
    await pushStations(page)
    await pushCatalog(page, QUAKES)
    await mapReady(page)
    await pushEvent(page, located())
    await expect.poll(() => renderedCount(page, "origin")).toBeGreaterThan(0)
    // The legend starts collapsed; open it for the shots.
    const legend = page.locator("[data-map-legend]")
    await page.locator("[data-map-legend-toggle]").click()
    await expect(legend).toHaveAttribute("data-map-legend-open", "true")
    await page.locator("[data-map-fit=stations]").click()
    await mapIdle(page)
    await page
      .locator("[data-map]")
      .screenshot({ path: `${SHOTS}/${theme}-locate.png` })
    await legend.screenshot({ path: `${SHOTS}/${theme}-locate-legend.png` })
    await page.locator("[data-map-fit=event]").click()
    await mapIdle(page)
    await page
      .locator("[data-map]")
      .screenshot({ path: `${SHOTS}/${theme}-locate-event.png` })
  })
}

function reading(value: number, cls: string, level: number): ScaleReading {
  return { value, class: cls, level }
}

/** CWA 2020 step `cls` (index `level`) and an MMI level that goes with it. */
function scales(cls: string, level: number, value: number): StationScales {
  const roman = ["I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X"]
  const mmi = Math.min(10, Math.max(1, level + 1))
  return {
    cwa: reading(value, cls, level),
    cwa_old: reading(value, String(Math.min(7, level)), Math.min(7, level)),
    jma: reading(value, cls, level),
    lpgm: reading(
      level > 4 ? 30 : 0.5,
      String(Math.min(4, Math.max(0, level - 3))),
      Math.min(4, Math.max(0, level - 3))
    ),
    mmi: reading(mmi, roman[mmi - 1] ?? "I", mmi),
    csis: reading(mmi, roman[mmi - 1] ?? "I", mmi),
    pga_gal: 2 ** level,
    pga_axis_gal: 1.5 * 2 ** level,
    pgv_cm_s: 0.2 * 2 ** level,
  }
}

/** One station per level, across the island: the pale and dark classes included. */
const READINGS: [string, string, number, number][] = [
  ["NACB", "4", 4, 4.2],
  ["HWAB", "5-", 5, 5.1],
  ["YULB", "3", 3, 3.3],
  ["SSLB", "2", 2, 2.4],
  ["TWGB", "1", 1, 1.2],
  ["TPUB", "1", 1, 0.9],
  ["YHNB", "3", 3, 2.8],
  ["CHGB", "2", 2, 1.6],
  ["LYUB", "0", 0, 0.3],
  ["TATO", "1", 1, 1.0],
  ["KMNB", "0", 0, 0.2],
]

function intensityStations(): StationIntensity[] {
  return READINGS.flatMap(([sta, cls, level, value]) => {
    const spot = SPOTS.find((s) => s.sta === sta)
    if (!spot) {
      return []
    }
    return [
      {
        station: `${spot.net}.${spot.sta}`,
        name: spot.name,
        lat: spot.lat,
        lon: spot.lon,
        instrument: `${spot.net}.${spot.sta}..HN`,
        status: "ok" as const,
        start: LIVE_T0,
        end: LIVE_T0 + 120,
        triaxial: true,
        scales: scales(cls, level, value),
      },
    ]
  })
}

for (const theme of THEMES) {
  test(`main map, intensity mode with its legend and marks, ${theme}`, async ({
    page,
  }) => {
    await page.emulateMedia({ reducedMotion: "reduce" })
    await openApp(page, { size: BIG, theme, locale: "zh-TW" })
    await page.evaluate((stations) => {
      const engine = window.__QN_ENGINE as MockEngine
      engine.intensityStations = stations
    }, intensityStations())
    await pushStations(page)
    await mapReady(page)
    await page.locator("[data-map-mode-item=intensity]").click()
    await expect(page.locator("[data-map]")).toHaveAttribute(
      "data-map-mode",
      "intensity"
    )
    await expect
      .poll(() => page.locator("[data-intensity-station]").count(), {
        timeout: 15_000,
      })
      .toBeGreaterThan(0)
    // The legend starts collapsed; open it for the shots.
    await page.locator("[data-map-legend-toggle]").click()
    await expect(page.locator("[data-map-legend]")).toHaveAttribute(
      "data-map-legend-open",
      "true"
    )
    await expect(page.locator("[data-intensity-legend]")).toBeVisible()
    await mapIdle(page)
    await page
      .locator("[data-map]")
      .screenshot({ path: `${SHOTS}/${theme}-intensity.png` })
    await page
      .locator("[data-map-legend]")
      .screenshot({ path: `${SHOTS}/${theme}-intensity-legend.png` })
    await page
      .locator("[data-intensity-caption]")
      .screenshot({ path: `${SHOTS}/${theme}-intensity-caption.png` })
    // The station tip prints the PGA its scale reads: the 2020 vector, or
    // the largest single axis on the pre-2020 scale.
    const tip = page.locator("[data-map-tip=intensity]")
    // The map hit-tests the marks itself; they take no pointer events.
    const hoverNacb = async () => {
      const mark = page.locator('[data-intensity-station="TW.NACB"]')
      const box = await mark.boundingBox()
      if (!box) {
        throw new Error("no mark for TW.NACB")
      }
      await page.mouse.move(0, 0)
      await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2)
    }
    await hoverNacb()
    await expect(tip).toContainText("PGA 16.00 gal")
    await expect(tip).not.toContainText("單軸")
    await page.locator("[data-map-scale]").selectOption("cwa_old")
    await mapIdle(page)
    await hoverNacb()
    await expect(tip).toContainText("單軸 PGA 24.00 gal")
    // MMI: the pale levels, which take the ring on the light basemap.
    await page.locator("[data-map-scale]").selectOption("mmi")
    await expect(page.locator("[data-intensity-legend]")).toHaveAttribute(
      "data-intensity-legend",
      "mmi"
    )
    await mapIdle(page)
    await page
      .locator("[data-map]")
      .screenshot({ path: `${SHOTS}/${theme}-intensity-mmi.png` })
  })
}

/** A Gaussian-windowed sine, `n` samples. */
function packet(
  n: number,
  centre: number,
  width: number,
  period: number,
  amp: number,
  phase = 0
): number[] {
  return Array.from({ length: n }, (_, i) => {
    const t = i - centre
    return (
      amp *
      Math.exp(-(t * t) / (2 * width * width)) *
      Math.sin((2 * Math.PI * i) / period + phase)
    )
  })
}

/** `xs` with a little deterministic noise and a misfit. */
function observed(xs: number[], seed: number, misfit: number): number[] {
  let state = seed
  const peak = Math.max(...xs.map(Math.abs))
  return xs.map((x, i) => {
    state = (state * 1103515245 + 12345) % 2147483648
    const noise = (state / 2147483648 - 0.5) * 0.12 * peak
    return x * (1 + misfit * Math.sin(i / 9)) + noise
  })
}

function fit(
  sta: string,
  dist: number,
  az: number,
  shift: number,
  cc: [number | null, number | null, number | null],
  misfit: number
): CmtFitView {
  const n = 150
  const syn = [0, 1, 2].map((c) =>
    packet(
      n,
      50 + 6 * c,
      14,
      24 + 3 * c,
      (c === 2 ? 1 : 0.6) * (1 + az / 360),
      c
    )
  )
  return {
    station: `TW.${sta}`,
    loc: "",
    dist_km: dist,
    az_deg: az,
    shift_s: shift,
    window_from_s: -15,
    window_len_s: 150,
    cc,
    obs: [
      observed(syn[0]!, 7 + az, misfit),
      cc[1] === null ? null : observed(syn[1]!, 11 + az, misfit),
      observed(syn[2]!, 13 + az, misfit),
    ],
    syn: [syn[0]!, cc[1] === null ? null : syn[1]!, syn[2]!],
  }
}

/** A thrust (30° / 45° / 90°) and its auxiliary plane, with four stations' fits. */
const CMT: CmtView = {
  lat: 23.95,
  lon: 121.6,
  depth_km: 15,
  shift_s: 1.2,
  mt: [-0.25e16, -0.75e16, 1e16, 0.433e16, 0, 0],
  m0: 1e16,
  mw: 4.6,
  dc: 0.92,
  plane1: { strike: 30, dip: 45, rake: 90 },
  plane2: { strike: 210, dip: 45, rake: 90 },
  vr: 0.71,
  n_sta: 4,
  n_comp: 11,
  gap_deg: 118,
  band_lo: 0.02,
  band_hi: 0.05,
  quality: "B",
  fits: [
    fit("NACB", 24.6, 352, 0.4, [0.91, 0.88, 0.94], 0.05),
    fit("YULB", 64.2, 205, -1.1, [0.72, null, 0.81], 0.15),
    fit("SSLB", 69.8, 263, 2.3, [0.48, 0.55, 0.62], 0.35),
    fit("TWGB", 132.5, 196, 0, [0.21, 0.35, 0.44], 0.6),
  ],
}

for (const theme of THEMES) {
  test(`CMT focal mechanism and waveform fits, ${theme}`, async ({ page }) => {
    await page.emulateMedia({ reducedMotion: "reduce" })
    await openApp(page, { size: BIG, theme, locale: "zh-TW" })
    await pushStations(page)
    await pushEvent(page, located({ cmt: CMT }))
    await showEventDetails(page)
    const focal = page.locator("[data-focal-mechanism-card]").first()
    const fits = page.locator("[data-waveform-fit-card]").first()
    await expect(focal.locator("[data-cmt-beachball]")).toBeVisible()
    await expect(focal.locator("[data-cmt-axis]")).toHaveCount(2)
    await expect(fits.locator("[data-cmt-fit-station]")).toHaveCount(4)
    await page.evaluate(() => document.fonts.ready.then(() => undefined))
    await settle(page)
    await focal.screenshot({ path: `${SHOTS}/${theme}-cmt-focal.png` })
    await fits.screenshot({ path: `${SHOTS}/${theme}-cmt-fits.png` })
  })
}

for (const theme of THEMES) {
  test(`job progress bar, counted and with an unknown total, ${theme}`, async ({
    page,
  }) => {
    await page.emulateMedia({ reducedMotion: "reduce" })
    await openWave(page, { theme })
    const bar = page.locator("[data-job-bar]")
    await pushWaveEvent(page, running("picking", 3, 8))
    await expect(page.locator("[data-job-fraction]")).toBeVisible()
    await expect
      .poll(() => bar.evaluate((el) => el.getBoundingClientRect().height))
      .toBeGreaterThan(20)
    await settle(page)
    await bar.screenshot({ path: `${SHOTS}/${theme}-progress-counted.png` })
    await pushWaveEvent(page, running("model", 0, 0))
    await expect(page.locator("[data-job-indeterminate]")).toBeVisible()
    await settle(page)
    await bar.screenshot({ path: `${SHOTS}/${theme}-progress-unknown.png` })
  })
}
