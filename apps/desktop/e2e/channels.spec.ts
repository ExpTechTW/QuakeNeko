import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import type { MockEngine, Station } from "../src/engine/client.ts"
import {
  assertShellLayout,
  DEFAULT_ROWS,
  openShell,
  pushStations,
  SHOTS,
  SIZES,
  THEMES,
  viewportRows,
} from "./helpers-shell.ts"

// The left panel's 頻道 tab (docs/DESIGN.md "Left panel"): network →
// station → one line per instrument with a chip per component.

const shots = `${SHOTS}/shots-channels-v2`

const STATIONS: Station[] = [
  {
    id: { net: "TW", sta: "NACB" },
    name: "Nanao",
    lat: 24.43,
    lon: 121.75,
    channels: [
      { loc: "", cha: "BHZ" },
      { loc: "", cha: "BHN" },
      { loc: "", cha: "BHE" },
      { loc: "00", cha: "HHZ" },
      { loc: "00", cha: "HHN" },
      { loc: "00", cha: "HHE" },
    ],
  },
  {
    id: { net: "TW", sta: "KMNB" },
    name: "Kinmen",
    lat: 24.46,
    lon: 118.39,
    channels: [
      { loc: "", cha: "BHZ" },
      { loc: "", cha: "BHE" },
    ],
  },
  {
    id: { net: "TW", sta: "LONG" },
    name: "Central Weather Administration seismographic station with an unusually long official name",
    lat: 23.1,
    lon: 121.2,
    channels: [
      { loc: "", cha: "BHE" },
      { loc: "", cha: "BHN" },
      { loc: "", cha: "BHZ" },
      { loc: "10", cha: "HNZ" },
    ],
  },
  {
    id: { net: "IU", sta: "TATO" },
    name: "Taipei, Taiwan",
    lat: 24.97,
    lon: 121.49,
    channels: [
      { loc: "00", cha: "BHZ" },
      { loc: "00", cha: "BH1" },
      { loc: "00", cha: "BH2" },
    ],
  },
]

const chip = (page: Page, nslc: string) =>
  page.locator(`[data-channel="${nslc}"]`)
const station = (page: Page, id: string) =>
  page.locator(`[data-station="${id}"]`)
const stationRow = (page: Page, id: string) =>
  station(page, id).locator("[data-station-row]")
// The left panel opens on its 地圖 tab; 頻道 is the other tab on its bar.
const leftTab = (page: Page, tab: "channels" | "map") =>
  page.locator(`[data-left-panel] [data-tab=${tab}]`)

async function showChannelsTab(page: Page) {
  await leftTab(page, "channels").click()
  await expect(leftTab(page, "channels")).toHaveAttribute(
    "aria-pressed",
    "true"
  )
  await expect(page.locator("[data-panel=channels]")).toBeVisible()
}

/**
 * Replaces the mock engine's `openHelicorderWindow` (a no-op) with one that
 * records the NSLC each call asks for.
 */
async function recordHelicorderWindows(page: Page) {
  await page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine | undefined
    if (!engine) {
      return
    }
    const calls: string[] = []
    ;(window as unknown as { __qnHeliWindows: string[] }).__qnHeliWindows =
      calls
    engine.openHelicorderWindow = (nslc?: string) => {
      calls.push(nslc ?? "")
      return Promise.resolve()
    }
  })
}

const helicorderWindows = (page: Page) =>
  page.evaluate(
    () =>
      (window as unknown as { __qnHeliWindows?: string[] }).__qnHeliWindows ??
      []
  )

async function openChannels(page: Page, locale: "en" | "zh-TW" = "en") {
  await openShell(page, { locale })
  await expect.poll(() => viewportRows(page)).toEqual(DEFAULT_ROWS)
  await pushStations(page, STATIONS)
  await showChannelsTab(page)
}

test("the tree shows networks, stations and one line per instrument", async ({
  page,
}) => {
  await openChannels(page)
  await expect(page.locator("[data-network=TW] > button")).toHaveText(
    "TW3 stations"
  )
  await expect(page.locator("[data-network=IU] > button")).toHaveText(
    "IU1 stations"
  )
  const nacb = stationRow(page, "TW.NACB")
  await expect(nacb).toContainText("NACB")
  await expect(nacb).toContainText("Nanao")
  await expect(nacb.getByText("Nanao")).toHaveClass(/text-muted-foreground/)
  // Stations with a wave row are open and carry the accent dot.
  await expect(nacb.locator("[data-in-waves]")).toHaveCount(1)
  await expect(
    stationRow(page, "TW.LONG").locator("[data-in-waves]")
  ).toHaveCount(0)
  await expect(
    station(page, "TW.LONG").locator("[data-instrument]")
  ).toHaveCount(0)

  const lines = station(page, "TW.NACB").locator("[data-instrument]")
  await expect(lines).toHaveCount(2)
  await expect(lines.nth(0)).toHaveAttribute("data-instrument", "TW.NACB..BH")
  await expect(lines.nth(0)).toContainText("BH")
  await expect(lines.nth(1)).toHaveAttribute("data-instrument", "TW.NACB.00.HH")
  await expect(lines.nth(1)).toContainText("00 HH")
  const codes = await lines
    .nth(1)
    .locator("[data-channel]")
    .evaluateAll((nodes) => nodes.map((node) => node.textContent))
  expect(codes).toEqual(["Z", "N", "E"])
  for (const nslc of ["TW.NACB..BHZ", "TW.NACB..BHN", "TW.NACB.00.HHE"]) {
    await expect(chip(page, nslc)).toHaveAttribute("title", nslc)
  }
  const on = chip(page, "TW.NACB..BHZ")
  await expect(on).toHaveAttribute("aria-pressed", "true")
  await expect(on).toHaveClass(/bg-accent/)
  await expect(on).toHaveAttribute(
    "aria-label",
    "Remove from waves TW.NACB..BHZ"
  )
  await expect(chip(page, "TW.NACB..BHN")).toHaveAttribute(
    "aria-pressed",
    "false"
  )
  await expect(chip(page, "TW.NACB..BHN")).toHaveAttribute(
    "aria-label",
    "Add to waves TW.NACB..BHN"
  )

  // Components sort Z N E 1 2 whatever order the station lists them in.
  await stationRow(page, "TW.LONG").click()
  const long = station(page, "TW.LONG").locator("[data-instrument]")
  await expect(long).toHaveCount(2)
  const longCodes = await long
    .nth(0)
    .locator("[data-channel]")
    .evaluateAll((nodes) => nodes.map((node) => node.textContent))
  expect(longCodes).toEqual(["Z", "N", "E"])
  await expect(long.nth(1)).toContainText("10 HN")
  const tato = await station(page, "IU.TATO")
    .locator("[data-channel]")
    .evaluateAll((nodes) => nodes.map((node) => node.textContent))
  expect(tato).toEqual(["Z", "1", "2"])

  // A network header folds its stations.
  await page.locator("[data-network=TW] > button").click()
  await expect(station(page, "TW.NACB")).toHaveCount(0)
  await page.locator("[data-network=TW] > button").click()
  await expect(station(page, "TW.NACB")).toBeVisible()
})

test("a chip toggles its channel as a wave row", async ({ page }) => {
  await openChannels(page)
  const bhn = chip(page, "TW.NACB..BHN")
  await bhn.click()
  // A new row joins its station's rows (Z N E order), not the end.
  await expect
    .poll(() => viewportRows(page))
    .toEqual(
      DEFAULT_ROWS.flatMap((nslc) =>
        nslc === "TW.NACB..BHZ" ? [nslc, "TW.NACB..BHN"] : [nslc]
      )
    )
  await expect(bhn).toHaveAttribute("aria-pressed", "true")
  await expect(bhn).toHaveAttribute(
    "aria-label",
    "Remove from waves TW.NACB..BHN"
  )
  await bhn.click()
  await expect.poll(() => viewportRows(page)).toEqual(DEFAULT_ROWS)
  await expect(bhn).toHaveAttribute("aria-pressed", "false")

  // The station's accent dot follows whether any of its channels is a row.
  const dot = stationRow(page, "TW.NACB").locator("[data-in-waves]")
  const withoutBhz = DEFAULT_ROWS.filter((nslc) => nslc !== "TW.NACB..BHZ")
  await chip(page, "TW.NACB.00.HHZ").click()
  await chip(page, "TW.NACB..BHZ").click()
  await expect
    .poll(() => viewportRows(page))
    .toEqual(
      DEFAULT_ROWS.map((nslc) =>
        nslc === "TW.NACB..BHZ" ? "TW.NACB.00.HHZ" : nslc
      )
    )
  await expect(dot).toHaveCount(1)
  await chip(page, "TW.NACB.00.HHZ").click()
  await expect.poll(() => viewportRows(page)).toEqual(withoutBhz)
  await expect(dot).toHaveCount(0)
})

test("turning off a station's last channel keeps the station open", async ({
  page,
}) => {
  await openChannels(page)
  await chip(page, "TW.NACB..BHZ").click()
  await expect
    .poll(() => viewportRows(page))
    .toEqual(DEFAULT_ROWS.filter((nslc) => nslc !== "TW.NACB..BHZ"))
  await expect(
    station(page, "TW.NACB").locator("[data-instrument]")
  ).toHaveCount(2)
  await expect(chip(page, "TW.NACB..BHZ")).toHaveAttribute(
    "aria-pressed",
    "false"
  )
  // A second click puts the row back, as the chip promised.
  await chip(page, "TW.NACB..BHZ").click()
  await expect
    .poll(() => viewportRows(page))
    .toEqual([
      ...DEFAULT_ROWS.filter((nslc) => nslc !== "TW.NACB..BHZ"),
      "TW.NACB..BHZ",
    ])
})

test("a station double-click adds the vertical of its first instrument", async ({
  page,
}) => {
  await openChannels(page)
  const row = stationRow(page, "TW.LONG")
  await expect(
    station(page, "TW.LONG").locator("[data-instrument]")
  ).toHaveCount(0)
  await row.dblclick()
  await expect
    .poll(() => viewportRows(page))
    .toEqual([...DEFAULT_ROWS, "TW.LONG..BHZ"])
  // The double-click does not leave the station folded differently.
  await expect(
    station(page, "TW.LONG").locator("[data-instrument]")
  ).toHaveCount(0)
  await expect(row.locator("[data-in-waves]")).toHaveCount(1)
  // Again: nothing more is added.
  await row.dblclick()
  await page.waitForTimeout(150)
  expect(await viewportRows(page)).toEqual([...DEFAULT_ROWS, "TW.LONG..BHZ"])
})

test("the station menu adds, removes, and shows the station elsewhere", async ({
  page,
}) => {
  await openChannels(page, "zh-TW")
  await recordHelicorderWindows(page)
  const menu = page.locator("[data-station-menu]")
  const item = (id: string) => menu.locator(`[data-menu=${id}]`)

  await stationRow(page, "TW.LONG").click({ button: "right" })
  await expect(menu).toBeVisible()
  await expect(menu).toContainText("TW.LONG")
  const labels = await menu
    .getByRole("menuitem")
    .evaluateAll((nodes) => nodes.map((node) => node.textContent?.trim()))
  // TW.LONG has two instruments (BH, 10 HN): one analysis item per
  // instrument. The harness has no live source, so the last item removes the
  // station from the workspace instead of unsubscribing it.
  expect(labels).toEqual([
    "加入垂直分量",
    "加入三分量",
    "從波形列移除",
    "進階地動與震度分析（BH）",
    "進階地動與震度分析（10 HN）",
    "在連續記錄圖顯示",
    "在地圖上顯示",
    "從工作區移除此測站",
  ])
  await expect(item("remove-all")).toHaveAttribute("data-disabled", "")
  await item("add-three").click()
  await expect(menu).toHaveCount(0)
  await expect
    .poll(() => viewportRows(page))
    .toEqual([...DEFAULT_ROWS, "TW.LONG..BHZ", "TW.LONG..BHN", "TW.LONG..BHE"])

  await stationRow(page, "TW.LONG").click({ button: "right" })
  await item("remove-all").click()
  await expect.poll(() => viewportRows(page)).toEqual(DEFAULT_ROWS)

  await stationRow(page, "TW.LONG").click({ button: "right" })
  await item("add-vertical").click()
  await expect
    .poll(() => viewportRows(page))
    .toEqual([...DEFAULT_ROWS, "TW.LONG..BHZ"])

  // 在連續記錄圖顯示 opens a helicorder window on the station's (first)
  // vertical; the main window keeps its 頻道 tab and has no helicorder.
  await stationRow(page, "TW.KMNB").click({ button: "right" })
  await item("helicorder").click()
  await expect(menu).toHaveCount(0)
  await expect.poll(() => helicorderWindows(page)).toEqual(["TW.KMNB..BHZ"])
  await stationRow(page, "TW.NACB").click({ button: "right" })
  await item("helicorder").click()
  await expect
    .poll(() => helicorderWindows(page))
    .toEqual(["TW.KMNB..BHZ", "TW.NACB..BHZ"])
  await expect(leftTab(page, "channels")).toHaveAttribute(
    "aria-pressed",
    "true"
  )
  await expect(page.locator("[data-heli]")).toHaveCount(0)

  // 在地圖上顯示 switches the left panel to its map tab.
  await stationRow(page, "IU.TATO").click({ button: "right" })
  await item("map").click()
  await expect(leftTab(page, "map")).toHaveAttribute("aria-pressed", "true")
  await expect(page.locator("[data-panel=map] [data-map] canvas")).toBeVisible()
  await expect(page.locator("[data-panel=channels]")).toHaveCount(0)
})

test("search matches NET.STA, the station name and channel codes", async ({
  page,
}) => {
  await openChannels(page)
  const search = page.locator("[data-channel-search]")
  const shown = () =>
    page
      .locator("[data-station]")
      .evaluateAll((nodes) =>
        nodes.map((node) => node.getAttribute("data-station"))
      )
  await search.fill("kinmen")
  await expect.poll(shown).toEqual(["TW.KMNB"])
  await search.fill("TW.NACB")
  await expect.poll(shown).toEqual(["TW.NACB"])
  await search.fill("HNZ")
  await expect.poll(shown).toEqual(["TW.LONG"])
  // A search opens the matching stations so their chips can be clicked.
  await expect(chip(page, "TW.LONG.10.HNZ")).toBeVisible()
  await search.fill("bh1")
  await expect.poll(shown).toEqual(["IU.TATO"])
  await search.fill("nothing like this")
  await expect.poll(shown).toEqual([])
  await expect(page.getByText("No station matches the search.")).toBeVisible()
  await search.fill("")
  await expect.poll(shown).toEqual(["TW.NACB", "TW.KMNB", "TW.LONG", "IU.TATO"])
})

test("before the station list arrives the tab says why it is empty", async ({
  page,
}) => {
  await openShell(page)
  await showChannelsTab(page)
  await expect(page.locator("[data-panel=channels]")).toContainText(
    "No stations yet. Connect to a source or refresh stations."
  )
})

for (const size of SIZES) {
  for (const theme of THEMES) {
    test(`channels tab fits ${size.width} ${theme}`, async ({ page }) => {
      mkdirSync(shots, { recursive: true })
      await openShell(page, { ...size, theme, locale: "zh-TW" })
      await pushStations(page, STATIONS)
      await showChannelsTab(page)
      await stationRow(page, "TW.LONG").click()
      await expect(chip(page, "TW.LONG.10.HNZ")).toBeVisible()
      await assertShellLayout(page)
      await stationRow(page, "TW.NACB").click({ button: "right" })
      await expect(page.locator("[data-station-menu]")).toBeVisible()
      await page.screenshot({ path: `${shots}/${size.width}-${theme}.png` })
    })
  }
}
