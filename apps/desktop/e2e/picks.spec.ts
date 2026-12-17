import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import type { EventView } from "../src/engine/client.ts"
import {
  clock,
  commandsOf,
  DEFAULT_ROWS,
  event,
  LIVE_T0,
  LIVE_T1,
  mainView,
  origin,
  pick,
  pushEvent,
  shotsDir,
  SIZES,
} from "./helpers-event.ts"
import { openWave } from "./helpers-wave.ts"
import { assertLayout } from "./overlap.ts"
import { settingsSent, storedSettings, storeSettings } from "./helpers-prefs.ts"

/**
 * 挑選 (docs/DESIGN.md, "Event panel (right)"): the pick table of the
 * current event, its row click link to the wave pane (centre, select the row
 * and the pick), the polarity / weight / ✕ controls (by pick id), undo and
 * redo, and auto-pick over the rows and window on screen.
 *
 * The table is the 事件 tab's 挑選 sub-tab (src/event/PicksSection.tsx) and
 * picks are edited in the manual window only (79ac7c9), whose 自動挑選 sits in
 * the wave toolbar (src/wave/WaveToolbar.tsx). Every test opens the manual
 * window with a file over the recorded frame's 120 s window and its eight rows.
 */

const shots = shotsDir("shots-picks")

const AUTO = { source: "Automatic" } as const

const NACB_P = pick("TW.NACB..BHZ", "P", LIVE_T0 + 30.125, { polarity: "up" })
const NACB_S = pick("TW.NACB..BHN", "S", LIVE_T0 + 36.5, {
  ...AUTO,
  weight: 2,
  method: "PhaseNet",
  probability: 0.87,
})
const YULB_P = pick("TW.YULB..BHZ", "P", LIVE_T0 + 33.25, {
  ...AUTO,
  polarity: "down",
  weight: 4,
  method: "PhaseNet",
  probability: 0.6,
})
const TATO_P = pick("IU.TATO.00.BHZ", "P", LIVE_T0 + 35, {
  ...AUTO,
  method: "STA/LTA",
})
const PICKS: EventView["picks"] = [NACB_P, NACB_S, YULB_P, TATO_P]

const LOCATED = origin({
  arrivals: [
    {
      nslc: "TW.NACB..BHZ",
      phase: "P",
      distance_km: 24,
      azimuth: 10,
      residual: 0.21,
      weight: 1,
      used: true,
    },
    {
      nslc: "TW.NACB..BHN",
      phase: "S",
      distance_km: 24,
      azimuth: 10,
      residual: -0.18,
      weight: 1,
      used: true,
    },
    {
      nslc: "IU.TATO.00.BHZ",
      phase: "P",
      distance_km: 112,
      azimuth: 350,
      residual: -0.04,
      weight: 1,
      used: true,
    },
  ],
})

/** The loaded file's window: the manual window's wave pane starts on it. */
const FILE = { t0: LIVE_T0, t1: LIVE_T1 }
const FIXED = { kind: "fixed", ...FILE } as const
const SPAN = LIVE_T1 - LIVE_T0

interface ManualOptions {
  theme?: "dark" | "light"
  width?: number
  height?: number
  /** The file's channels (default: the eight rows). */
  channels?: string[]
}

/** Opens the manual window with a file over `FILE` and its event panel open. */
async function openManual(page: Page, options: ManualOptions = {}) {
  const { channels, ...rest } = options
  await openWave(page, {
    ...rest,
    locale: "zh-TW",
    manual: { ...FILE, channels },
  })
}

/** The review inspector's 3 挑選 section. */
function picksSection(page: Page) {
  return page.locator("[data-event-panel] [data-review-section=picks]")
}

/**
 * Shows 3 挑選 of the review inspector. It is open unless the user folded
 * it, and nothing folds it by itself.
 */
async function showPicks(page: Page) {
  const part = picksSection(page)
  await expect(part).toBeVisible()
  if ((await part.getAttribute("data-open")) !== "true") {
    await part.locator("[data-review-toggle]").click()
  }
  await expect(part).toHaveAttribute("data-open", "true")
}

/**
 * 3 挑選's bar (the first line under the section header): the summary, then
 * the method select, undo and redo.
 */
function picksBar(page: Page) {
  return picksSection(page)
    .locator("[data-review-body] > div > div > div")
    .first()
}

/** The header's `N 筆 · M 站` summary. */
function summary(page: Page) {
  return picksBar(page).locator(":scope > span")
}

/** Removes a wave row through its row menu. */
async function removeRow(page: Page, label: string) {
  await page.locator(`[data-row='${label}']`).click({ button: "right" })
  await page.locator("[data-row-menu] [data-menu=remove]").click()
}

/** The table row of a pick: rows are keyed by pick id. */
function row(page: Page, item: { id: string }) {
  return page.locator(`[data-pick-row="${item.id}"]`)
}

function nslc(text: string) {
  const [net = "", sta = "", loc = "", cha = ""] = text.split(".")
  return { net, sta, loc, cha }
}

async function cssColor(page: Page, token: string): Promise<string> {
  return page.evaluate((name) => {
    const probe = document.createElement("span")
    probe.style.color = `var(${name})`
    document.body.append(probe)
    const color = getComputedStyle(probe).color
    probe.remove()
    return color
  }, token)
}

test("the table lists 站 震相 時間 極性 權重 殘差 in the display zone, and the header counts picks and stations", async ({
  page,
}) => {
  await openManual(page)
  await pushEvent(page, event({ picks: PICKS, origin: LOCATED }))
  await showPicks(page)
  const table = page.locator("[data-pick-table]")
  await expect(table.locator("thead th")).toHaveText([
    "站",
    "震相",
    "時間",
    "極性",
    "權重",
    "殘差",
    "",
  ])
  const rows = table.locator("[data-pick-row]")
  await expect(rows).toHaveCount(4)
  expect(
    await rows.evaluateAll((nodes) =>
      nodes.map((node) => node.getAttribute("data-pick-row"))
    )
  ).toEqual(PICKS.map((item) => item.id))
  expect(
    await rows.evaluateAll((nodes) =>
      nodes.map(
        (node) =>
          `${node.getAttribute("data-station")}\t${node.getAttribute("data-phase")}`
      )
    )
  ).toEqual(["TW.NACB\tP", "TW.NACB\tS", "TW.YULB\tP", "IU.TATO\tP"])
  const cells = (item: { id: string }) =>
    row(page, item).locator("td").allTextContents()
  expect(await cells(NACB_P)).toEqual([
    "NACBZ",
    "P",
    clock(LIVE_T0 + 30.125),
    "▲",
    "0",
    "+0.21",
    "",
  ])
  expect(await cells(NACB_S)).toEqual([
    "NACBN",
    "S",
    clock(LIVE_T0 + 36.5),
    "?",
    "2",
    "−0.18",
    "",
  ])
  expect(await cells(YULB_P)).toEqual([
    "YULBZ",
    "P",
    clock(LIVE_T0 + 33.25),
    "▼",
    "4",
    "—",
    "",
  ])
  expect(await cells(TATO_P)).toEqual([
    "TATOZ",
    "P",
    clock(LIVE_T0 + 35),
    "?",
    "0",
    "−0.04",
    "",
  ])
  await expect(summary(page)).toHaveText("4 筆 · 3 站")
  await expect(picksSection(page).locator("[data-review-toggle]")).toHaveText(
    "3挑選4"
  )
  await expect(row(page, NACB_P)).toHaveAttribute("title", "TW.NACB..BHZ")
  // Automatic picks say how they were made and how sure the model was.
  await expect(row(page, NACB_S)).toHaveAttribute(
    "title",
    "TW.NACB..BHN · 自動 (AI 挑選 0.87)"
  )
  await expect(row(page, TATO_P)).toHaveAttribute(
    "title",
    "IU.TATO.00.BHZ · 自動 (STA/LTA —)"
  )
  const phaseColor = (item: { id: string }) =>
    row(page, item)
      .locator("td")
      .nth(1)
      .evaluate((node) => getComputedStyle(node).color)
  expect(await phaseColor(NACB_P)).toBe(await cssColor(page, "--phase-p"))
  expect(await phaseColor(NACB_S)).toBe(await cssColor(page, "--phase-s"))

  // Residuals of a stale origin are dimmed.
  const residual = row(page, NACB_P).locator("td").nth(5)
  expect(
    await residual.evaluate((node) => getComputedStyle(node).opacity)
  ).toBe("1")
  await pushEvent(
    page,
    event({ picks: PICKS, origin: LOCATED, origin_stale: true })
  )
  await expect
    .poll(() => residual.evaluate((node) => getComputedStyle(node).opacity))
    .toBe("0.5")
})

test("a row click centres the pick, selects its row and selects its marker", async ({
  page,
}) => {
  await openManual(page)
  await pushEvent(page, event({ picks: PICKS }))
  await showPicks(page)
  await row(page, YULB_P).click()
  await expect
    .poll(async () => {
      const shown = (await mainView(page))?.window
      return shown?.kind === "fixed" ? (shown.t0 + shown.t1) / 2 : null
    })
    .toBeCloseTo(YULB_P.time, 6)
  const window = (await mainView(page))?.window
  if (window?.kind !== "fixed") {
    throw new Error("wave window is not fixed")
  }
  expect(window.t1 - window.t0).toBeCloseTo(SPAN, 6)

  await expect(page.locator("[data-row][data-selected=true]")).toHaveCount(1)
  await expect(page.locator("[data-row='TW.YULB..BHZ']")).toHaveAttribute(
    "data-selected",
    "true"
  )
  await expect(row(page, YULB_P)).toHaveAttribute("data-active", "true")
  await expect(page.locator("[data-pick-row][data-active=true]")).toHaveCount(1)

  const marker = page.locator("[data-pick][data-selected=true]")
  await expect(marker).toHaveCount(1)
  await expect(marker).toHaveAttribute("data-pick", "P")
  await expect(marker).toHaveAttribute("data-pick-id", YULB_P.id)
  const plot = await page.locator("[data-pane=wave] [data-plot]").boundingBox()
  const mark = await marker.boundingBox()
  const label = await page.locator("[data-row='TW.YULB..BHZ']").boundingBox()
  if (!plot || !mark || !label) {
    throw new Error("missing wave geometry")
  }
  expect(Math.abs(mark.x - (plot.x + plot.width / 2))).toBeLessThan(3)
  expect(mark.y + mark.height / 2).toBeGreaterThan(label.y)
  expect(mark.y + mark.height / 2).toBeLessThan(label.y + label.height)

  // Hovering another row selects nothing: only a click moves the selection.
  await row(page, NACB_S).hover()
  await page.waitForTimeout(150)
  await expect(row(page, NACB_S)).toHaveAttribute("data-active", "false")
  await expect(row(page, YULB_P)).toHaveAttribute("data-active", "true")
  await expect(marker).toHaveAttribute("data-pick-id", YULB_P.id)
  await expect(page.locator("[data-pick][data-highlighted=true]")).toHaveCount(
    0
  )

  // The jump went on the history.
  await page.locator("[data-history-back]").click()
  await expect.poll(async () => (await mainView(page))?.window).toEqual(FIXED)
})

test("a pick on a station without a row adds that row when clicked", async ({
  page,
}) => {
  await openManual(page)
  const lone = pick("TW.HWAB..BHN", "S", LIVE_T0 + 40)
  await pushEvent(page, event({ picks: [lone] }))
  await showPicks(page)
  await row(page, lone).click()
  await expect
    .poll(async () => (await mainView(page))?.rows)
    .toEqual([...DEFAULT_ROWS, "TW.HWAB..BHN"])
  const window = (await mainView(page))?.window
  expect(
    window?.kind === "fixed" ? (window.t0 + window.t1) / 2 : null
  ).toBeCloseTo(lone.time, 6)
  await expect(row(page, lone)).toHaveAttribute("data-active", "true")
})

test("polarity and weight cells cycle, ✕ deletes, and undo / redo sit in the header", async ({
  page,
}) => {
  await openManual(page)
  await pushEvent(page, event({ picks: PICKS }))
  await showPicks(page)
  const polarity = (item: { id: string }) =>
    row(page, item).locator("[data-polarity]")
  const weight = (item: { id: string }) =>
    row(page, item).locator("[data-weight]")
  await expect(polarity(NACB_P)).toHaveAttribute(
    "title",
    "極性 ▲，點一下切換 ▲ ▼ ?"
  )
  await polarity(NACB_P).click()
  await polarity(NACB_S).click()
  await polarity(YULB_P).click()
  expect(await commandsOf(page, "set_polarity")).toEqual([
    { type: "set_polarity", id: NACB_P.id, polarity: "Down" },
    { type: "set_polarity", id: NACB_S.id, polarity: "Up" },
    { type: "set_polarity", id: YULB_P.id, polarity: "Unknown" },
  ])
  // The engine answered: the cells show the new values.
  await expect(polarity(NACB_P)).toHaveText("▼")
  await expect(polarity(NACB_S)).toHaveText("▲")
  await expect(polarity(YULB_P)).toHaveText("?")
  await expect(weight(NACB_S)).toHaveAttribute(
    "title",
    "權重 2，點一下切換 0–4"
  )
  await weight(NACB_P).click()
  await weight(YULB_P).click()
  expect(await commandsOf(page, "set_weight")).toEqual([
    { type: "set_weight", id: NACB_P.id, weight: 1 },
    { type: "set_weight", id: YULB_P.id, weight: 0 },
  ])
  await expect(weight(NACB_P)).toHaveText("1")
  // A control click does not jump the wave pane.
  expect((await mainView(page))?.window).toEqual(FIXED)

  const remove = row(page, YULB_P).locator("[data-pick-delete]")
  // 2 規模 sits above 3 挑選 in one column; folded, the rows are in view
  // without scrolling the inspector (WebKit's overlay scrollbar, shown for a
  // while after a scroll, would take the click at the row's right end).
  await page
    .locator("[data-review-section=magnitude] [data-review-toggle]")
    .click()
  await picksSection(page).locator("[data-review-toggle]").hover()
  await expect(remove).toBeHidden()
  await row(page, YULB_P).hover()
  await expect(remove).toBeVisible()
  await expect(remove).toHaveAttribute("title", "刪除挑選")
  await remove.click()
  expect(await commandsOf(page, "delete_pick")).toEqual([
    { type: "delete_pick", id: YULB_P.id },
  ])
  await expect(row(page, YULB_P)).toHaveCount(0)
  await expect(page.locator("[data-pick-row]")).toHaveCount(3)
  expect((await mainView(page))?.window).toEqual(FIXED)

  const header = picksBar(page)
  await expect(summary(page)).toHaveText("3 筆 · 2 站")
  await expect(header.locator("[data-action=undo]")).toHaveAttribute(
    "title",
    /復原.*Z/
  )
  await expect(header.locator("[data-action=redo]")).toHaveAttribute(
    "title",
    /重做.*Z/
  )
  // The mock engine only records undo and redo.
  await header.locator("[data-action=undo]").click()
  await header.locator("[data-action=redo]").click()
  await header.locator("[data-action=undo]").click()
  expect(await commandsOf(page, "undo")).toHaveLength(2)
  expect(await commandsOf(page, "redo")).toHaveLength(1)
})

test("auto-pick in the wave toolbar sends the wave rows and window on screen with the chosen method", async ({
  page,
}) => {
  await openManual(page)
  await pushEvent(page, event())
  await showPicks(page)
  const auto = page.locator("[data-wave-toolbar] [data-action=autopick]")
  const method = page.locator("[data-event-panel] [data-choice=method]")
  await expect(auto).toHaveText("自動挑選")
  await expect(auto).toHaveAttribute(
    "title",
    "用波形窗格目前的 8 列與畫面上的時間窗自動挑選"
  )
  await expect(method).toHaveText("AI 挑選")
  await auto.click()
  expect(await commandsOf(page, "auto_pick")).toEqual([
    {
      type: "auto_pick",
      method: "phasenet",
      channels: DEFAULT_ROWS.map(nslc),
      ...FILE,
    },
  ])

  await method.click()
  await page.locator("[data-choice-item=sta_lta]").click()
  await expect(method).toHaveAttribute("data-value", "sta_lta")
  await expect(method).toHaveText("STA/LTA")

  // Remove a wave row: auto-pick follows what is on screen.
  await removeRow(page, "TW.NACB..BHZ")
  await expect(auto).toHaveAttribute(
    "title",
    "用波形窗格目前的 7 列與畫面上的時間窗自動挑選"
  )
  await auto.click()
  expect((await commandsOf(page, "auto_pick")).at(-1)).toEqual({
    type: "auto_pick",
    method: "sta_lta",
    channels: DEFAULT_ROWS.filter((item) => item !== "TW.NACB..BHZ").map(nslc),
    ...FILE,
  })
})

// docs/DESIGN.md:247: the auto-pick method is remembered. It is the
// engine's `locate.method`, shared by every window and outliving them
// (docs/STATE.md P12). Only the manual window offers it
// (src/event/PicksSection.tsx); a new manual window starts from the stored
// method.
test("the auto-pick method is remembered across reloads", async ({ page }) => {
  await openManual(page)
  await showPicks(page)
  const method = page.locator("[data-event-panel] [data-choice=method]")
  await method.click()
  await page.locator("[data-choice-item=sta_lta]").click()
  await expect(method).toHaveAttribute("data-value", "sta_lta")
  expect(await settingsSent(page, "locate")).toEqual([{ method: "sta_lta" }])
  const saved = (await storedSettings(page)).locate
  expect(saved.method).toBe("sta_lta")

  // A new page starts a fresh mock engine; the shell sends it the store.
  await openManual(page)
  await showPicks(page)
  await expect(method).toHaveAttribute("data-value", "phasenet")
  await storeSettings(page, { type: "set", section: "locate", patch: saved })
  await expect(method).toHaveAttribute("data-value", "sta_lta")
})

test("auto-pick says why it cannot run without wave rows", async ({ page }) => {
  await openManual(page, { channels: ["TW.NACB..BHZ"] })
  await removeRow(page, "TW.NACB..BHZ")
  const auto = page.locator("[data-wave-toolbar] [data-action=autopick]")
  await expect(auto).toBeDisabled()
  // The reason is the tooltip of the disabled button's wrapper.
  await expect(
    page.locator("[data-wave-toolbar] span:has(> [data-action=autopick])")
  ).toHaveAttribute("title", "波形窗格沒有列：請先在左側「測站」加入波形")
})

test("an empty table says how to pick", async ({ page }) => {
  await openManual(page)
  await showPicks(page)
  await expect(page.locator("[data-picks-empty]")).toHaveText(
    "在波形上把游標移到到時處按 P 或 S，或用自動挑選。"
  )
  await expect(page.locator("[data-pick-table]")).toHaveCount(0)
  await expect(summary(page)).toHaveText("0 筆 · 0 站")
})

test("thirty picks scroll inside the table and the bar, the next section header and auto-pick stay on screen", async ({
  page,
}) => {
  await openManual(page)
  const many = Array.from({ length: 30 }, (_, index) =>
    pick(
      `TW.S${String(index).padStart(2, "0")}..BHZ`,
      index % 2 === 0 ? "P" : "S",
      LIVE_T0 + index,
      { weight: index % 5 }
    )
  )
  await pushEvent(page, event({ picks: many }))
  await showPicks(page)
  const table = page.locator("[data-pick-table]")
  const rows = table.locator("[data-pick-row]")
  await expect(rows).toHaveCount(30)
  expect(
    await table.evaluate((node) => node.scrollHeight > node.clientHeight + 1)
  ).toBe(true)
  // 2 規模 sits above 3 挑選 in one column: the user scrolls the inspector to
  // 3 挑選 first.
  await picksSection(page).evaluate((node) => {
    node.scrollIntoView({ block: "start" })
  })
  await expect(rows.first()).toBeInViewport()
  await expect(rows.last()).not.toBeInViewport()
  // The table scrolls by itself: its bar, the next section's header (4 定位)
  // and the toolbar's auto-pick stay where they are.
  for (const target of [
    picksBar(page).locator("[data-action=undo]"),
    page.locator("[data-review-section=locate] [data-review-toggle]"),
    page.locator("[data-wave-toolbar] [data-action=autopick]"),
  ]) {
    await expect(target).toBeInViewport()
  }
  await table.evaluate((node) => {
    node.scrollTop = node.scrollHeight
  })
  await expect(rows.last()).toBeInViewport()
})

for (const item of SIZES) {
  test(`pick table fits ${item.width} ${item.theme}`, async ({ page }) => {
    mkdirSync(shots, { recursive: true })
    await openManual(page, {
      width: item.width,
      height: item.height,
      theme: item.theme,
    })
    await pushEvent(page, event({ picks: PICKS, origin: LOCATED, dirty: true }))
    await showPicks(page)
    await expect(page.locator("[data-pick-row]")).toHaveCount(4)
    const cut = await page
      .locator("[data-pick-row] td, [data-pick-table] th")
      .evaluateAll((nodes) =>
        nodes.flatMap((node) =>
          node.scrollWidth > node.clientWidth + 1
            ? [node.textContent?.trim() ?? ""]
            : []
        )
      )
    expect(cut).toEqual([])
    await page.screenshot({ path: `${shots}/${item.width}-${item.theme}.png` })
    await assertLayout(page)
  })
}
