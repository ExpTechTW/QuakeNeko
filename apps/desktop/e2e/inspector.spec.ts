import { mkdirSync } from "node:fs"

import { expect, test, type Locator, type Page } from "@playwright/test"

import {
  BUSY,
  commandsOf,
  event,
  eventItem,
  LIVE_T0,
  LIVE_T1,
  notice,
  openApp,
  origin,
  pick,
  pushEvent,
  READY,
  shotsDir,
  SPOTS,
  type OpenOptions,
} from "./helpers-event.ts"
import { assertShellLayout } from "./helpers-shell.ts"

/**
 * The review inspector (src/panes/EventPane.tsx, docs/UI_REDESIGN.md 3.2):
 * the manual window's right column, four numbered sections in a fixed order
 * (1 摘要, 2 規模, 3 挑選, 4 定位) and the event lists under them, with no
 * tabs; one column that scrolls, at every window width
 * (src/panes/reviewLayout.ts).
 * The folds are the user's (`eventPanel.open`): no pick, location or job
 * result changes them, and neither unfolds the column. The one switch is
 * the user's own: starting 自動挑選 shows 地圖 on the left and 4 定位 in the
 * inspector (docs/UI_REDESIGN.md, decision 7).
 */

const shots = shotsDir("shots-inspector")

const SECTIONS = ["summary", "magnitude", "picks", "locate"] as const
type SectionId = (typeof SECTIONS)[number]

const PICKS = [
  pick("TW.NACB..BHZ", "P", LIVE_T0 + 12.345, { polarity: "up" }),
  pick("TW.NACB..BHN", "S", LIVE_T0 + 19.5, { weight: 2, source: "Automatic" }),
  pick("TW.YULB..BHZ", "P", LIVE_T0 + 14.2, { weight: 1 }),
  pick("IU.TATO.00.BHZ", "P", LIVE_T0 + 16.75, { source: "Automatic" }),
]

const MAGNITUDES = [
  { mag_type: "ML", value: 4.52, uncertainty: 0.18, n_used: 7 },
]

const LOCATED = event({
  picks: PICKS,
  prerequisites: READY,
  origin: origin(),
  magnitudes: MAGNITUDES,
})

/** A quiet moment, for steps that must change nothing. */
const settle = (page: Page) => page.waitForTimeout(400)

/**
 * The manual window with a file over the live frame's window (eight BHZ
 * rows) and its right column unfolded: it starts folded, and only the user
 * unfolds it.
 */
async function openManual(page: Page, options: OpenOptions = {}) {
  await openApp(page, {
    ...options,
    query: ["mode=manual", options.query].filter(Boolean).join("&"),
  })
  await expect(page.locator("[data-manual-empty]")).toBeVisible()
  const channels = SPOTS.slice(0, 8).map((item) => ({
    net: item.net,
    sta: item.sta,
    loc: item.loc,
    cha: "BHZ",
  }))
  await notice(page, {
    type: "mseed_loaded",
    mseed: {
      files: ["e2e.mseed"],
      channels,
      t0: LIVE_T0,
      t1: LIVE_T1,
      traces: channels.length,
    },
  })
  await expect(page.locator("[data-row='TW.NACB..BHZ']").first()).toBeVisible()
  const column = panel(page)
  await expect(column).toHaveAttribute("data-panel-collapsed", "true")
  await column.locator("[data-event-toggle]").click()
  await expect(column).toHaveAttribute("data-panel-collapsed", "false")
  await expect(inspector(page)).toBeVisible()
}

function panel(page: Page): Locator {
  return page.locator("[data-event-panel]")
}

function inspector(page: Page): Locator {
  return panel(page).locator("[data-review-inspector]")
}

function section(page: Page, id: SectionId): Locator {
  return panel(page).locator(`[data-review-section=${id}]`)
}

/** Folds or unfolds a section by its header, as the user does. */
async function toggle(page: Page, id: SectionId, open: boolean) {
  await section(page, id).locator("[data-review-toggle]").click()
  await expect(section(page, id)).toHaveAttribute(
    "data-open",
    open ? "true" : "false"
  )
}

/** Each section's `data-open`, in document order. */
async function folds(page: Page): Promise<Record<string, string | null>> {
  return panel(page)
    .locator("[data-review-section]")
    .evaluateAll((nodes) =>
      Object.fromEntries(
        nodes.map((node) => [
          node.getAttribute("data-review-section") ?? "",
          node.getAttribute("data-open"),
        ])
      )
    )
}

/** The sections' ids in document order. */
async function order(page: Page): Promise<string[]> {
  return panel(page)
    .locator("[data-review-section]")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getAttribute("data-review-section") ?? "")
    )
}

/** Each section's box on screen. */
async function boxes(
  page: Page
): Promise<Record<SectionId, { x: number; y: number; width: number }>> {
  const out: Partial<
    Record<SectionId, { x: number; y: number; width: number }>
  > = {}
  for (const id of SECTIONS) {
    const box = await section(page, id).boundingBox()
    if (!box) {
      throw new Error(`no box for ${id}`)
    }
    out[id] = { x: box.x, y: box.y, width: box.width }
  }
  return out as Record<SectionId, { x: number; y: number; width: number }>
}

test("the manual right column is the review inspector: four numbered sections in order, the event lists under them, no tabs", async ({
  page,
}) => {
  await openManual(page)
  const column = page.locator("[data-right-column]")
  await expect(column.locator("[role=tablist]")).toHaveCount(0)
  await expect(column.locator("[role=tab]")).toHaveCount(0)
  await expect(column.locator("[data-right-tab]")).toHaveCount(0)
  await expect(column.locator("[data-event-subtab]")).toHaveCount(0)

  expect(await order(page)).toEqual([...SECTIONS])
  await expect(
    panel(page).locator("[data-review-section] [data-review-toggle]")
  ).toHaveText(["1摘要", "2規模", "3挑選0", "4定位"])
  expect(await folds(page)).toEqual({
    summary: "true",
    picks: "true",
    locate: "true",
    magnitude: "true",
  })
  // The event lists follow 4 定位, unnumbered, at the bottom of the column;
  // they start folded.
  const lists = panel(page).locator("[data-review-events]")
  await expect(lists.locator("[data-review-toggle]")).toHaveText("事件清單")
  await expect(lists).toHaveAttribute("data-open", "false")
  expect(
    await section(page, "locate").evaluate((node) => {
      const after = document.querySelector("[data-review-events]")
      return after !== null
        ? Boolean(
            node.compareDocumentPosition(after) &
            Node.DOCUMENT_POSITION_FOLLOWING
          )
        : false
    })
  ).toBe(true)
  await lists.locator("[data-review-toggle]").click()
  await expect(lists).toHaveAttribute("data-open", "true")
  await expect(lists.locator("[data-section=detected]")).toBeVisible()
  // Below the sections' scrolling, at the column's foot.
  const foot = await lists.boundingBox()
  const whole = await column.boundingBox()
  expect(
    Math.abs(
      (foot?.y ?? 0) +
        (foot?.height ?? 0) -
        ((whole?.y ?? 0) + (whole?.height ?? 0))
    )
  ).toBeLessThan(2)

  // Before a location: what each section still needs.
  await expect(section(page, "summary")).toContainText("尚未定位")
  await expect(
    section(page, "picks").locator("[data-picks-empty]")
  ).toBeVisible()
  await expect(
    section(page, "locate").locator("[data-choice=model]")
  ).toBeVisible()
  const relocate = section(page, "locate").locator("[data-action=relocate]")
  await expect(relocate).toHaveText("重新定位")
  await expect(relocate).toBeDisabled()
  const compute = section(page, "magnitude").locator(
    "[data-action=compute-magnitudes]"
  )
  await expect(compute).toHaveText("計算規模")
  await expect(compute).toBeDisabled()
  await expect(compute).toHaveAttribute("title", "請先定位")

  // Located: 1 摘要 has the magnitude, quality, depth, RMS, GAP and P/S
  // counts; 2 規模 the magnitudes; 3 挑選 the table; 4 定位 the details.
  await pushEvent(page, LOCATED)
  const summary = section(page, "summary").locator("[data-origin-hero]")
  await expect(summary).toContainText("ML4.5")
  await expect(summary).toContainText("B (AB)")
  await expect(summary).toContainText("14.6 km")
  await expect(summary).toContainText("0.140 s")
  await expect(summary).toContainText("GAP 142°")
  await expect(summary).toContainText("7P / 5S")
  await expect(
    section(page, "picks").locator("[data-review-toggle]")
  ).toHaveText("3挑選4")
  await expect(section(page, "picks").locator("[data-pick-row]")).toHaveCount(4)
  await expect(
    section(page, "picks").locator("[data-action=undo]")
  ).toBeVisible()
  await expect(section(page, "locate").locator("[data-origin]")).toBeVisible()
  await expect(
    section(page, "magnitude").locator("[data-magnitudes] [data-magnitude]")
  ).toHaveCount(1)
  expect(await folds(page)).toEqual({
    summary: "true",
    picks: "true",
    locate: "true",
    magnitude: "true",
  })

  // 重新定位 and 計算規模 send their commands.
  const before = (await commandsOf(page, "locate")).length
  await expect(relocate).toBeEnabled()
  await relocate.click()
  await expect
    .poll(async () => (await commandsOf(page, "locate")).length)
    .toBe(before + 1)
  expect((await commandsOf(page, "locate")).at(-1)).toEqual({
    type: "locate",
    model: "taiwan_h14_1d",
    station_terms: true,
  })
  await expect(compute).toBeEnabled()
  await compute.click()
  await expect
    .poll(() => commandsOf(page, "compute_magnitudes"))
    .toEqual([{ type: "compute_magnitudes" }])
})

/**
 * The inspector is one column: the four sections at one x and one width,
 * stacked in order, and the right column at the stored width.
 */
async function assertOneColumn(page: Page, storedWidth: number) {
  const box = await boxes(page)
  for (const id of SECTIONS) {
    expect(box[id].x).toBe(box.summary.x)
    expect(box[id].width).toBe(box.summary.width)
  }
  expect(box.summary.y).toBeLessThan(box.magnitude.y)
  expect(box.magnitude.y).toBeLessThan(box.picks.y)
  expect(box.picks.y).toBeLessThan(box.locate.y)
  expect(await order(page)).toEqual([...SECTIONS])
  expect(
    (await page.locator("[data-right-column]").boundingBox())?.width ?? 0
  ).toBe(storedWidth)
}

test("one column at 1920 px and at 1280 (1 摘要, 2 規模, 3 挑選, 4 定位 stacked), at the stored width, following the window", async ({
  page,
}) => {
  await openManual(page, { size: { width: 1920, height: 1080 } })
  await pushEvent(page, LOCATED)
  // The stored width (the default 340) at every window width: no wider
  // minimum on a wide window.
  await assertOneColumn(page, 340)
  await assertShellLayout(page)

  // The window narrows: still one column at the stored width.
  await page.setViewportSize({ width: 1280, height: 800 })
  await assertOneColumn(page, 340)
  await assertShellLayout(page)

  // And back.
  await page.setViewportSize({ width: 1920, height: 1080 })
  await assertOneColumn(page, 340)
  await assertShellLayout(page)
})

test("a first pick unfolds neither a folded section nor the folded column", async ({
  page,
}) => {
  await openManual(page)
  await toggle(page, "picks", false)
  await toggle(page, "locate", false)
  await pushEvent(page, event({ picks: PICKS.slice(0, 1) }))
  await settle(page)
  expect(await folds(page)).toEqual({
    summary: "true",
    picks: "false",
    locate: "false",
    magnitude: "true",
  })

  // The column too: folded by the user, it stays folded through new picks.
  await panel(page).locator("[data-event-toggle]").click()
  await expect(panel(page)).toHaveAttribute("data-panel-collapsed", "true")
  await pushEvent(page, event())
  await pushEvent(page, event({ picks: PICKS.slice(0, 1) }))
  await pushEvent(page, event({ picks: PICKS }))
  await settle(page)
  await expect(panel(page)).toHaveAttribute("data-panel-collapsed", "true")

  // Unfolded again, the sections are as the user left them.
  await panel(page).locator("[data-event-toggle]").click()
  await expect(panel(page)).toHaveAttribute("data-panel-collapsed", "false")
  expect(await folds(page)).toEqual({
    summary: "true",
    picks: "false",
    locate: "false",
    magnitude: "true",
  })
  await toggle(page, "picks", true)
  await expect(section(page, "picks").locator("[data-pick-row]")).toHaveCount(4)
})

test("finishing a location switches nothing in the inspector or the left column", async ({
  page,
}) => {
  await openManual(page)
  await toggle(page, "magnitude", false)
  await pushEvent(page, event({ picks: PICKS, prerequisites: READY }))
  await pushEvent(
    page,
    event({ picks: PICKS, prerequisites: READY, pending: "locating" })
  )
  await expect(panel(page).locator("[data-auto-locate-status]")).toBeVisible()
  const shape = async () => ({
    folds: await folds(page),
    order: await order(page),
    collapsed: await panel(page).getAttribute("data-panel-collapsed"),
    tabs: await panel(page).locator("[role=tab]").count(),
    // The left column stays open on 資料, the review desk's first tab: no
    // switch to 地圖.
    left: await page
      .locator("[data-left-panel]")
      .getAttribute("data-panel-collapsed"),
    leftTab: await page
      .locator("[data-left-panel] [data-tab][aria-selected=true]")
      .getAttribute("data-tab"),
    maps: await page.locator("[data-map]").count(),
  })
  const expected = {
    folds: {
      summary: "true",
      picks: "true",
      locate: "true",
      magnitude: "false",
    },
    order: [...SECTIONS],
    collapsed: "false",
    tabs: 0,
    left: "false",
    leftTab: "data",
    maps: 0,
  }
  expect(await shape()).toEqual(expected)

  // The location lands, then its magnitudes: the content fills in, the
  // sections stay where and as they were (no switch to an overview).
  await pushEvent(page, event({ ...LOCATED, magnitudes: [] }))
  await expect(
    section(page, "summary").locator("[data-origin-hero]")
  ).toBeVisible()
  await expect(panel(page).locator("[data-auto-locate-status]")).toHaveCount(0)
  await settle(page)
  expect(await shape()).toEqual(expected)
  await pushEvent(page, LOCATED)
  await settle(page)
  expect(await shape()).toEqual(expected)
  await expect(section(page, "summary")).toContainText("ML4.5")
})

/** The left panel's fold and selected tab. */
async function leftPanel(page: Page) {
  const left = page.locator("[data-left-panel]")
  return {
    collapsed: await left.getAttribute("data-panel-collapsed"),
    tab: await left
      .locator("[data-tab][aria-selected=true]")
      .getAttribute("data-tab", { timeout: 1000 })
      .catch(() => null),
  }
}

/** The event lists' fold, at the foot of the inspector. */
function listsOpen(page: Page): Promise<string | null> {
  return panel(page).locator("[data-review-events]").getAttribute("data-open")
}

/**
 * Whether the section shows inside the inspector's scrolling area: its
 * header wholly, and of the section as much as the area can hold.
 */
function inScrollView(page: Page, id: SectionId): Promise<boolean> {
  return section(page, id).evaluate((node) => {
    const scroller = node.closest("[data-scroll]")
    const header = node.querySelector("h3")
    if (!scroller || !header) {
      return false
    }
    const view = scroller.getBoundingClientRect()
    const box = node.getBoundingClientRect()
    const head = header.getBoundingClientRect()
    const shown =
      Math.min(box.bottom, view.bottom) - Math.max(box.top, view.top)
    return (
      head.top >= view.top - 1 &&
      head.bottom <= view.bottom + 1 &&
      shown >= Math.min(box.height, view.height) - 1
    )
  })
}

/** Thirty AI picks over thirty stations: no manual pick, so no confirmation. */
const AI_PICKS = Array.from({ length: 30 }, (_, index) =>
  pick(
    `TW.S${String(index).padStart(2, "0")}..BHZ`,
    index % 2 === 0 ? "P" : "S",
    LIVE_T0 + index,
    { source: "Automatic", method: "auto" }
  )
)

/** Ten more workspace events: the event lists fill their 40% of the column. */
const MORE_EVENTS = Array.from({ length: 10 }, (_, index) =>
  eventItem(`e${index + 2}`, index + 2, { n_picks: 2, n_stations: 1 })
)

/** The current event with the AI picks and the workspace's other events. */
function aiEvent(extra: Parameters<typeof event>[0] = {}) {
  return event({
    picks: AI_PICKS,
    prerequisites: READY,
    events: MORE_EVENTS,
    ...extra,
  })
}

/**
 * The review desk on 資料 with a tall inspector: 1 摘要 and 3 挑選 open with
 * thirty picks, 2 規模 and 4 定位 folded, the event lists open at the foot,
 * so 4 定位 sits below the sections' scrolling area.
 */
async function tallInspector(
  page: Page,
  size: { width: number; height: number }
) {
  await openManual(page, { size })
  await pushEvent(page, aiEvent({ origin: origin(), magnitudes: MAGNITUDES }))
  await expect(section(page, "picks").locator("[data-pick-row]")).toHaveCount(
    30
  )
  await toggle(page, "locate", false)
  await toggle(page, "magnitude", false)
  const lists = panel(page).locator("[data-review-events]")
  await lists.locator("[data-review-toggle]").click()
  await expect(lists).toHaveAttribute("data-open", "true")
  expect(await leftPanel(page)).toEqual({ collapsed: "false", tab: "data" })
  expect(await inScrollView(page, "locate")).toBe(false)
}

const AUTO_PICK = "[data-wave-toolbar] [data-action=autopick]"

for (const size of [
  { width: 1280, height: 800 },
  { width: 1920, height: 1080 },
]) {
  test(`自動挑選 at ${size.width} px shows 地圖 on the left and 4 定位 in the inspector as it is sent`, async ({
    page,
  }) => {
    await tallInspector(page, size)
    expect(await commandsOf(page, "auto_pick")).toEqual([])

    await page.locator(AUTO_PICK).click()
    await expect
      .poll(async () => (await commandsOf(page, "auto_pick")).length)
      .toBe(1)
    // The engine has not answered (the mock only records the job): the
    // switch came with the command.
    await expect
      .poll(() => leftPanel(page))
      .toEqual({ collapsed: "false", tab: "map" })
    await expect(page.locator("[data-left-panel] [data-map]")).toBeVisible()
    await expect(panel(page)).toHaveAttribute("data-panel-collapsed", "false")
    // 4 定位 opens and scrolls into view in the one column; the other
    // sections and the event lists stay as the user left them.
    expect(await folds(page)).toEqual({
      summary: "true",
      picks: "true",
      locate: "true",
      magnitude: "false",
    })
    expect(await listsOpen(page)).toBe("true")
    await expect.poll(() => inScrollView(page, "locate")).toBe(true)
    await assertOneColumn(page, 340)
    await assertShellLayout(page)

    // The user goes back to 資料 and folds 4 定位; the job's picks land and
    // the location runs: neither switches anything.
    await page.locator("[data-left-panel] [data-tab=data]").click()
    await toggle(page, "locate", false)
    await pushEvent(page, aiEvent({ pending: "locating" }))
    await pushEvent(page, aiEvent({ origin: origin(), magnitudes: MAGNITUDES }))
    await settle(page)
    expect(await leftPanel(page)).toEqual({ collapsed: "false", tab: "data" })
    expect(await folds(page)).toEqual({
      summary: "true",
      picks: "true",
      locate: "false",
      magnitude: "false",
    })
  })
}

test("自動挑選 unfolds a folded left panel and inspector, also through the manual-pick confirmation", async ({
  page,
}) => {
  await tallInspector(page, { width: 1920, height: 1080 })
  // A manual pick: 自動挑選 asks first.
  await pushEvent(
    page,
    aiEvent({
      picks: [...AI_PICKS, pick("TW.NACB..BHZ", "P", LIVE_T0 + 12.345)],
      origin: origin(),
    })
  )
  await page.locator("[data-left-panel] [data-panel-toggle]").click()
  await panel(page).locator("[data-event-toggle]").click()
  await expect(page.locator("[data-left-panel]")).toHaveAttribute(
    "data-panel-collapsed",
    "true"
  )
  await expect(panel(page)).toHaveAttribute("data-panel-collapsed", "true")

  await page.locator(AUTO_PICK).click()
  const dialog = page.getByRole("dialog", { name: "清除手動挑選並自動挑選" })
  await expect(dialog).toBeVisible()
  // Cancelled: nothing sent, nothing switched.
  await dialog.locator("[data-confirm=cancel]").click()
  await settle(page)
  expect(await commandsOf(page, "auto_pick")).toEqual([])
  await expect(page.locator("[data-left-panel]")).toHaveAttribute(
    "data-panel-collapsed",
    "true"
  )
  await expect(panel(page)).toHaveAttribute("data-panel-collapsed", "true")

  // Confirmed: the auto-pick goes, and the desk switches.
  await page.locator(AUTO_PICK).click()
  await page.locator("[data-confirm=autopick]").click()
  await expect
    .poll(async () => (await commandsOf(page, "auto_pick")).length)
    .toBe(1)
  await expect
    .poll(() => leftPanel(page))
    .toEqual({ collapsed: "false", tab: "map" })
  await expect(panel(page)).toHaveAttribute("data-panel-collapsed", "false")
  expect(await folds(page)).toEqual({
    summary: "true",
    picks: "true",
    locate: "true",
    magnitude: "false",
  })
  expect(await listsOpen(page)).toBe("true")
  await expect.poll(() => inScrollView(page, "locate")).toBe(true)
})

test("a pick edit after the location shows ⚠ 挑選已變更 in 4 定位, beside 重新定位", async ({
  page,
}) => {
  await openManual(page)
  await pushEvent(page, LOCATED)
  const locate = section(page, "locate")
  const banner = locate.locator("[data-stale=origin]")
  await expect(
    section(page, "summary").locator("[data-origin-hero]")
  ).toHaveAttribute("data-stale", "false")
  await expect(banner).toHaveCount(0)

  // The user changes a pick's weight in 3 挑選.
  const row = panel(page).locator(
    "[data-pick-row][data-station='TW.NACB'][data-phase=P]"
  )
  await row.locator("[data-weight]").click()
  await expect
    .poll(async () => (await commandsOf(page, "set_weight")).length)
    .toBe(1)
  await expect(banner).toContainText("挑選已變更，結果可能過時")
  // Only there: 1 摘要's origin card dims, without a banner of its own.
  await expect(
    section(page, "summary").locator("[data-stale=origin]")
  ).toHaveCount(0)
  await expect(
    section(page, "summary").locator("[data-origin-hero]")
  ).toHaveAttribute("data-stale", "true")
  await expect(locate.locator("[data-action=relocate]")).toBeVisible()
  // The edit moved no section.
  expect(await folds(page)).toEqual({
    summary: "true",
    picks: "true",
    locate: "true",
    magnitude: "true",
  })
})

test("加入全球測站 in 2 規模: refused with the engine's reason, sent, running in the job bar, then its note; 4 定位 offers it after a global location", async ({
  page,
}) => {
  await openManual(page)
  const button = section(page, "magnitude").locator(
    "[data-action=add-global-stations]"
  )
  const offer = section(page, "locate").locator("[data-global-stations-offer]")

  // Before a location: refused, the tooltip says why, and nothing is offered.
  await pushEvent(page, event({ picks: PICKS, prerequisites: READY }))
  await expect(button).toBeVisible()
  await expect(button).toContainText("加入全球測站")
  await expect(button).toBeDisabled()
  await expect(button).toHaveAttribute("title", "請先定位")
  await expect(offer).toHaveCount(0)

  // Located in a global table: it runs, and 4 定位 offers it too.
  const global = { block: null, suggested: true }
  await pushEvent(page, event({ ...LOCATED, global_stations: global }))
  await expect(button).toBeEnabled()
  await expect(button).toHaveAttribute("title", /IU、II、IC、CU、GT/)
  await expect(offer).toContainText("以全球走時表定位")
  await expect(offer.locator("[data-action=add-global-stations]")).toBeEnabled()
  await button.click()
  await expect
    .poll(async () => (await commandsOf(page, "add_global_stations")).length)
    .toBe(1)
  expect(await commandsOf(page, "auto_pick")).toEqual([])
  expect(await commandsOf(page, "locate")).toEqual([])

  // While it fetches: a spinner, the job bar counts stations, and no
  // 定位中 banner.
  await pushEvent(
    page,
    event({
      ...LOCATED,
      pending: "global_stations",
      progress: { stage: "global_adding", done: 6, total: 24, rows: [] },
      prerequisites: { locate: BUSY, autopick: BUSY, magnitudes: BUSY },
      global_stations: { block: BUSY, suggested: true },
    })
  )
  await expect(button).toHaveAttribute("data-running", "")
  await expect(button).toBeDisabled()
  await expect(page.locator("[data-job-stage]")).toContainText("加入全球測站")
  await expect(page.locator("[data-job-count]")).toContainText("6 / 24 站")
  await expect(page.locator("[data-auto-locate-status]")).toHaveCount(0)

  // Done: the note, and every station listed is in the scope now.
  await pushEvent(
    page,
    event({
      ...LOCATED,
      message: {
        key: "event.global_stations_added",
        args: { count: "24", min: "2", max: "98", bins: "11", of: "12" },
      },
      global_stations: {
        block: { key: "event.global_stations_all_in_scope", args: {} },
        suggested: true,
      },
    })
  )
  await expect(inspector(page)).toContainText(
    "已加入 24 個全球測站（2°–98°），方位涵蓋 11/12"
  )
  await expect(button).not.toHaveAttribute("data-running", "")
  await expect(button).toBeDisabled()
  await expect(button).toHaveAttribute("title", "找到的全球測站都已在範圍內")
  await expect(offer).toHaveCount(0)

  // A desk of imported files without an FDSN source.
  await pushEvent(
    page,
    event({
      ...LOCATED,
      global_stations: {
        block: { key: "event.global_stations_no_fdsn", args: {} },
        suggested: false,
      },
    })
  )
  await expect(button).toBeDisabled()
  await expect(button).toHaveAttribute("title", /沒有可查詢的 FDSN 測站服務/)
  expect(await commandsOf(page, "add_global_stations")).toHaveLength(1)
})

for (const width of [1280, 1680, 1920]) {
  for (const theme of ["dark", "light"] as const) {
    test(`the inspector fits ${width} ${theme}`, async ({ page }) => {
      mkdirSync(shots, { recursive: true })
      const height = width === 1280 ? 800 : width === 1680 ? 1050 : 1080
      await openManual(page, { size: { width, height }, theme })
      await pushEvent(
        page,
        event({
          ...LOCATED,
          dirty: true,
          origin_stale: true,
          magnitudes_stale: true,
          events: [eventItem("e2", 2, { n_picks: 2, n_stations: 1 })],
          message: {
            key: "event.auto_result",
            args: { events: "2", associated: "4", unassociated: "3" },
          },
        })
      )
      // One column at every width.
      await assertOneColumn(page, 340)
      await expect(
        section(page, "locate").locator("[data-stale=origin]")
      ).toBeVisible()
      await page.screenshot({ path: `${shots}/${width}-${theme}.png` })
      await assertShellLayout(page)
      // With the event lists unfolded at the foot of the column.
      const lists = panel(page).locator("[data-review-events]")
      await lists.locator("[data-review-toggle]").click()
      await expect(lists).toHaveAttribute("data-open", "true")
      await expect(
        lists.locator("[data-review-event-list] [data-event-row]")
      ).toHaveCount(2)
      await page.screenshot({ path: `${shots}/${width}-${theme}-lists.png` })
      await assertShellLayout(page)
    })
  }
}
