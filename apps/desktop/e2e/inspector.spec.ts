import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import { assertLayout } from "./overlap.ts"

const shots = `${process.env.QN_SHOTS_DIR ?? "test-results/shots"}/shots-redesign3`

const EPOCH = 1_794_145_828.031

function analyze(extra: Record<string, unknown> = {}) {
  return {
    mode: "analyze",
    window: { t0: EPOCH - 30, t1: EPOCH + 90 },
    channels: [],
    picks: [
      {
        nslc: "IU.TATO.00.BHZ",
        phase: "P",
        time: EPOCH,
        uncertainty: null,
        weight: 1,
        polarity: "up",
        source: "manual",
      },
      {
        nslc: "TW.NACB..BHZ",
        phase: "S",
        time: EPOCH + 12.5,
        uncertainty: null,
        weight: 1,
        polarity: "down",
        source: "manual",
      },
    ],
    origin: null,
    magnitudes: [],
    start: null,
    prerequisites: {
      locate: { key: "event.need_picks", args: { picks: "1", stations: "2" } },
      autopick: null,
      magnitudes: { key: "event.locate_first", args: {} },
    },
    pending: null,
    message: null,
    rejected: null,
    associated: null,
    tables: {
      requested: 0,
      ready: 0,
      pending: 0,
      building: 0,
      failed: 0,
    },
    fallback_1d: false,
    ...extra,
  }
}

async function openApp(
  page: Page,
  theme = "dark",
  size: { width: number; height: number } = { width: 1280, height: 800 }
) {
  await page.setViewportSize(size)
  await page.goto(
    `/harness.html?theme=${theme}&locale=en&frame=live&fixed=1&readback=1`
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
}

async function show(page: Page, event: Record<string, unknown>) {
  await page.evaluate((next) => {
    window.__QN_ENGINE?.pushEvent({ type: "event", event: next })
  }, event)
  await expect(page.locator("[data-inspector]")).toBeVisible()
}

test("the pick step says how to place a pick", async ({ page }) => {
  await openApp(page)
  await show(page, analyze({ picks: [] }))
  await expect(page.locator("[data-step=pick]")).toHaveAttribute(
    "data-step-open",
    "true"
  )
  await expect(page.locator("[data-pick-help]")).toHaveText(
    "Choose P or S in the toolbar and click a trace, or hover a trace and press P or S. Drag a marker to adjust it."
  )
  await expect(page.locator("[data-step-header=pick]")).toContainText("1 Pick")
})

test("a disabled locate and magnitude show why, until they can run", async ({
  page,
}) => {
  await openApp(page)
  await show(page, analyze())
  const locate = page.getByRole("button", { name: "Locate", exact: true })
  const magnitude = page.getByRole("button", {
    name: "Compute magnitude",
    exact: true,
  })
  const locateReason =
    "Locating needs at least 4 picks on 3 stations (now 1 picks on 2)"
  const magnitudeReason = "Locate the event first"
  await expect(locate).toBeDisabled()
  await expect(page.locator("[data-step=magnitude] [data-blocked-reason]")).toHaveCount(0)
  await expect(locate).toHaveAttribute("title", locateReason)
  await expect(page.locator("[data-blocked-reason]")).toHaveText(locateReason)
  await expect(locateReasonLine(page, locateReason)).toBeVisible()

  await page.locator("[data-step-header=magnitude]").click()
  await expect(magnitude).toBeDisabled()
  await expect(magnitude).toHaveAttribute("title", magnitudeReason)
  await expect(page.locator("[data-blocked-reason]")).toHaveText(magnitudeReason)
  await expect(locateReasonLine(page, magnitudeReason)).toBeVisible()

  await show(page, analyze({
    prerequisites: { locate: null, autopick: null, magnitudes: null },
  }))
  await expect(magnitude).toBeEnabled()
  await page.locator("[data-step-header=locate]").click()
  await expect(locate).toBeEnabled()
  await expect(page.locator("[data-blocked-reason]")).toHaveCount(0)
})

function locateReasonLine(page: Page, text: string) {
  return page.locator("[data-blocked-reason]", { hasText: text })
}

test("origin time follows the time zone", async ({ page }) => {
  await openApp(page)
  await show(
    page,
    analyze({
      origin: {
        time: EPOCH,
        lat: 22.8882,
        lon: 121.3958,
        depth_km: 13.31,
        rms: 0.006,
        erh_km: null,
        erz_km: 1.25,
        gap_deg: 180,
        dmin_km: 12.4,
        quality: "C",
        quality_fit: "B",
        quality_geometry: "C",
        n_stations: 5,
        n_p: 6,
        n_s: 2,
        velocity_model: "taiwan_h14_1d",
        unreliable: false,
        arrivals: [],
      },
      prerequisites: { locate: null, autopick: null, magnitudes: null },
    })
  )
  await expect(page.locator("[data-origin]")).toContainText(
    "2026-11-08 21:50:28.031 UTC+8"
  )
  await page.getByRole("button", { name: "Settings", exact: true }).click()
  await page.getByRole("button", { name: "UTC", exact: true }).click()
  await expect(page.locator("[data-origin]")).toContainText(
    "2026-11-08 13:50:28.031 UTC"
  )
  await expect(page.locator("[data-origin]")).not.toContainText("UTC+8")
  await page.getByRole("button", { name: "UTC+8 (Taipei)" }).click()
  await expect(page.locator("[data-origin]")).toContainText(
    "2026-11-08 21:50:28.031 UTC+8"
  )
})

test("dots follow picks, the origin, magnitudes, and the running job", async ({
  page,
}) => {
  await openApp(page)
  await show(page, analyze({ picks: [] }))
  await expect(page.locator("[data-step=pick]")).toHaveAttribute("data-step-open", "true")
  await expect(page.locator("[data-step=locate]")).toHaveAttribute(
    "data-step-open",
    "false"
  )
  await expect(page.locator("[data-step=magnitude]")).toHaveAttribute(
    "data-step-open",
    "false"
  )
  await expectDot(page, "pick", "empty")
  await expectDot(page, "locate", "empty")
  await expectDot(page, "magnitude", "empty")

  await show(page, analyze())
  await expectDot(page, "pick", "done")
  await expect(page.locator("[data-step=locate]")).toHaveAttribute("data-step-open", "true")
  await expectDot(page, "locate", "empty")

  await show(page, analyze({ origin: sampleOrigin() }))
  await expectDot(page, "locate", "done")
  await expect(page.locator("[data-step=magnitude]")).toHaveAttribute(
    "data-step-open",
    "true"
  )

  await show(page, analyze({ origin: sampleOrigin(), magnitudes: [sampleMagnitude(4.9)] }))
  await expectDot(page, "magnitude", "done")
  await expect(page.locator("[data-step-open=true]")).toHaveCount(0)

  await show(page, analyze({ pending: "loading" }))
  await expectDot(page, "pick", "run")
  await expect(page.locator("[data-step=pick]")).toHaveAttribute("data-step-open", "true")
  await show(page, analyze({ pending: "picking" }))
  await expectDot(page, "pick", "run")
  await show(page, analyze({ pending: "locating" }))
  await expectDot(page, "locate", "run")
  await expect(page.locator("[data-step=locate]")).toHaveAttribute("data-step-open", "true")
  await show(page, analyze({ pending: "magnitudes" }))
  await expectDot(page, "magnitude", "run")
  await expect(page.locator("[data-step=magnitude]")).toHaveAttribute(
    "data-step-open",
    "true"
  )
})

test("collapsed steps show the result lines", async ({ page }) => {
  await openApp(page)
  await show(page, analyze({ picks: [] }))
  await expect(page.locator("[data-step=pick] [data-step-result]")).toHaveCount(0)
  await expect(page.locator("[data-step=locate] [data-step-result]")).toHaveText(
    "\u2014 N \u2014 E \u00b7 \u2014 km deep"
  )
  await expect(page.locator("[data-step=magnitude] [data-step-result]")).toHaveText(
    "\u2014"
  )

  await show(
    page,
    analyze({
      origin: sampleOrigin(),
      magnitudes: [sampleMagnitude(4.9)],
    })
  )
  await expect(page.locator("[data-step=pick] [data-step-result]")).toHaveText(
    "2 picks · 2 stations"
  )
  await expect(page.locator("[data-step=locate] [data-step-result]")).toHaveText(
    "22.32 N 121.39 E · 2.7 km deep · A"
  )
  await expect(page.locator("[data-step=magnitude] [data-step-result]")).toHaveText(
    "ML 4.9"
  )
})

test("a click reopens a finished step until a new pick or a job", async ({
  page,
}) => {
  await openApp(page)
  await show(page, analyze())
  await page.locator("[data-step-header=pick]").click()
  await expect(page.locator("[data-step=pick]")).toHaveAttribute("data-step-open", "true")
  await expect(page.locator("[data-pick-list]")).toBeVisible()
  await expect(page.locator("[data-step=locate]")).toHaveAttribute(
    "data-step-open",
    "false"
  )

  const picks = [
    ...(analyze().picks as Record<string, unknown>[]),
    {
      nslc: "TW.SSLB..BHZ",
      phase: "P",
      time: EPOCH + 4,
      uncertainty: null,
      weight: 1,
      polarity: "unknown",
      source: "manual",
    },
  ]
  await show(page, analyze({ picks }))
  await expect(page.locator("[data-step=pick]")).toHaveAttribute(
    "data-step-open",
    "false"
  )
  await expect(page.locator("[data-step=locate]")).toHaveAttribute(
    "data-step-open",
    "true"
  )
  await expect(page.locator("[data-step=pick] [data-step-result]")).toHaveText(
    "3 picks · 3 stations"
  )

  await page.locator("[data-step-header=pick]").click()
  await show(page, analyze({ picks, magnitudes: [sampleMagnitude(4.9)] }))
  await expect(page.locator("[data-step=pick]")).toHaveAttribute("data-step-open", "true")

  await show(page, analyze({ picks, pending: "locating" }))
  await expect(page.locator("[data-step=locate]")).toHaveAttribute(
    "data-step-open",
    "true"
  )
  await expect(page.locator("[data-step=pick]")).toHaveAttribute(
    "data-step-open",
    "false"
  )
  await expectDot(page, "locate", "run")
})

test("the open unfinished step is the one solid button", async ({ page }) => {
  await openApp(page)
  await show(page, analyze({ picks: [] }))
  await expect(page.locator("[data-inspector] [data-primary]")).toHaveCount(1)
  await expect(page.locator("[data-inspector] [data-primary]")).toHaveText("Auto-pick")

  await show(page, analyze())
  await expect(page.locator("[data-inspector] [data-primary]")).toHaveCount(1)
  await expect(page.locator("[data-inspector] [data-primary]")).toHaveText("Locate")

  await show(
    page,
    analyze({
      origin: sampleOrigin(),
      magnitudes: [sampleMagnitude(4.9)],
      prerequisites: { locate: null, autopick: null, magnitudes: null },
    })
  )
  await expect(page.locator("[data-inspector] [data-primary]")).toHaveCount(0)
  await page.locator("[data-step-header=magnitude]").click()
  await expect(page.getByRole("button", { name: "Compute magnitude", exact: true })).toBeEnabled()
  await expect(page.locator("[data-inspector] [data-primary]")).toHaveCount(0)
})

test("a running job does not repeat the busy reason", async ({ page }) => {
  await openApp(page)
  const busy = { key: "event.busy", args: {} }
  await show(
    page,
    analyze({
      pending: "picking",
      prerequisites: { locate: busy, autopick: busy, magnitudes: busy },
    })
  )
  await expect(page.locator("[data-blocked-reason]")).toHaveCount(0)
  await expect(page.locator("[data-inspector]")).not.toContainText(
    "Wait until the current step finishes"
  )
  await expectDot(page, "pick", "run")

  await show(page, analyze())
  const locateReason =
    "Locating needs at least 4 picks on 3 stations (now 1 picks on 2)"
  await expect(page.locator("[data-blocked-reason]")).toHaveText(locateReason)
})

function sampleOrigin() {
  return {
    time: EPOCH,
    lat: 22.32,
    lon: 121.39,
    depth_km: 2.7,
    rms: 0.2,
    erh_km: 1,
    erz_km: 1,
    gap_deg: 90,
    dmin_km: 4,
    quality: "A",
    quality_fit: "",
    quality_geometry: "",
    n_stations: 2,
    n_p: 1,
    n_s: 1,
    velocity_model: "taiwan_h14_1d",
    unreliable: false,
    arrivals: [],
  }
}

function sampleMagnitude(value: number) {
  return { mag_type: "ML", value, uncertainty: 0.1, n_used: 2 }
}

async function expectDot(page: Page, step: string, state: string) {
  await expect(page.locator(`[data-step=${step}] [data-step-dot]`)).toHaveAttribute(
    "data-step-dot",
    state
  )
}

for (const item of [
  { width: 1280, height: 800, theme: "dark" },
  { width: 1280, height: 800, theme: "light" },
  { width: 1920, height: 1080, theme: "dark" },
  { width: 1920, height: 1080, theme: "light" },
]) {
  test(`inspector copy fits ${item.width} ${item.theme}`, async ({ page }) => {
    mkdirSync(shots, { recursive: true })
    await openApp(page, item.theme, {
      width: item.width,
      height: item.height,
    })
    await show(page, analyze())
    await expect(page.locator("[data-step=locate]")).toHaveAttribute(
      "data-step-open",
      "true"
    )
    await expect(page.locator("[data-blocked-reason]")).toHaveCount(1)
    await expect(page.locator("[data-step=pick] [data-step-result]")).toHaveText(
      "2 picks · 2 stations"
    )
    await page.screenshot({
      path: `${shots}/locate-${item.width}-${item.theme}.png`,
    })
    await assertLayout(page)
  })
}

test("stepper states", async ({ page }) => {
  mkdirSync(shots, { recursive: true })
  await openApp(page)
  await show(page, analyze({ picks: [] }))
  await page.screenshot({ path: `${shots}/empty-dark.png` })
  const busy = { key: "event.busy", args: {} }
  await show(
    page,
    analyze({
      pending: "picking",
      prerequisites: { locate: busy, autopick: busy, magnitudes: busy },
    })
  )
  await expectDot(page, "pick", "run")
  await page.screenshot({ path: `${shots}/running-dark.png` })
  await show(
    page,
    analyze({
      origin: {
        ...sampleOrigin(),
        arrivals: [
          {
            nslc: "TW.NACB..BHZ",
            phase: "P",
            distance_km: 12,
            azimuth: 40,
            residual: 0.12,
            weight: 1,
            used: true,
          },
          {
            nslc: "IU.TATO.00.BHZ",
            phase: "S",
            distance_km: 80,
            azimuth: 210,
            residual: -0.4,
            weight: 0.5,
            used: true,
          },
        ],
      },
      magnitudes: [sampleMagnitude(4.9)],
      prerequisites: { locate: null, autopick: null, magnitudes: null },
    })
  )
  await expect(page.locator("[data-origin]")).toBeVisible()
  await page.screenshot({ path: `${shots}/results-dark.png` })
  await page.locator("[data-step-header=pick]").click()
  await expect(page.locator("[data-pick-list]")).toBeVisible()
  await page.screenshot({ path: `${shots}/reopened-dark.png` })
})

for (const item of [
  { width: 1280, height: 800, theme: "dark" },
  { width: 1280, height: 800, theme: "light" },
  { width: 1920, height: 1080, theme: "dark" },
  { width: 1920, height: 1080, theme: "light" },
]) {
  test(`thirty picks and a full origin fit ${item.width} ${item.theme}`, async ({
    page,
  }) => {
    mkdirSync(shots, { recursive: true })
    await openApp(page, item.theme, {
      width: item.width,
      height: item.height,
    })
    const picks = Array.from({ length: 30 }, (_, index) => ({
      nslc: `TW.S${String(index).padStart(2, "0")}..BHZ`,
      phase: index % 2 === 0 ? "P" : "S",
      time: EPOCH + index,
      uncertainty: null,
      weight: 1,
      polarity: "unknown",
      source: "manual",
    }))
    await show(page, analyze({ picks, prerequisites: { locate: null, autopick: null, magnitudes: null } }))
    await expect(page.locator("[data-step=pick] [data-step-result]")).toHaveText(
      "30 picks · 30 stations"
    )
    await page.locator("[data-step-header=pick]").click()
    await expect(page.locator("[data-pick-row]")).toHaveCount(30)
    await page.screenshot({
      path: `${shots}/picks30-${item.width}-${item.theme}.png`,
    })
    await assertLayout(page)
    await show(
      page,
      analyze({
        picks,
        origin: {
          ...sampleOrigin(),
          n_stations: 30,
          arrivals: picks.slice(0, 8).map((pick, index) => ({
            nslc: pick.nslc,
            phase: pick.phase,
            distance_km: 10 + index,
            azimuth: 20 * index,
            residual: index === 3 ? null : (index - 3) * 0.05,
            weight: index === 3 ? null : 1,
            used: true,
          })),
        },
        magnitudes: [
          sampleMagnitude(4.9),
          { mag_type: "Mw", value: 4.6, uncertainty: 0.2, n_used: 4 },
        ],
        prerequisites: { locate: null, autopick: null, magnitudes: null },
      })
    )
    await expect(page.locator("[data-origin]")).toContainText("22.32")
    await expect(page.locator("[data-arrivals] tbody tr")).toHaveCount(8)
    await page.screenshot({
      path: `${shots}/origin-${item.width}-${item.theme}.png`,
    })
    await assertLayout(page)
  })
}
