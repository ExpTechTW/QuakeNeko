import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import type { MockEngine } from "../src/engine/client.ts"
import {
  assertShellLayout,
  FIXTURE_NOW,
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

// The status bar (docs/DESIGN.md "Status bar") and the Log window it opens:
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
  const summary = page.locator("[data-status-bar] [data-event-summary]")
  await expect(summary).toHaveText("—")
  await pushEvent(page, {
    revision: 1,
    picks: [pick("TW.NACB..BHZ", "P", FIXTURE_NOW - 330)],
  })
  await expect(summary).toHaveText("—")
  await pushEvent(page, { revision: 2, origin: origin() })
  await expect(summary).toHaveText("23.95°N 121.60°E 14.6 km · B")
  await pushEvent(page, {
    revision: 3,
    origin: origin(),
    // The engine marks its headline: ML before Mw.
    magnitudes: [
      {
        mag_type: "Mw",
        value: 4.8,
        uncertainty: 0.2,
        n_used: 4,
        preferred: false,
      },
      {
        mag_type: "ML",
        value: 4.6,
        uncertainty: 0.1,
        n_used: 6,
        preferred: true,
      },
    ],
  })
  await expect(summary).toHaveText("ML 4.6 · 23.95°N 121.60°E 14.6 km · B")
  await pushEvent(page, { revision: 4 })
  await expect(summary).toHaveText("—")
})

/** How often the page asked the engine to open the Log window (or folder). */
async function logOpens(page: Page): Promise<number> {
  return page.evaluate(
    () => (window.__QN_ENGINE as MockEngine | undefined)?.logDirOpened ?? 0
  )
}

test("the problems badge counts engine problems and opens the Log window", async ({
  page,
}) => {
  await openShell(page)
  const badge = page.locator("[data-problems]")
  // The Log is its own window now, opened from the badge or the top bar's
  // Log button, which keeps a dot while problems are unread.
  const logButton = page.locator("[data-open=log]")
  const unread = logButton.locator("[data-log-unread]")
  await expect(badge).toHaveCount(0)
  await expect(unread).toHaveCount(0)

  await pushProblem(page, "fdsn: station service timed out")
  await pushProblem(page, "seedlink: connection reset")
  await expect(badge).toHaveText("2")
  await expect(badge).toHaveClass(/text-danger/)
  await expect(unread).toBeVisible()
  await expect(unread).toHaveClass(/bg-danger/)

  const before = await logOpens(page)
  await badge.click()
  await expect.poll(() => logOpens(page)).toBe(before + 1)
  await expect(unread).toHaveCount(0)
  await expect(badge).toHaveText("2")

  // A later problem is unread again; the Log button reads it too.
  await pushProblem(page, "catalog: USGS answered 503")
  await expect(unread).toBeVisible()
  await expect(badge).toHaveText("3")
  await logButton.click()
  await expect.poll(() => logOpens(page)).toBe(before + 2)
  await expect(unread).toHaveCount(0)
  await expect(badge).toHaveText("3")
})

test("⚠ n in both top bars counts the unread problems, sits before the actions and opens the log", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  const header = page.locator("header")
  const top = header.locator("[data-top-problems]")
  const badge = page.locator("[data-status-bar] [data-problems]")
  await expect(top).toHaveCount(0)

  await pushProblem(page, "fdsn: station service timed out")
  await pushProblem(page, "seedlink: connection reset")
  await expect(top).toHaveText("2")
  await expect(top).toHaveClass(/text-danger/)
  // Its name says the count and what it is.
  await expect(top).toHaveAccessibleName("2 個未讀問題；點一下開啟紀錄")
  // docs/DESIGN.md, "Top bar": between 跳到時間 ⌘G and ▤, before the actions.
  const box = async (selector: string) => {
    const found = await header.locator(selector).boundingBox()
    if (!found) {
      throw new Error(`no ${selector} in the top bar`)
    }
    return found
  }
  const time = await box("[data-time-field]")
  const problems = await box("[data-top-problems]")
  const openDesk = await box("[data-open-manual-window]")
  const log = await box("[data-open=log]")
  expect(time.x + time.width).toBeLessThanOrEqual(problems.x)
  expect(problems.x + problems.width).toBeLessThanOrEqual(openDesk.x)
  expect(openDesk.x + openDesk.width).toBeLessThanOrEqual(log.x)

  // A click opens the log and marks them seen; the status bar keeps the
  // total.
  const before = await logOpens(page)
  await top.click()
  await expect.poll(() => logOpens(page)).toBe(before + 1)
  await expect(top).toHaveCount(0)
  await expect(badge).toHaveText("2")
  // A later problem is unread again: one.
  await pushProblem(page, "catalog: USGS answered 503")
  await expect(top).toHaveText("1")
  await expect(top).toHaveAccessibleName("1 個未讀問題；點一下開啟紀錄")
  await expect(badge).toHaveText("3")
  // ▤ marks them seen too.
  await header.locator("[data-open=log]").click()
  await expect.poll(() => logOpens(page)).toBe(before + 2)
  await expect(top).toHaveCount(0)

  // The review desk's top bar, between 跳到時間 ⌘G and ⟲ ⟳ │ 儲存.
  await page.goto("/harness.html?mode=manual&locale=en&theme=dark")
  await expect(page.locator("[data-history-fetch]")).toBeVisible({
    timeout: 15_000,
  })
  await expect(top).toHaveCount(0)
  await pushProblem(page, "fdsn: dataselect timed out")
  await expect(top).toHaveText("1")
  await expect(top).toHaveAccessibleName(
    "1 unread problems; click to open the log"
  )
  const deskTime = await box("[data-time-field]")
  const deskProblems = await box("[data-top-problems]")
  const undo = await box("[data-top-action=undo]")
  expect(deskTime.x + deskTime.width).toBeLessThanOrEqual(deskProblems.x)
  expect(deskProblems.x + deskProblems.width).toBeLessThanOrEqual(undo.x)
  const deskBefore = await logOpens(page)
  await top.click()
  await expect.poll(() => logOpens(page)).toBe(deskBefore + 1)
  await expect(top).toHaveCount(0)
  await expect(badge).toHaveText("1")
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
    await expect(
      page.locator("[data-status-bar] [data-event-summary]")
    ).toContainText("ML 4.6")
    await assertShellLayout(page)
    const summary = await page
      .locator("[data-status-bar] [data-event-summary]")
      .boundingBox()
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
