import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import { assertLayout } from "./overlap.ts"

const shots = `${process.env.QN_SHOTS_DIR ?? "test-results/shots"}/shots-picks`

const EPOCH = 1_709_164_800

function analyze(picks: Record<string, unknown>[]) {
  return {
    mode: "analyze",
    window: { t0: EPOCH - 30, t1: EPOCH + 150 },
    channels: [],
    picks,
    origin: null,
    magnitudes: [],
    start: null,
    prerequisites: { locate: null, autopick: null, magnitudes: null },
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
  }
}

async function openApp(page: Page, theme = "dark") {
  await page.goto(
    `/harness.html?theme=${theme}&locale=en&frame=live&fixed=1&readback=1`
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
}

async function showPicks(page: Page, picks: Record<string, unknown>[]) {
  await page.evaluate((event) => {
    window.__QN_ENGINE?.pushEvent({ type: "event", event })
  }, analyze(picks))
  await expect(page.locator("[data-inspector]")).toBeVisible()
}

const sample = [
  {
    nslc: "IU.TATO.00.BHZ",
    phase: "S",
    time: EPOCH + 3661.125,
    uncertainty: null,
    weight: 2,
    polarity: "up",
    source: "sta_lta",
  },
  {
    nslc: "TW.NACB..BHZ",
    phase: "P",
    time: EPOCH,
    uncertainty: null,
    weight: 0,
    polarity: "unknown",
    source: "manual",
  },
  {
    nslc: "TW.NACB..BHN",
    phase: "P",
    time: EPOCH + 10.5,
    uncertainty: null,
    weight: 1,
    polarity: "down",
    source: "phasenet",
  },
]

test("pick rows follow the event, and delete sends the channel", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1280, height: 800 })
  await openApp(page)
  await showPicks(page, sample)
  await page.locator("[data-step-header=pick]").click()
  await expect(page.locator("[data-pick-count]")).toHaveText(
    "3 picks on 2 stations"
  )
  const rows = page.locator("[data-pick-row]")
  await expect(rows).toHaveCount(3)
  await expect(rows.nth(0)).toContainText("TATO")
  await expect(rows.nth(0)).toContainText("S")
  await expect(rows.nth(0)).toContainText("09:01:01.13")
  await expect(rows.nth(0).locator("[data-polarity]")).toHaveText("↑")
  await expect(rows.nth(0).locator("[data-polarity]")).toHaveAttribute(
    "title",
    "up"
  )
  await expect(rows.nth(0)).toContainText("Auto")
  await expect(rows.nth(1)).toContainText("NACB")
  await expect(rows.nth(1)).toContainText("08:00:00.00")
  await expect(rows.nth(1)).not.toContainText("Auto")
  await expect(rows.nth(1).locator("[data-polarity]")).toHaveCount(0)
  await expect(rows.nth(2)).toContainText("08:00:10.50")
  await expect(rows.nth(2).locator("[data-polarity]")).toHaveText("↓")
  await expect(rows.nth(2).locator("[data-polarity]")).toHaveAttribute(
    "title",
    "down"
  )
  await expect(rows.nth(2)).toContainText("Auto")

  const remove = rows.nth(1).getByRole("button", { name: "Delete pick" })
  await expect(remove).toHaveText("✕")
  await expect(remove).toHaveAttribute("title", "Delete pick")
  await remove.click()
  const deleted = await page.evaluate(() =>
    (window.__QN_ENGINE?.events ?? []).flatMap((item) =>
      item.type === "delete_pick" ? [item] : []
    )
  )
  expect(deleted).toEqual([
    {
      type: "delete_pick",
      nslc: { net: "TW", sta: "NACB", loc: "", cha: "BHZ" },
      phase: "P",
    },
  ])
})

test("auto-pick defaults to PhaseNet and the menu changes it", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1280, height: 800 })
  await openApp(page)
  await showPicks(page, [])
  await expect(page.locator("[data-pick-list]")).toHaveCount(0)
  await expect(page.locator("[data-pick-count]")).toHaveCount(0)
  await expect(page.locator("[data-pick-method]")).toHaveText("PhaseNet")
  await expect(page.locator("[data-pick-method]")).toHaveAttribute(
    "data-pick-method",
    "phasenet"
  )
  await page.getByRole("button", { name: "Auto-pick", exact: true }).click()
  await page.locator("[data-pick-method]").click()
  await page.getByRole("menuitem", { name: "STA/LTA" }).click()
  await expect(page.locator("[data-pick-method]")).toHaveAttribute(
    "data-pick-method",
    "sta_lta"
  )
  await page.getByRole("button", { name: "Auto-pick", exact: true }).click()
  const methods = await page.evaluate(() =>
    (window.__QN_ENGINE?.events ?? []).flatMap((item) =>
      item.type === "auto_pick" ? [item.method] : []
    )
  )
  expect(methods).toEqual(["phasenet", "sta_lta"])
})

test("station terms are on for H14 and off for every other model", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1280, height: 800 })
  await openApp(page)
  await showPicks(page, [])
  await page.locator("[data-step-header=locate]").click()
  const terms = page.locator("[data-station-terms]")
  const locate = page.getByRole("button", { name: "Locate", exact: true })
  await expect(terms).toBeChecked()
  await locate.click()

  await page.getByRole("button", { name: "Taiwan H14 1-D" }).click()
  await page.getByRole("menuitem", { name: "TW-PS-H14 3-D" }).click()
  await expect(terms).toBeChecked()
  await locate.click()

  await terms.uncheck()
  await expect(terms).not.toBeChecked()
  await locate.click()

  await page.getByRole("button", { name: "TW-PS-H14 3-D" }).click()
  await page.getByRole("menuitem", { name: "Taiwan 1-D" }).click()
  await expect(terms).toHaveCount(0)
  await locate.click()

  const sent = await page.evaluate(() =>
    (window.__QN_ENGINE?.events ?? []).flatMap((item) =>
      item.type === "locate" ? [item] : []
    )
  )
  expect(sent).toEqual([
    { type: "locate", model: "taiwan_h14_1d", station_terms: true },
    { type: "locate", model: "tw_ps_h14", station_terms: true },
    { type: "locate", model: "tw_ps_h14", station_terms: false },
    { type: "locate", model: "taiwan_1d", station_terms: false },
  ])
})

test("thirty picks scroll inside the list and later steps stay on screen", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1280, height: 800 })
  await openApp(page)
  const picks = Array.from({ length: 30 }, (_, index) => ({
    nslc: `TW.S${String(index).padStart(2, "0")}..BHZ`,
    phase: index % 2 === 0 ? "P" : "S",
    time: EPOCH + index,
    uncertainty: null,
    weight: index % 5,
    polarity: "unknown",
    source: index % 3 === 0 ? "sta_lta" : "manual",
  }))
  await showPicks(page, picks)
  await page.locator("[data-step-header=pick]").click()
  const list = page.locator("[data-pick-list]")
  const rows = page.locator("[data-pick-row]")
  await expect(rows).toHaveCount(30)
  await expect(page.locator("[data-pick-count]")).toHaveText(
    "30 picks on 30 stations"
  )
  const overflow = await list.evaluate(
    (el) => el.scrollHeight > el.clientHeight + 1
  )
  expect(overflow).toBe(true)
  await page.locator("[data-inspector]").evaluate((el) => {
    el.scrollTop = 0
  })
  await expect(rows.first()).toBeInViewport()
  await expect(rows.last()).not.toBeInViewport()
  const size = page.viewportSize()
  if (!size) {
    throw new Error("missing viewport")
  }
  for (const name of ["pick", "locate", "magnitude"]) {
    const box = await page.locator(`[data-step-header=${name}]`).boundingBox()
    expect(box, name).not.toBeNull()
    if (!box) {
      continue
    }
    expect(box.y).toBeGreaterThanOrEqual(0)
    expect(box.y + box.height).toBeLessThanOrEqual(size.height)
  }
  const auto = await page
    .getByRole("button", { name: "Auto-pick", exact: true })
    .boundingBox()
  expect(auto).not.toBeNull()
  if (auto) {
    expect(auto.y).toBeGreaterThanOrEqual(0)
    expect(auto.y + auto.height).toBeLessThanOrEqual(size.height)
  }
  await list.evaluate((el) => {
    el.scrollTop = el.scrollHeight
  })
  await expect(rows.last()).toBeInViewport()
})

for (const item of [
  { width: 1280, height: 800, theme: "dark" },
  { width: 1280, height: 800, theme: "light" },
  { width: 1920, height: 1080, theme: "dark" },
  { width: 1920, height: 1080, theme: "light" },
]) {
  test(`pick list fits ${item.width} ${item.theme}`, async ({ page }) => {
    mkdirSync(shots, { recursive: true })
    await page.setViewportSize({ width: item.width, height: item.height })
    await openApp(page, item.theme)
    await showPicks(page, sample)
    await page.locator("[data-step-header=pick]").click()
    await expect(page.locator("[data-pick-row]")).toHaveCount(3)
    const cut = await page
      .locator("[data-pick-row] [data-ui=label]")
      .evaluateAll((nodes) =>
        nodes.flatMap((node) =>
          node.scrollWidth > node.clientWidth + 1
            ? [node.textContent?.trim() ?? ""]
            : []
        )
      )
    expect(cut).toEqual([])
    await page.screenshot({
      path: `${shots}/${item.width}-${item.theme}.png`,
    })
    await assertLayout(page)
  })
}
