import { expect, test, type Page } from "@playwright/test"

import type { MockEngine, Station } from "../src/engine/client.ts"
import { formatValue } from "../src/wave/interact.ts"
import {
  assertWaveLayout,
  BHZ,
  buildFrame,
  columnMid,
  eventView,
  kinds,
  openToolbarMenu,
  openWave,
  pick,
  PLOT,
  plotBox,
  pushEvent,
  pushFrame,
  pushStations,
  rowKeys,
  rowMidY,
  selectedRows,
  sent,
  shownWindow,
  timeAt,
  toolbarControl,
  toolbarMoved,
  viewportSpec,
  xAt,
} from "./helpers-wave.ts"
import {
  seedStore,
  settingsSent,
  storedSettings,
  storeSettings,
} from "./helpers-prefs.ts"

// docs/DESIGN.md, "Wave pane": rows, selection, the view / filter / sort
// controls, the row menu, the crosshair and the status-bar readout.

/**
 * Synthetic rows over `[0, span]` on a fixed window of that span, in the
 * live window or, with `manual`, in the manual window (where picks are made).
 */
async function openFixed(page: Page, span: number, cols = 400, manual = false) {
  await openWave(page, {
    query: `&fixed&span=${span}`,
    manual: manual ? { t0: 0, t1: span } : undefined,
  })
  await pushFrame(page, buildFrame({ t0: 0, t1: span, cols, rows: BHZ }))
  await expect
    .poll(async () => shownWindow(page))
    .toEqual({
      kind: "fixed",
      t0: 0,
      t1: span,
    })
}

/** Clicks the plot on row `index`, with modifiers. */
async function clickRow(
  page: Page,
  index: number,
  modifiers: ("Meta" | "Shift")[] = []
) {
  const plot = await plotBox(page)
  const y = (await rowMidY(page, index)) - plot.y
  await page.locator(PLOT).click({
    position: { x: plot.width * 0.5, y },
    modifiers,
  })
}

/** Records the channels the page opens helicorder windows for. */
async function recordHelicorderWindows(page: Page) {
  await page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine & { heliWindows?: string[] }
    const opened: string[] = []
    engine.heliWindows = opened
    engine.openHelicorderWindow = (nslc?: string) => {
      opened.push(nslc ?? "")
      return Promise.resolve()
    }
  })
}

async function heliWindows(page: Page): Promise<string[]> {
  return page.evaluate(
    () =>
      (window.__QN_ENGINE as MockEngine & { heliWindows?: string[] })
        .heliWindows ?? []
  )
}

async function closeMenus(page: Page) {
  for (let i = 0; i < 3; i += 1) {
    if ((await page.locator('[role="menu"]').count()) === 0) {
      return
    }
    await page.keyboard.press("Escape")
    await page.waitForTimeout(100)
  }
  await expect(page.locator('[role="menu"]')).toHaveCount(0)
}

const ORDERED = [
  "TW.KMNB..BHZ",
  "TW.NACB..BHZ",
  "TW.SSLB..BHZ",
  "IU.TATO.00.BHZ",
  "TW.TPUB..BHZ",
  "TW.TWGB..BHZ",
  "TW.YHNB..BHZ",
  "TW.YULB..BHZ",
]

// docs/DESIGN.md, "Wave pane": a live row whose data stopped, older than the
// monitor's live grace window (180 s), says so at its right end.
test("a live row whose data stopped says for how long at its right end; ordinary latency and the manual window do not", async ({
  page,
}) => {
  await openFixed(page, 60)
  const lagged = (latencies: (number | null)[]) =>
    buildFrame({
      t0: 0,
      t1: 60,
      rows: BHZ.map((label, i) => ({ label, latencyS: latencies[i] ?? null })),
    })
  // 75 s is ordinary SeedLink latency for these stations; 180 s is the edge.
  await pushFrame(page, lagged([242.4, 75, null, 180]))
  const stopped = page.locator("[data-row-stopped]")
  await expect(stopped).toHaveCount(1)
  await expect(stopped).toHaveAttribute("data-row-stopped", "242")
  await expect(stopped).toHaveText("Delayed 242 s")
  const plot = await plotBox(page)
  const box = await stopped.boundingBox()
  expect(box).not.toBeNull()
  if (box) {
    expect(plot.x + plot.width - (box.x + box.width)).toBeLessThan(12)
    expect(
      Math.abs(box.y + box.height / 2 - (await rowMidY(page, 0)))
    ).toBeLessThan(2)
  }
  await assertWaveLayout(page)
  // Data again: the mark goes.
  await pushFrame(page, lagged([3, 75, null, 180]))
  await expect(stopped).toHaveCount(0)
})

test("the manual window never marks a row as stopped", async ({ page }) => {
  await openFixed(page, 60, 400, true)
  await pushFrame(
    page,
    buildFrame({
      t0: 0,
      t1: 60,
      rows: BHZ.map((label) => ({ label, latencyS: 3600 })),
    })
  )
  await expect(page.locator("[data-row='TW.KMNB..BHZ']")).toBeVisible()
  await page.waitForTimeout(200)
  await expect(page.locator("[data-row-stopped]")).toHaveCount(0)
})

// e895d88: the second line (rate and scale) always shows, and removing a row
// moved from a ✕ on the label to the row menu.
test("row labels: station and channel, a second line with rate and scale, accent when selected", async ({
  page,
}) => {
  await openWave(page)
  const column = page.locator("[data-row-column]")
  expect(Math.round((await column.boundingBox())?.width ?? 0)).toBe(112)
  const row = page.locator("[data-row='TW.NACB..BHZ']")
  const station = row.locator("[data-row-station]")
  const channel = row.locator("[data-row-channel]")
  await expect(station).toHaveText("NACB")
  await expect(channel).toHaveText("BHZ")
  expect(
    (
      await station.evaluate((el) => getComputedStyle(el).fontFamily)
    ).toLowerCase()
  ).toMatch(/mono|menlo/)
  // Readable text is --muted-foreground; --dim is for ticks and disabled.
  await expect(channel).toHaveCSS("color", "rgb(124, 135, 146)")
  const stationBox = await station.boundingBox()
  const channelBox = await channel.boundingBox()
  expect(Math.abs((stationBox?.y ?? 0) - (channelBox?.y ?? 99))).toBeLessThan(3)
  await expect(row).toHaveAttribute(
    "title",
    "Click to select (⌘ adds, ⇧ extends); double-click shows it in the helicorder; right-click for more"
  )

  const meta = row.locator("[data-row-meta]")
  await expect(meta).toBeVisible()
  await expect(meta).toHaveText("20 Hz")
  // The scale always shows with its unit (docs/CHARTS.md 2.2): on a line of
  // its own in a row this tall, whole.
  const scale = row.locator("[data-row-scale]")
  await expect(scale).toBeVisible()
  await expect(scale).toHaveText(/^±\d+(\.\d)?k counts$/)
  expect(
    await scale.evaluate((el) => el.scrollWidth - el.clientWidth)
  ).toBeLessThanOrEqual(0)
  await row.hover()
  await expect(row.locator("[data-row-remove]")).toHaveCount(0)
  await page.mouse.move(5, 5)

  await expect(row).toHaveCSS("background-color", "rgba(0, 0, 0, 0)")
  await row.click()
  await page.mouse.move(5, 5)
  await expect(row).toHaveAttribute("data-selected", "true")
  const accent = row.locator("[data-row-accent]")
  await expect(accent).toBeVisible()
  expect((await accent.boundingBox())?.width).toBeCloseTo(2, 0)
  await expect(accent).toHaveCSS("background-color", "rgb(229, 162, 58)")
  await expect(row).toHaveCSS("background-color", "rgb(23, 27, 32)")
  await expect(meta).toBeVisible()
  await expect(page.locator("[data-row-accent]")).toHaveCount(1)
})

test("clicks select rows: plain, ⌘ toggles, ⇧ extends; ↑ ↓ step, ⌘A all, Esc clears", async ({
  page,
}) => {
  await openWave(page)
  await clickRow(page, 2)
  expect(await selectedRows(page)).toEqual([BHZ[2]])
  await clickRow(page, 4, ["Meta"])
  expect(await selectedRows(page)).toEqual([BHZ[2], BHZ[4]])
  await clickRow(page, 2, ["Meta"])
  expect(await selectedRows(page)).toEqual([BHZ[4]])
  await clickRow(page, 4)
  await clickRow(page, 6, ["Shift"])
  expect(await selectedRows(page)).toEqual([BHZ[4], BHZ[5], BHZ[6]])
  await clickRow(page, 3, ["Shift"])
  expect(await selectedRows(page)).toEqual([BHZ[3], BHZ[4]])

  const label = (index: number) => page.locator("[data-row]").nth(index)
  await label(0).click()
  expect(await selectedRows(page)).toEqual([BHZ[0]])
  await label(1).click({ modifiers: ["Meta"] })
  expect(await selectedRows(page)).toEqual([BHZ[0], BHZ[1]])
  await label(3).click({ modifiers: ["Shift"] })
  expect(await selectedRows(page)).toEqual([BHZ[1], BHZ[2], BHZ[3]])

  await page.keyboard.press("Escape")
  await expect(page.locator("[data-row][data-selected='true']")).toHaveCount(0)
  await page.keyboard.press("ArrowDown")
  expect(await selectedRows(page)).toEqual([BHZ[0]])
  await page.keyboard.press("ArrowDown")
  expect(await selectedRows(page)).toEqual([BHZ[1]])
  await page.keyboard.press("ArrowUp")
  await page.keyboard.press("ArrowUp")
  expect(await selectedRows(page)).toEqual([BHZ[0]])
  await page.keyboard.press("Escape")
  await page.keyboard.press("ArrowUp")
  expect(await selectedRows(page)).toEqual([BHZ[7]])
  await page.keyboard.press("ArrowDown")
  expect(await selectedRows(page)).toEqual([BHZ[7]])
  await page.keyboard.press("Meta+a")
  expect(await selectedRows(page)).toEqual(BHZ)
  await page.keyboard.press("Escape")
  expect(await selectedRows(page)).toEqual([])
  // Selecting is not navigating (the live window opens on 10 minutes).
  expect(await shownWindow(page)).toEqual({ kind: "live", span_s: 600 })
})

// c269eb2: W S G O switch every row when none is selected, so they are never
// disabled while there are rows; with a selection they act on it.
test("W S G O set the view of every row, or of the selected rows; mixed presses none", async ({
  page,
}) => {
  await openWave(page)
  const button = (kind: string) => page.locator(`[data-view-kind=${kind}]`)
  const all = ["wave", "spectra", "spectrogram", "particle_motion"]
  await expect(page.locator("[data-view-kinds] [data-view-kind]")).toHaveText([
    "W",
    "S",
    "G",
    "O",
  ])
  for (const kind of all) {
    await expect(button(kind)).toBeEnabled()
  }
  await expect(button("wave")).toHaveAttribute("aria-pressed", "true")
  const why = page.locator("[data-view-kinds]").locator("xpath=..")
  await expect(why).not.toHaveAttribute("title")
  await expect(page.locator("[data-view-scope]")).toHaveAttribute(
    "data-view-scope",
    "all"
  )

  // Without a selection the buttons and the keys act on every row.
  await button("spectra").click()
  await expect.poll(() => kinds(page)).toEqual(Array(8).fill("spectra"))
  await page.locator("[data-row]").nth(5).hover()
  for (const [key, kind] of [
    ["g", "spectrogram"],
    ["o", "particle_motion"],
    [",", "wave"],
  ] as const) {
    await page.keyboard.press(key)
    await expect.poll(() => kinds(page)).toEqual(Array(8).fill(kind))
  }

  await page.locator("[data-row]").nth(0).click()
  await page
    .locator("[data-row]")
    .nth(1)
    .click({ modifiers: ["Meta"] })
  await expect(button("wave")).toHaveAttribute("aria-pressed", "true")
  await expect(why).not.toHaveAttribute("title")
  await expect(button("wave")).toHaveAttribute("title", "Wave (W)")
  await expect(button("spectra")).toHaveAttribute("title", "Spectra (.)")
  await expect(button("spectrogram")).toHaveAttribute(
    "title",
    "Spectrogram (G)"
  )
  await expect(button("particle_motion")).toHaveAttribute(
    "title",
    "Particle motion (O)"
  )

  await button("spectrogram").click()
  await expect
    .poll(() => kinds(page))
    .toEqual(["spectrogram", "spectrogram", ...Array(6).fill("wave")])
  await expect(button("spectrogram")).toHaveAttribute("aria-pressed", "true")
  await expect(button("wave")).toHaveAttribute("aria-pressed", "false")

  await page
    .locator("[data-row]")
    .nth(2)
    .click({ modifiers: ["Meta"] })
  await expect(page.locator("[data-view-kinds]")).toHaveAttribute(
    "data-mixed",
    "true"
  )
  for (const kind of all) {
    await expect(button(kind)).toHaveAttribute("aria-pressed", "false")
  }
  await expect(why).toHaveAttribute(
    "title",
    "Mixed view modes; click W/S/G/O to unify"
  )
  await button("spectra").click()
  await expect
    .poll(() => kinds(page))
    .toEqual(["spectra", "spectra", "spectra", ...Array(5).fill("wave")])
  await expect(page.locator("[data-view-kinds]")).toHaveAttribute(
    "data-mixed",
    "false"
  )

  const keyed: [string, string][] = [
    ["w", "wave"],
    ["g", "spectrogram"],
    ["o", "particle_motion"],
    [".", "spectra"],
    [",", "wave"],
    ["/", "spectrogram"],
    [";", "particle_motion"],
  ]
  for (const [key, kind] of keyed) {
    await page.keyboard.press(key)
    await expect
      .poll(() => kinds(page))
      .toEqual([kind, kind, kind, ...Array(5).fill("wave")])
    await expect(button(kind)).toHaveAttribute("aria-pressed", "true")
  }
  // `S` is pick-S, not spectra.
  await page.keyboard.press("s")
  await page.waitForTimeout(300)
  expect((await kinds(page)).slice(0, 3)).toEqual(
    Array(3).fill("particle_motion")
  )
  expect(await sent(page, "place_pick")).toEqual([])
})

test("filter menu: presets with check marks, custom corners, F toggles", async ({
  page,
}) => {
  await openWave(page)
  const trigger = page.locator("[data-filter-trigger]")
  const menu = page.locator("[data-filter-menu]")
  const item = (label: string) => menu.locator(`[data-filter="${label}"]`)
  const custom = menu.locator("[data-filter-custom]")
  const filter = async () => (await viewportSpec(page))?.display.filter
  await expect(trigger).toHaveText("No filter")
  // The title leads with the whole label, which may truncate on the button.
  await expect(trigger).toHaveAttribute(
    "title",
    "No filter · Filter (F toggles)"
  )

  await trigger.click()
  await expect(menu).toBeVisible()
  expect(
    await menu
      .locator("[role=menuitemradio][data-filter]")
      .evaluateAll((nodes) =>
        nodes.map((node) => node.getAttribute("data-filter"))
      )
  ).toEqual([
    "No filter",
    "High-pass 1 Hz",
    "High-pass 2 Hz",
    "Band-pass 1–10 Hz",
    "Band-pass 2–8 Hz",
    "Band-pass 0.5–5 Hz",
    "Low-pass 5 Hz",
  ])
  await expect(custom).toHaveText("Custom…")
  await expect(item("No filter")).toHaveAttribute("aria-checked", "true")
  await expect(item("No filter")).toContainText("✓")
  await expect(item("Band-pass 2–8 Hz")).toHaveAttribute(
    "aria-checked",
    "false"
  )
  await item("Band-pass 2–8 Hz").click()
  await expect(menu).toHaveCount(0)
  await expect(trigger).toHaveText("Band-pass 2–8 Hz")
  await expect(trigger).toHaveAttribute(
    "title",
    "Band-pass 2–8 Hz · Filter (F toggles)"
  )
  await expect(trigger).toHaveCSS("color", "rgb(229, 162, 58)")
  await expect.poll(filter).toEqual({ kind: "bandpass", low_hz: 2, high_hz: 8 })

  await trigger.click()
  await expect(item("Band-pass 2–8 Hz")).toHaveAttribute("aria-checked", "true")
  await expect(item("Band-pass 2–8 Hz")).toContainText("✓")
  await expect(item("No filter")).toHaveAttribute("aria-checked", "false")
  await expect(custom).toHaveAttribute("aria-checked", "false")
  await page.keyboard.press("Escape")
  await expect(menu).toHaveCount(0)

  await page.locator(PLOT).hover()
  await page.keyboard.press("f")
  await expect(trigger).toHaveText("No filter")
  await expect.poll(filter).toEqual({ kind: "none" })
  await page.keyboard.press("f")
  await expect(trigger).toHaveText("Band-pass 2–8 Hz")

  await trigger.click()
  await custom.click()
  await expect(custom).toHaveAttribute("aria-expanded", "true")
  const low = menu.locator("[data-filter-low]")
  const high = menu.locator("[data-filter-high]")
  await expect(low).toBeFocused()
  await expect(low).toHaveValue("2")
  await expect(high).toHaveValue("8")
  // Keys typed into the inputs are not wave keys.
  await low.press("f")
  await page.waitForTimeout(200)
  await expect(trigger).toHaveText("Band-pass 2–8 Hz")

  // 79ac7c9: the form names its type (high-pass, low-pass, band-pass) and
  // shows only that type's corners.
  const type = (kind: string) => menu.locator(`[data-filter-type=${kind}]`)
  await expect(type("bandpass")).toHaveAttribute("aria-pressed", "true")
  await type("highpass").click()
  await expect(high).toHaveCount(0)
  await low.fill("0.3")
  await menu.getByRole("button", { name: "Apply" }).click()
  await expect(menu).toHaveCount(0)
  await expect(trigger).toHaveText("High-pass 0.3 Hz")
  await expect.poll(filter).toEqual({ kind: "highpass", low_hz: 0.3 })

  await trigger.click()
  await expect(custom).toHaveAttribute("aria-checked", "true")
  await expect(
    menu.locator("[role=menuitemradio][aria-checked='true']")
  ).toHaveCount(1)
  await expect(menu.locator("[data-filter-form]")).toBeVisible()
  await expect(type("highpass")).toHaveAttribute("aria-pressed", "true")
  await expect(low).toHaveValue("0.3")
  await type("lowpass").click()
  await expect(low).toHaveCount(0)
  await high.fill("12")
  await high.press("Enter")
  await expect(trigger).toHaveText("Low-pass 12 Hz")
  await expect.poll(filter).toEqual({ kind: "lowpass", high_hz: 12 })

  await trigger.click()
  const error = menu.locator("[data-filter-error]")
  await type("bandpass").click()
  await low.fill("5")
  await high.fill("3")
  await high.press("Enter")
  await expect(error).toHaveText("Low must be below high")
  await low.fill("abc")
  await high.press("Enter")
  await expect(error).toHaveText("Enter a number above 0")
  await low.fill("")
  await high.fill("")
  await high.press("Enter")
  await expect(error).toHaveText("Enter at least one corner")
  await expect(error).toHaveCSS("color", "rgb(240, 86, 74)")
  await low.fill("1,5")
  await high.fill("20")
  await high.press("Enter")
  await expect(menu).toHaveCount(0)
  await expect(trigger).toHaveText("Band-pass 1.5–20 Hz")
  await expect
    .poll(filter)
    .toEqual({ kind: "bandpass", low_hz: 1.5, high_hz: 20 })

  // F goes back to the last filter that was on, custom or not.
  await page.locator(PLOT).hover()
  await page.keyboard.press("f")
  await expect(trigger).toHaveText("No filter")
  await page.keyboard.press("F")
  await expect(trigger).toHaveText("Band-pass 1.5–20 Hz")
})

test("filter, view, live and sort read as docs/DESIGN.md says in zh-TW", async ({
  page,
}) => {
  await openWave(page, { locale: "zh-TW" })
  await expect(page.locator("[data-live]")).toHaveText("即時")
  await expect(page.locator("[data-span]")).toHaveText("10 分鐘")
  await expect(page.locator("[data-view-scope]")).toHaveText("全部")
  const trigger = page.locator("[data-filter-trigger]")
  await expect(trigger).toHaveText("不濾波")
  await trigger.click()
  const menu = page.locator("[data-filter-menu]")
  await expect(menu).toBeVisible()
  expect(
    await menu
      .locator("[role=menuitemradio][data-filter]")
      .evaluateAll((nodes) =>
        nodes.map((node) => node.getAttribute("data-filter"))
      )
  ).toEqual([
    "不濾波",
    "高通 1 Hz",
    "高通 2 Hz",
    "帶通 1–10 Hz",
    "帶通 2–8 Hz",
    "帶通 0.5–5 Hz",
    "低通 5 Hz",
  ])
  await expect(menu.locator("[data-filter-custom]")).toHaveText("自訂…")
  await page.keyboard.press("Escape")
  await expect(menu).toHaveCount(0)
  // F with no filter yet turns on the default last filter.
  await page.locator(PLOT).hover()
  await page.keyboard.press("f")
  await expect(trigger).toHaveText("帶通 1–10 Hz")

  // At 1280 px 排序 waits in the toolbar's ⋯ (toolbarControl opens it).
  await (await toolbarControl(page, "[data-sort]")).click()
  const sort = page.locator("[data-sort-menu]")
  await expect(sort.locator("[data-sort-by=station]")).toHaveText("測站代碼")
  await expect(sort.locator("[data-sort-by=distance]")).toContainText(
    "震央距離"
  )
  await expect(
    sort.locator("[data-sort-by=distance] [data-reason]")
  ).toHaveText("請先定位或載入目錄參考")
  await expect(sort.locator("[data-sort-by=p_time]")).toHaveText("P 到時")
  await closeMenus(page)

  await page.locator("[data-pan=back]").click()
  await expect(page.locator("[data-go-live]")).toHaveText("回到即時")
})

test("sort menu: station code, epicentral distance (needs an origin), P arrival", async ({
  page,
}) => {
  await openWave(page)
  // Stations due north of the epicentre, nearest first: YULB, TPUB, KMNB, …
  const near = ["YULB", "TPUB", "KMNB", "TATO", "SSLB", "TWGB", "NACB", "YHNB"]
  const stations: Station[] = BHZ.map((key) => {
    const [net = "", sta = "", loc = ""] = key.split(".")
    return {
      id: { net, sta },
      name: sta,
      lat: 23 + 0.1 * (near.indexOf(sta) + 1),
      lon: 121,
      channels: [{ loc, cha: "BHZ" }],
    }
  })
  await pushStations(page, stations)
  await page.locator("[data-row='IU.TATO.00.BHZ']").click()

  // At 1280 px 排序 waits in the toolbar's ⋯: each use opens it first.
  const trigger = {
    click: async () => (await toolbarControl(page, "[data-sort]")).click(),
  }
  const menu = page.locator("[data-sort-menu]")
  await expect(await toolbarControl(page, "[data-sort]")).toHaveText("Sort")
  await trigger.click()
  await expect(menu.locator("[data-sort-by]")).toHaveCount(3)
  const distance = menu.locator("[data-sort-by=distance]")
  await expect(distance).toHaveAttribute("aria-disabled", "true")
  await expect(distance.locator("[data-reason]")).toHaveText(
    "Needs a location or a catalogue reference"
  )
  await distance.click({ force: true })
  await page.waitForTimeout(200)
  expect(await rowKeys(page)).toEqual(BHZ)
  await closeMenus(page)

  await trigger.click()
  await menu.locator("[data-sort-by=station]").click()
  await expect.poll(() => rowKeys(page)).toEqual(ORDERED)
  // The selection follows its row.
  expect(await selectedRows(page)).toEqual(["IU.TATO.00.BHZ"])

  await pushEvent(
    page,
    eventView({
      reference: {
        catalog_id: "us7000test",
        time: 100,
        lat: 23,
        lon: 121,
        depth_km: 10,
        magnitude: 4.6,
        mag_type: "ML",
        place: "test",
      },
    })
  )
  await trigger.click()
  await expect(distance).not.toHaveAttribute("aria-disabled", "true")
  await expect(distance.locator("[data-reason]")).toHaveCount(0)
  await distance.click()
  await expect
    .poll(() => rowKeys(page))
    .toEqual(near.map((sta) => BHZ.find((key) => key.split(".")[1] === sta)))

  await pushEvent(
    page,
    eventView({
      picks: [
        pick("TW.TWGB..BHZ", "P", 30),
        pick("TW.NACB..BHZ", "P", 20),
        pick("TW.SSLB..BHZ", "S", 10),
      ],
    })
  )
  await trigger.click()
  await expect(distance).toHaveAttribute("aria-disabled", "true")
  await menu.locator("[data-sort-by=p_time]").click()
  await expect
    .poll(() => rowKeys(page))
    .toEqual([
      "TW.NACB..BHZ",
      "TW.TWGB..BHZ",
      "TW.KMNB..BHZ",
      "TW.SSLB..BHZ",
      "IU.TATO.00.BHZ",
      "TW.TPUB..BHZ",
      "TW.YHNB..BHZ",
      "TW.YULB..BHZ",
    ])
})

test("the toolbar legend shows in both windows, whether or not anything is picked yet", async ({
  page,
}) => {
  // Wide enough for the legend on the toolbar line: it is the first group to
  // wait in ⋯ when the line is short (docs/DESIGN.md, "Wave pane"). The live
  // window draws the monitor's picks without a workspace event, so the
  // legend does not wait for one.
  await openWave(page, { width: 1920, height: 1080 })
  const legend = page.locator("[data-wave-legend]")
  await expect(page.locator("[data-wave-toolbar]")).toBeVisible()
  await expect(legend).toBeVisible()
  // P, S, unassociated, theoretical P, theoretical S.
  await expect(legend.locator(":scope > span")).toHaveCount(5)
  await pushEvent(page, eventView({ picks: [pick("TW.NACB..BHZ", "P", 20)] }))
  await expect(legend).toBeVisible()
  await pushEvent(page, eventView())
  await expect(legend).toBeVisible()
})

test("符合範圍 sets the manual window to the loaded files' range", async ({
  page,
}) => {
  await openFixed(page, 120, 400, true)
  // The review desk at 1280 px keeps the legend in the toolbar's ⋯.
  await expect(await toolbarControl(page, "[data-wave-legend]")).toBeVisible()
  await closeMenus(page)
  const fit = page.locator("[data-fit-mseed]")
  await expect(fit).toBeVisible()
  await page.locator("[data-zoom=in]").click()
  await expect
    .poll(async () => {
      const shown = await shownWindow(page)
      return shown?.kind === "fixed" ? shown.t1 - shown.t0 : null
    })
    .toBeLessThan(120)
  await fit.click()
  await expect
    .poll(() => shownWindow(page))
    .toEqual({ kind: "fixed", t0: 0, t1: 120 })
})

// Picks are placed in the manual window only (79ac7c9); the live window's
// menu offers to analyse the window there instead. The helicorder opens in a
// window of its own (1853d34) and the map lives in the left panel.
test("row menu: settings, view, pick here, move, analysis, helicorder, map, remove", async ({
  page,
}) => {
  await openFixed(page, 120, 400, true)
  await recordHelicorderWindows(page)
  const plot = await plotBox(page)
  const window = { t0: 0, t1: 120 }
  const menu = page.locator("[data-row-menu]")
  const openOn = async (index: number, fraction = 0.4) => {
    await page.mouse.click(
      plot.x + plot.width * fraction,
      await rowMidY(page, index),
      {
        button: "right",
      }
    )
    await expect(menu).toBeVisible()
  }

  await openOn(1)
  await expect(menu.locator(":scope > div").first()).toHaveText("NACB BHZ")
  expect(
    await menu
      .locator("[data-menu]")
      .evaluateAll((nodes) =>
        nodes.map((node) => node.getAttribute("data-menu"))
      )
  ).toEqual([
    "channel-details",
    "channel-settings",
    "view",
    "view-apply-all",
    "place-P",
    "place-S",
    "up",
    "down",
    "analysis",
    "helicorder",
    "map",
    "remove",
  ])
  await expect(menu.locator("[data-menu]")).toHaveText([
    "Channel details…",
    "Channel settings…",
    "View",
    "Apply view to all channels",
    "Pick P here",
    "Pick S here",
    "Move up",
    "Move down",
    "Ground-motion & intensity analysis (new window)",
    "Show in helicorder",
    "Show on map",
    "Remove this row",
  ])
  await menu.locator("[data-menu=view]").hover()
  const radios = page.locator("[role=menuitemradio][data-kind]")
  await expect(radios).toHaveCount(4)
  expect(
    await radios.evaluateAll((nodes) =>
      nodes.map((node) => node.getAttribute("data-kind"))
    )
  ).toEqual(["wave", "spectra", "spectrogram", "particle_motion"])
  await expect(radios).toHaveText([
    "✓WaveW",
    "SpectraS",
    "SpectrogramG",
    "Particle motionO",
  ])
  await expect(page.locator("[data-kind=wave]")).toHaveAttribute(
    "aria-checked",
    "true"
  )
  await page.locator("[data-kind=spectrogram]").click()
  await expect(menu).toHaveCount(0)
  await expect.poll(async () => (await kinds(page))[1]).toBe("spectrogram")
  expect((await kinds(page)).filter((kind) => kind !== "wave")).toHaveLength(1)

  await openOn(1)
  await menu.locator("[data-menu=view]").hover()
  await expect(page.locator("[data-kind=spectrogram]")).toHaveAttribute(
    "aria-checked",
    "true"
  )
  await expect(page.locator("[data-kind=wave]")).toHaveAttribute(
    "aria-checked",
    "false"
  )
  await closeMenus(page)

  const x = Math.round(plot.x + plot.width * 0.4)
  await page.mouse.click(x, await rowMidY(page, 1), { button: "right" })
  await menu.locator("[data-menu=place-P]").click()
  await expect.poll(() => sent(page, "place_pick")).toHaveLength(1)
  const placed = (await sent(page, "place_pick"))[0]
  if (placed?.type !== "place_pick") {
    throw new Error("no place_pick")
  }
  expect(placed.nslc).toEqual({ net: "TW", sta: "NACB", loc: "", cha: "BHZ" })
  expect(placed.phase).toBe("P")
  expect(Math.abs(placed.time - timeAt(plot, window, x))).toBeLessThanOrEqual(
    120 / plot.width
  )
  // A fixed window stays where it is.
  expect(await shownWindow(page)).toEqual({ kind: "fixed", ...window })

  await openOn(0)
  await expect(menu.locator("[data-menu=up]")).toHaveAttribute(
    "data-disabled",
    ""
  )
  await menu.locator("[data-menu=down]").click()
  await expect
    .poll(() => rowKeys(page))
    .toEqual([BHZ[1], BHZ[0], ...BHZ.slice(2)])
  await openOn(7)
  await expect(menu.locator("[data-menu=down]")).toHaveAttribute(
    "data-disabled",
    ""
  )
  await menu.locator("[data-menu=up]").click()
  await expect
    .poll(() => rowKeys(page))
    .toEqual([BHZ[1], BHZ[0], ...BHZ.slice(2, 6), BHZ[7], BHZ[6]])

  // On the label there is no time under the pointer.
  await page.locator("[data-row]").nth(3).click({ button: "right" })
  await expect(menu).toBeVisible()
  await expect(menu.locator(":scope > div").first()).toHaveText("TPUB BHZ")
  await expect(menu.locator("[data-menu=place-P]")).toHaveAttribute(
    "data-disabled",
    ""
  )
  await expect(menu.locator("[data-menu=place-S]")).toHaveAttribute(
    "data-disabled",
    ""
  )
  await menu.locator("[data-menu=helicorder]").click()
  await expect.poll(() => heliWindows(page)).toEqual(["TW.TPUB..BHZ"])

  await page.locator("[data-left-panel] [data-tab=channels]").click()
  await openOn(2)
  await menu.locator("[data-menu=map]").click()
  await expect(
    page.locator("[data-left-panel] [data-tab=map]")
  ).toHaveAttribute("aria-selected", "true")

  await openOn(5)
  await menu.locator("[data-menu=remove]").click()
  await expect
    .poll(async () => (await rowKeys(page)).includes(BHZ[5] ?? ""))
    .toBe(false)
  expect(await rowKeys(page)).toHaveLength(7)
  expect(await sent(page, "place_pick")).toHaveLength(1)
})

// The row ✕ is gone (e895d88 moved removing to the row menu, tested above),
// and the helicorder is a window of its own (1853d34), not a top pane. The
// label is itself `data-ui="control"` (one Tab stop): only a control inside
// it keeps the double-click from opening the helicorder.
test("a label double-click opens that channel's helicorder window", async ({
  page,
}) => {
  await openWave(page)
  await recordHelicorderWindows(page)
  await expect(page.locator("[data-row] [data-row-remove]")).toHaveCount(0)
  await page.locator("[data-row='TW.YULB..BHZ']").dblclick()
  await expect.poll(() => heliWindows(page)).toEqual(["TW.YULB..BHZ"])
  await page.locator("[data-row='TW.SSLB..BHZ']").dblclick()
  await expect
    .poll(() => heliWindows(page))
    .toEqual(["TW.YULB..BHZ", "TW.SSLB..BHZ"])
  expect(await rowKeys(page)).toHaveLength(8)
})

// The details modal sits over a live window that renders up to 10 times a
// second; its Escape listener is bound once and still closes it.
test("row menu → channel details opens over a live window, and Esc closes it", async ({
  page,
}) => {
  await openWave(page, { query: "&span=10" })
  const nslc = await page.locator("[data-row]").nth(1).getAttribute("data-row")
  const plot = await plotBox(page)
  await page.mouse.click(plot.x + plot.width * 0.4, await rowMidY(page, 1), {
    button: "right",
  })
  const menu = page.locator("[data-row-menu]")
  await expect(menu).toBeVisible()
  await menu.locator("[data-menu=channel-details]").click()
  await expect(menu).toHaveCount(0)
  const modal = page.locator("[data-channel-details-modal]")
  await expect(modal).toBeVisible()
  await expect(modal).toContainText(nslc ?? "")
  // The harness engine cannot inspect a channel: the modal says so.
  await expect(modal).toContainText("inspectChannel not available")
  await page.waitForTimeout(600)
  await expect(modal).toBeVisible()
  await page.keyboard.press("Escape")
  await expect(modal).toHaveCount(0)

  // It opens again, and its ✕ closes it as well.
  await page.mouse.click(plot.x + plot.width * 0.4, await rowMidY(page, 1), {
    button: "right",
  })
  await menu.locator("[data-menu=channel-details]").click()
  await expect(modal).toBeVisible()
  await modal.getByRole("button", { name: "Cancel" }).click()
  await expect(modal).toHaveCount(0)
})

test("hover draws one crosshair across all rows and reads out in the status bar", async ({
  page,
}) => {
  await openFixed(page, 120, 60)
  const plot = await plotBox(page)
  const window = { t0: 0, t1: 120 }
  const readout = page.locator("[data-readout=status]")
  await expect(readout).toHaveCount(0)

  // Columns are 2 s wide; aim at the middle of column 15.
  const x = Math.round(xAt(plot, window, 31))
  const t = timeAt(plot, window, x)
  const col = Math.floor(t / 2)
  await page.mouse.move(x, await rowMidY(page, 2))
  const lines = page.locator("[data-crosshair]")
  await expect(lines).toHaveCount(8)
  const xs = await lines.evaluateAll((nodes) =>
    nodes.map((node) => node.getBoundingClientRect().left)
  )
  for (const left of xs) {
    expect(Math.abs(left - x)).toBeLessThanOrEqual(1)
  }
  await expect(readout).toBeVisible()
  const text = (await readout.textContent()) ?? ""
  const clock = /^08:00:(\d{2}\.\d{3})/.exec(text)
  expect(clock).not.toBeNull()
  expect(Math.abs(Number(clock?.[1]) - t)).toBeLessThan(0.01)
  expect(text).toContain("SSLB BHZ")
  expect(text).toContain(`${formatValue(columnMid(2, col))} counts`)
  // The readout lives in the status bar only.
  expect(await page.locator(PLOT).innerText()).not.toMatch(/\d{2}:\d{2}:\d{2}/)
  await expect(page.locator("[role=tooltip]")).toHaveCount(0)
  await expect(
    page.locator("[data-row='TW.SSLB..BHZ'] [data-row-meta]")
  ).toBeVisible()

  const x2 = Math.round(xAt(plot, window, 91))
  await page.mouse.move(x2, await rowMidY(page, 5))
  await expect(readout).toContainText("YHNB BHZ")
  await expect(readout).toContainText(
    `${formatValue(columnMid(5, Math.floor(timeAt(plot, window, x2) / 2)))} counts`
  )
  const moved = await lines.evaluateAll((nodes) =>
    nodes.map((node) => node.getBoundingClientRect().left)
  )
  expect(new Set(moved.map((left) => Math.round(left))).size).toBe(1)
  expect(Math.abs((moved[0] ?? 0) - x2)).toBeLessThanOrEqual(1)

  await pushEvent(
    page,
    eventView({
      picks: [pick("TW.SSLB..BHZ", "P", 40), pick("TW.SSLB..BHZ", "S", 45)],
    })
  )
  await page.mouse.move(x, await rowMidY(page, 2))
  await expect(page.locator("[data-sp]")).toHaveText("S−P 5.0 s ≈ 41 km")
  await page.mouse.move(x, await rowMidY(page, 3))
  await expect(page.locator("[data-sp]")).toHaveCount(0)

  await page.mouse.move(5, 5)
  await expect(readout).toHaveCount(0)
  await expect(lines).toHaveCount(0)
})

/** The height a row is drawn at, CSS px. */
async function rowHeight(page: Page, nslc = "TW.NACB..BHZ"): Promise<number> {
  return page
    .locator(`[data-row='${nslc}']`)
    .first()
    .evaluate((el) => (el as HTMLElement).getBoundingClientRect().height)
}

// The row height is the engine's `display.row_height_px`, the same in every
// window (docs/STATE.md, "Settings sections"): each change is a command, and
// the rows draw what the engine sends back.
test("the row height is a setting the engine keeps: ±, a row-edge drag and Auto", async ({
  page,
}) => {
  // A height an earlier session stored.
  await seedStore(page, {
    config: [
      { type: "set", section: "display", patch: { row_height_px: 120 } },
    ],
  })
  // Wide enough for the row height control on the toolbar line (at 1280 px
  // it waits in ⋯ as a submenu; toolbar.spec covers that).
  await openWave(page, { width: 1920, height: 1080 })
  const trigger = page.locator("[data-row-height-trigger]")
  await expect(trigger).toHaveText("120px")
  await expect.poll(() => rowHeight(page)).toBe(120)

  // + snaps 120 to the 16 px grid (128) and adds a step.
  await page.locator("[data-row-height-inc]").click()
  await expect(trigger).toHaveText("144px")
  await expect.poll(() => rowHeight(page)).toBe(144)
  expect(await settingsSent(page, "display")).toEqual([{ row_height_px: 144 }])

  // A row-edge drag draws as it moves and sends one command, on release.
  // The first row's bottom edge.
  const box = await page
    .locator("[data-row-resize-handle]")
    .first()
    .boundingBox()
  if (!box) {
    throw new Error("no resize handle")
  }
  const x = box.x + box.width / 2
  const y = box.y + box.height / 2
  await page.mouse.move(x, y)
  await page.mouse.down()
  await page.mouse.move(x, y + 20, { steps: 4 })
  await page.mouse.move(x, y + 40, { steps: 4 })
  await expect.poll(() => rowHeight(page)).toBe(184)
  expect(await settingsSent(page, "display")).toHaveLength(1)
  await page.mouse.up()
  await expect
    .poll(() => settingsSent(page, "display"))
    .toEqual([{ row_height_px: 144 }, { row_height_px: 184 }])
  await expect(trigger).toHaveText("184px")
  expect(await rowHeight(page)).toBe(184)

  // A change made in another window reaches this one.
  await storeSettings(page, {
    type: "set",
    section: "display",
    patch: { row_height_px: 64 },
  })
  await expect(trigger).toHaveText("64px")
  await expect.poll(() => rowHeight(page)).toBe(64)

  // Auto fits the rows to the pane again.
  await trigger.click()
  await page.locator("[data-row-height-auto]").click()
  await expect(trigger).toHaveText("Auto")
  expect((await settingsSent(page, "display")).at(-1)).toEqual({
    row_height_px: null,
  })
  expect((await storedSettings(page)).display.row_height_px).toBeNull()
})

// The pick tools are the manual window's (79ac7c9); the live window shows
// 即時 where the manual one fits the file's range. The toolbar is one line
// (docs/DESIGN.md, "Wave pane"): what does not fit waits in ⋯, in the same
// order.
test("the toolbar reads left to right as designed", async ({ page }) => {
  const head = [
    "[data-pan=back]",
    "[data-pan=forward]",
    "[data-zoom=out]",
    "[data-span]",
    "[data-zoom=in]",
    "[data-history-back]",
  ]
  const views = [
    "[data-view-kind=wave]",
    "[data-view-kind=spectra]",
    "[data-view-kind=spectrogram]",
    "[data-view-kind=particle_motion]",
    "[data-filter-trigger]",
  ]
  const tail = [
    "[data-pick-display]",
    "[data-sort]",
    "[data-row-height-trigger]",
  ]
  /**
   * The toolbar group of a control (`TOOLBAR_PRIORITY`); time and 自動挑選,
   * always on the line, have none.
   */
  const groupOf = (selector: string): string | null => {
    if (selector.startsWith("[data-view-kind")) {
      return "view"
    }
    if (selector.startsWith("[data-pick-tool")) {
      return "picks"
    }
    const groups: Record<string, string> = {
      "[data-live]": "live",
      "[data-fit-mseed]": "live",
      "[data-filter-trigger]": "filter",
      "[data-pick-display]": "pickDisplay",
      "[data-sort]": "sort",
      "[data-row-height-trigger]": "rowHeight",
    }
    return groups[selector] ?? null
  }
  // Reading order: left to right on the line, ⋯ last; then top to bottom
  // in ⋯ for the groups waiting there.
  const reads = async (order: string[]) => {
    const moved = await toolbarMoved(page)
    const waits = (selector: string) => moved.includes(groupOf(selector) ?? "")
    const line = [
      ...order.filter((item) => !waits(item)),
      "[data-toolbar-part=more]",
    ]
    const boxes: { x: number; y: number }[] = []
    for (const selector of line) {
      const box = await page
        .locator(`[data-toolbar-line] ${selector}`)
        .boundingBox()
      boxes.push({
        x: box?.x ?? -1,
        y: (box?.y ?? -1) + (box?.height ?? 0) / 2,
      })
    }
    for (let i = 1; i < boxes.length; i += 1) {
      const a = boxes[i - 1] ?? { x: 0, y: 0 }
      const b = boxes[i] ?? { x: 0, y: 0 }
      expect(Math.abs(b.y - a.y), `${line[i]} on one line`).toBeLessThan(1)
      expect(b.x, `${line[i]} after ${line[i - 1]}`).toBeGreaterThan(a.x)
    }
    const menu = order.filter(waits)
    if (menu.length > 0) {
      const popup = await openToolbarMenu(page)
      let last = -1
      for (const selector of menu) {
        const box = await popup.locator(selector).boundingBox()
        expect(box?.y ?? -1, `${selector} in ⋯`).toBeGreaterThan(last)
        last = box?.y ?? -1
      }
      await closeMenus(page)
    }
    return { line, menu }
  }
  await openWave(page)
  await expect(page.locator("[data-pick-tool]")).toHaveCount(0)
  const live = await reads([...head, "[data-live]", ...views, ...tail])
  // 1280 px: time, 即時, view and filter on the line; sort and rows in ⋯.
  expect(live.line).toEqual(
    expect.arrayContaining([...head, "[data-live]", ...views])
  )
  expect(live.menu).toEqual(
    expect.arrayContaining(["[data-sort]", "[data-row-height-trigger]"])
  )
  await assertWaveLayout(page)

  await openFixed(page, 120, 400, true)
  const desk = await reads([
    ...head,
    "[data-fit-mseed]",
    ...views,
    "[data-pick-tool=P]",
    "[data-pick-tool=S]",
    "[data-action=autopick]",
    ...tail,
  ])
  // Between both open panels: the pick tools and the filter keep the line,
  // 自動挑選 right after P S, the view waits in ⋯.
  expect(desk.line).toEqual(
    expect.arrayContaining([
      ...head,
      "[data-fit-mseed]",
      "[data-filter-trigger]",
      "[data-pick-tool=P]",
      "[data-pick-tool=S]",
      "[data-action=autopick]",
    ])
  )
  expect(desk.menu).toEqual(
    expect.arrayContaining(["[data-view-kind=wave]", ...tail])
  )
  await assertWaveLayout(page)
})

for (const item of [
  { locale: "ja", theme: "light", preset: "バンドパス 0.5–5 Hz" },
  { locale: "en", theme: "dark", preset: null },
  { locale: "zh-TW", theme: "dark", preset: null },
  { locale: "zh-CN", theme: "light", preset: null },
] as const) {
  test(`the widest toolbar still fits at 1280 px (${item.locale})`, async ({
    page,
  }) => {
    await openWave(page, { locale: item.locale, theme: item.theme })
    await page.locator("[data-pan=back]").click()
    const trigger = page.locator("[data-filter-trigger]")
    await trigger.click()
    if (item.preset) {
      await page.locator(`[data-filter="${item.preset}"]`).click()
    } else {
      await page.locator("[data-filter-custom]").click()
      await page.locator("[data-filter-low]").fill("0.25")
      await page.locator("[data-filter-high]").fill("12.5")
      await page.locator("[data-filter-high]").press("Enter")
    }
    await expect(page.locator("[data-filter-menu]")).toHaveCount(0)
    await page.locator("[data-row]").nth(1).click()
    await expect(page.locator("[data-go-live]")).toBeVisible()
    // The filter label may truncate; its title keeps the whole label.
    const label = item.preset ?? "0.25–12.5 Hz"
    await expect(trigger).toHaveAttribute("title", new RegExp(label))
    // Still one line: the filter keeps its place on it, before ⋯, and what
    // no longer fits waits in ⋯ (docs/DESIGN.md, "Wave pane").
    const bar = await page.locator("[data-wave-toolbar]").boundingBox()
    expect(bar?.height).toBe(30)
    expect(await toolbarMoved(page)).not.toContain("filter")
    const filter = await trigger.boundingBox()
    const more = await page.locator("[data-toolbar-part=more]").boundingBox()
    expect(filter && more && filter.x + filter.width).toBeLessThanOrEqual(
      more?.x ?? 0
    )
    expect(
      Math.abs(
        (filter?.y ?? 0) +
          (filter?.height ?? 0) / 2 -
          (more?.y ?? 0) -
          (more?.height ?? 0) / 2
      )
    ).toBeLessThan(1)
    await assertWaveLayout(page)
  })
}
