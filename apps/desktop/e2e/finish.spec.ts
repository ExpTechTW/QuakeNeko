import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import {
  assertShellLayout,
  FIXTURE_NOW,
  leftTab,
  LOCALES,
  openShell,
  origin,
  pick,
  pushEvent,
  pushNotice,
  pushProblem,
  rowPoint,
  SHOTS,
} from "./helpers-shell.ts"

// The status bar (docs/DESIGN.md "Status bar") and the Log tab it opens:
// cursor readout, S−P, event summary, problems badge, link stats, clocks, NTP.

const shots = `${SHOTS}/shots-status-v2`

const readout = (page: Page) => page.locator("[data-readout=status]")

/** Hovers the row where the recorded frame has samples; returns the readout text. */
async function hoverTrace(page: Page, nslc: string): Promise<string> {
  for (const fraction of [0.1, 0.2, 0.3, 0.45, 0.6, 0.75]) {
    const point = await rowPoint(page, nslc, fraction)
    await page.mouse.move(point.x, point.y)
    const text = (await readout(page).textContent()) ?? ""
    if (text.includes("counts")) {
      return text
    }
  }
  return (await readout(page).textContent()) ?? ""
}

function stats(extra: { synced?: boolean; latency?: number | null } = {}) {
  return {
    type: "stats" as const,
    packets_per_s: 42,
    median_latency_s: extra.latency === undefined ? 1.2 : extra.latency,
    now: FIXTURE_NOW,
    ntp: {
      synced: extra.synced ?? true,
      offset_s: 0.002,
      server: "time.exptech.com.tw",
    },
    latency: [],
  }
}

test("the cursor readout follows the pointer over a row", async ({ page }) => {
  await openShell(page)
  await expect(readout(page)).toHaveCount(0)
  const text = await hoverTrace(page, "TW.NACB..BHZ")
  expect(text).toMatch(
    /^\d{2}:\d{2}:\d{2}\.\d{3}NACB BHZ-?[\d,.]+(e[+-]\d+)? counts$/
  )
  await expect(readout(page).locator("span").first()).toHaveText(
    /^\d{2}:\d{2}:\d{2}\.\d{3}$/
  )
  await hoverTrace(page, "TW.KMNB..BHZ")
  await expect(readout(page)).toContainText("KMNB BHZ")
  await page.locator("[data-wave-toolbar]").hover()
  await expect(readout(page)).toHaveCount(0)
})

test("S−P shows when the hovered row's station has both picks", async ({
  page,
}) => {
  await openShell(page)
  const t = FIXTURE_NOW - 330
  await pushEvent(page, {
    revision: 2,
    dirty: true,
    picks: [
      pick("TW.NACB..BHZ", "P", t),
      pick("TW.NACB..BHN", "S", t + 4),
      pick("TW.KMNB..BHZ", "P", t + 2),
    ],
  })
  await hoverTrace(page, "TW.NACB..BHZ")
  await expect(page.locator("[data-sp]")).toHaveText("S−P 4.0 s ≈ 33 km")
  await hoverTrace(page, "TW.KMNB..BHZ")
  await expect(readout(page)).toContainText("KMNB BHZ")
  await expect(page.locator("[data-sp]")).toHaveCount(0)
})

test("the event summary shows magnitude, origin and quality, or —", async ({
  page,
}) => {
  await openShell(page)
  const summary = page.locator("[data-event-summary]")
  await expect(summary).toHaveText("—")
  await pushEvent(page, {
    revision: 1,
    picks: [pick("TW.NACB..BHZ", "P", FIXTURE_NOW - 330)],
  })
  await expect(summary).toHaveText("—")
  await pushEvent(page, { revision: 2, origin: origin() })
  await expect(summary).toHaveText("23.95N 121.60E 14.6 km · B")
  await pushEvent(page, {
    revision: 3,
    origin: origin(),
    magnitudes: [
      { mag_type: "Mw", value: 4.8, uncertainty: 0.2, n_used: 4 },
      { mag_type: "ML", value: 4.6, uncertainty: 0.1, n_used: 6 },
    ],
  })
  await expect(summary).toHaveText("ML 4.6 · 23.95N 121.60E 14.6 km · B")
  await pushEvent(page, { revision: 4 })
  await expect(summary).toHaveText("—")
})

test("the problems badge counts engine problems and opens the Log", async ({
  page,
}) => {
  await openShell(page)
  const badge = page.locator("[data-problems]")
  const unread = leftTab(page, "log").locator("[data-unread]")
  await expect(badge).toHaveCount(0)
  await expect(unread).toHaveCount(0)

  await pushProblem(page, "fdsn: station service timed out")
  await pushProblem(page, "seedlink: connection reset")
  await expect(badge).toHaveText("2")
  await expect(badge).toHaveClass(/text-danger/)
  await expect(unread).toHaveText("2")
  await expect(unread).toHaveClass(/bg-danger/)

  // The collapsed strip keeps a dot on the Log icon.
  const left = page.locator("[data-left-panel]")
  await left.locator("[data-panel-toggle]").click()
  await expect(left.locator("[data-tab=log] .bg-danger")).toHaveCount(1)

  await badge.click()
  await expect(left).toHaveAttribute("data-panel-collapsed", "false")
  await expect(leftTab(page, "log")).toHaveAttribute("aria-pressed", "true")
  const lines = page.locator("[data-log-line]")
  await expect(lines).toHaveText([
    "seedlink: connection reset",
    "fdsn: station service timed out",
  ])
  await expect(unread).toHaveCount(0)
  await expect(badge).toHaveText("2")

  // Read while the Log is open; unread again once it is not.
  await pushProblem(page, "catalog: USGS answered 503")
  await expect(lines).toHaveCount(3)
  await expect(lines.first()).toHaveText("catalog: USGS answered 503")
  await expect(unread).toHaveCount(0)
  await leftTab(page, "channels").click()
  await pushProblem(page, "fdsn: dataselect failed")
  await expect(unread).toHaveText("1")
  await expect(badge).toHaveText("4")
  await leftTab(page, "log").click()
  await expect(unread).toHaveCount(0)
})

test("link stats, both clocks and the NTP LED come from the engine", async ({
  page,
}) => {
  await openShell(page)
  const bar = page.locator("[data-status-bar]")
  await expect(bar).toContainText("42.0 packets/s")
  await expect(bar).toContainText("latency 1.2 s")
  const local = page.locator("[data-clock=local]")
  const utc = page.locator("[data-clock=utc]")
  // The fixture's clock reads 2026-11-10 03:48:54 in Taipei.
  await expect(local).toHaveText(/^Local 03:4[89]:\d{2}$/)
  await expect(utc).toHaveText(/^UTC 19:4[89]:\d{2}$/)
  const first = await utc.textContent()
  await expect.poll(() => utc.textContent(), { timeout: 4_000 }).not.toBe(first)

  const led = page.locator("[data-led=ntp]")
  await expect(led).toHaveAttribute("data-state", "live")
  await expect(led).toHaveAttribute("title", "Synced, offset 2 ms")
  await pushNotice(page, stats({ synced: false, latency: null }))
  await expect(led).toHaveAttribute("data-state", "off")
  await expect(led).toHaveAttribute("title", "Not synced")
  await expect(bar).toContainText("latency —")
})

const LAYOUTS = [
  ...LOCALES.map((locale) => ({
    width: 1280,
    height: 800,
    theme: "dark" as const,
    locale,
  })),
  { width: 1920, height: 1080, theme: "light" as const, locale: "en" as const },
]

for (const item of LAYOUTS) {
  test(`a full status bar fits ${item.width} ${item.theme} ${item.locale}`, async ({
    page,
  }) => {
    mkdirSync(shots, { recursive: true })
    await openShell(page, item)
    const t = FIXTURE_NOW - 330
    await pushEvent(page, {
      revision: 3,
      dirty: true,
      picks: [pick("TW.NACB..BHZ", "P", t), pick("TW.NACB..BHZ", "S", t + 4.1)],
      origin: origin(),
      magnitudes: [{ mag_type: "ML", value: 4.6, uncertainty: 0.1, n_used: 6 }],
    })
    for (let i = 0; i < 12; i += 1) {
      await pushProblem(page, `problem ${i}`)
    }
    await hoverTrace(page, "TW.NACB..BHZ")
    await expect(page.locator("[data-sp]")).toBeVisible()
    await expect(page.locator("[data-problems]")).toHaveText("12")
    await expect(page.locator("[data-event-summary]")).toContainText("ML 4.6")
    await assertShellLayout(page)
    const summary = await page.locator("[data-event-summary]").boundingBox()
    const problems = await page.locator("[data-problems]").boundingBox()
    if (!summary || !problems) {
      throw new Error("missing status bar items")
    }
    expect(summary.x + summary.width).toBeLessThanOrEqual(problems.x)
    await page.screenshot({
      path: `${shots}/${item.width}-${item.theme}-${item.locale}.png`,
    })
  })
}
