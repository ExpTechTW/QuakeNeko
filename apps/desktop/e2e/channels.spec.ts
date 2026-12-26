import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import type {
  MockEngine,
  SourceStatusView,
  Station,
} from "../src/engine/client.ts"
import {
  assertShellLayout,
  blockExternal,
  DEFAULT_ROWS,
  FIXTURE_NOW,
  openShell,
  pushNotice,
  pushStations,
  SHOTS,
  SIZES,
  THEMES,
  viewportRows,
  waitReady,
} from "./helpers-shell.ts"
import { keepStoreAcrossReloads } from "./helpers-prefs.ts"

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
    "aria-selected",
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

/** Stations whose health the live window can tell from its notices. */
function healthStation(
  net: string,
  sta: string,
  loc: string,
  chas: string[],
  response = true
): Station {
  return {
    id: { net, sta },
    name: sta,
    lat: 24,
    lon: 121.5,
    channels: chas.map((cha) => ({
      loc,
      cha,
      ...(response ? { sensitivity: 6.3e8 } : {}),
    })),
  }
}

const ZNE = ["BHZ", "BHN", "BHE"]
const HEALTH_STATIONS: Station[] = [
  healthStation("TW", "OKAY", "", ZNE),
  healthStation("TW", "HALF", "", ZNE),
  healthStation("TW", "BARE", "", ZNE, false),
  healthStation("TW", "FLAG", "", ZNE),
  healthStation("TW", "DEAD", "", ZNE),
  healthStation("IU", "TATO", "00", ["BHZ", "BH1", "BH2"]),
]

/** A `stats` notice at the fixture's now with these channels live. */
async function pushLive(page: Page, live: string[]) {
  await pushNotice(page, {
    type: "stats",
    packets_per_s: 42,
    median_latency_s: 1.2,
    now: FIXTURE_NOW,
    ntp: { synced: true, offset_s: 0.002, server: "time.exptech.com.tw" },
    latency: live.map((key) => {
      const [net = "", sta = "", loc = "", cha = ""] = key.split(".")
      return { nslc: { net, sta, loc, cha }, latency_s: 4 }
    }),
  })
}

const LIVE = [
  ...["OKAY", "BARE", "FLAG"].flatMap((sta) =>
    ZNE.map((cha) => `TW.${sta}..${cha}`)
  ),
  "TW.HALF..BHZ",
  "TW.HALF..BHN",
  "IU.TATO.00.BHZ",
  "IU.TATO.00.BH1",
  "IU.TATO.00.BH2",
]

const listedStations = (page: Page) =>
  page
    .locator("[data-panel=channels] [data-station]")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getAttribute("data-station") ?? "").sort()
    )

// docs/DESIGN.md, "Left panel" and "Status and channel health": the live window
// marks each station's health, from the wave rows' channel states folded to ✓ ⚠
// ✕ (and – for no data), and sums it up on top of the tab.
test("the live window sums up station health on top; a count filters the list until clicked again", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  await pushNotice(page, { type: "stations", stations: HEALTH_STATIONS })
  await pushLive(page, LIVE)
  await pushNotice(page, {
    type: "station_qc",
    issues: [{ station: "TW.FLAG", reason: "dead_channel" }],
    channels: [],
  })
  await showChannelsTab(page)

  const summary = page.locator("[data-panel=channels] [data-health-summary]")
  const count = (level: string) =>
    summary.locator(`[data-health-filter=${level}]`)
  await expect(summary).toHaveAttribute("aria-label", "測站狀態")
  await expect(count("ok")).toHaveText("2")
  await expect(count("warn")).toHaveText("2")
  await expect(count("danger")).toHaveText("1")
  await expect(count("none")).toHaveText("1")
  // An icon and words, never colour alone.
  await expect(count("ok")).toHaveAttribute("aria-label", "正常 2")
  await expect(count("warn")).toHaveAttribute("aria-label", "注意 2")
  await expect(count("danger")).toHaveAttribute("aria-label", "異常 1")
  await expect(count("none")).toHaveAttribute("aria-label", "無資料 1")
  for (const level of ["ok", "warn", "danger", "none"]) {
    await expect(count(level).locator("svg")).toHaveCount(1)
  }
  // Under the search, above the tree.
  const search = await page.locator("[data-channel-search]").boundingBox()
  const bar = await summary.boundingBox()
  const tree = await stationRow(page, "TW.OKAY").boundingBox()
  expect(search && bar && tree).toBeTruthy()
  if (search && bar && tree) {
    expect(bar.y).toBeGreaterThanOrEqual(search.y + search.height - 1)
    expect(tree.y).toBeGreaterThanOrEqual(bar.y + bar.height - 1)
  }

  // Each station carries its mark, the wave rows' state in its tooltip.
  const mark = (id: string) =>
    station(page, id).locator("[data-station-health]")
  const marks: [string, string, string][] = [
    ["TW.OKAY", "ok", "正常：正常（就緒）"],
    ["TW.HALF", "warn", "注意：缺少分量"],
    ["TW.BARE", "warn", "注意：缺少響應"],
    ["TW.FLAG", "danger", "異常：異常（QC）"],
    ["TW.DEAD", "none", "無資料：無波形資料"],
    ["IU.TATO", "ok", "正常：正常（就緒）"],
  ]
  for (const [id, level, tip] of marks) {
    await expect(mark(id)).toHaveAttribute("data-station-health", level)
    await expect(mark(id)).toHaveAttribute("title", tip)
    await expect(mark(id)).toHaveAttribute("aria-label", tip)
  }

  const all = HEALTH_STATIONS.map(
    (item) => `${item.id.net}.${item.id.sta}`
  ).sort()
  expect(await listedStations(page)).toEqual(all)
  // A count filters the list to its stations; one is pressed at a time.
  await count("warn").click()
  await expect(count("warn")).toHaveAttribute("aria-pressed", "true")
  await expect(count("warn")).toHaveAttribute("title", "再點一下顯示全部測站")
  await expect.poll(() => listedStations(page)).toEqual(["TW.BARE", "TW.HALF"])
  await count("danger").click()
  await expect(count("danger")).toHaveAttribute("aria-pressed", "true")
  await expect(count("warn")).toHaveAttribute("aria-pressed", "false")
  await expect(count("warn")).toHaveAttribute("title", "只顯示「注意」的測站")
  await expect.poll(() => listedStations(page)).toEqual(["TW.FLAG"])
  // Clicking it again clears the filter.
  await count("danger").click()
  await expect(count("danger")).toHaveAttribute("aria-pressed", "false")
  await expect.poll(() => listedStations(page)).toEqual(all)

  // The filter and the search narrow together; the counts stay the whole list.
  await count("ok").click()
  await expect.poll(() => listedStations(page)).toEqual(["IU.TATO", "TW.OKAY"])
  await page.locator("[data-channel-search]").fill("TATO")
  await expect.poll(() => listedStations(page)).toEqual(["IU.TATO"])
  await expect(count("ok")).toHaveText("2")
  await page.locator("[data-channel-search]").fill("DEAD")
  await expect(page.locator("[data-panel=channels]")).toContainText("沒有符合")
  await page.locator("[data-channel-search]").fill("")
  await count("ok").click()
  await expect.poll(() => listedStations(page)).toEqual(all)

  // The counts follow the engine: DEAD streams again, FLAG's QC clears.
  await count("none").click()
  await expect.poll(() => listedStations(page)).toEqual(["TW.DEAD"])
  await pushLive(page, [...LIVE, ...ZNE.map((cha) => `TW.DEAD..${cha}`)])
  await pushNotice(page, { type: "station_qc", issues: [], channels: [] })
  await expect(count("ok")).toHaveText("4")
  await expect(count("danger")).toHaveText("0")
  // The pressed count stays to be cleared, though nothing is left in it.
  await expect(count("none")).toHaveText("0")
  await expect.poll(() => listedStations(page)).toEqual([])
  await count("none").click()
  await expect(count("none")).toHaveCount(0)
  await expect.poll(() => listedStations(page)).toEqual(all)
  await expect(mark("TW.DEAD")).toHaveAttribute("data-station-health", "ok")
})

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
  // One name whatever the state; aria-pressed says whether it is a row.
  await expect(on).toHaveAttribute("aria-label", "Show in waves TW.NACB..BHZ")
  await expect(chip(page, "TW.NACB..BHN")).toHaveAttribute(
    "aria-pressed",
    "false"
  )
  await expect(chip(page, "TW.NACB..BHN")).toHaveAttribute(
    "aria-label",
    "Show in waves TW.NACB..BHN"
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
  await expect(bhn).toHaveAttribute("aria-label", "Show in waves TW.NACB..BHN")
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
    "aria-selected",
    "true"
  )
  await expect(page.locator("[data-heli]")).toHaveCount(0)

  // 在地圖上顯示 switches the left panel to its map tab.
  await stationRow(page, "IU.TATO").click({ button: "right" })
  await item("map").click()
  await expect(leftTab(page, "map")).toHaveAttribute("aria-selected", "true")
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

function source(
  id: string,
  name: string,
  phase: SourceStatusView["phase"],
  streams: string[]
): SourceStatusView {
  return {
    id,
    name,
    protocol: "seedlink",
    endpoint: "",
    phase,
    detail: "",
    channels: streams.length,
    streams,
  }
}

/** Where a point sits on a MapLibre map (Web Mercator, 512 px tiles). */
function mercatorPx(
  lat: number,
  lon: number,
  center: { lat: number; lon: number },
  zoom: number,
  size: { width: number; height: number }
): { x: number; y: number } {
  const world = 512 * 2 ** zoom
  const x = (value: number) => ((value + 180) / 360) * world
  const y = (value: number) =>
    ((180 -
      (180 / Math.PI) *
        Math.log(Math.tan(Math.PI / 4 + (value * Math.PI) / 360))) /
      360) *
    world
  return {
    x: x(lon) - x(center.lon) + size.width / 2,
    y: y(lat) - y(center.lat) + size.height / 2,
  }
}

test("the server station map names the station under the pointer, and the name follows a click", async ({
  page,
}) => {
  await openChannels(page)
  await page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine
    engine.listAvailableStations = () =>
      Promise.resolve([
        {
          net: "TW",
          sta: "AAA",
          name: "Alpha",
          lat: 24,
          lon: 121.5,
          channels: ["BHZ", "BHN", "BHE"],
          subscribed: true,
        },
        {
          net: "TW",
          sta: "BBB",
          name: "Bravo",
          lat: 24,
          lon: 125,
          channels: ["HHZ"],
          subscribed: false,
        },
      ])
  })
  await pushNotice(page, {
    type: "sources",
    sources: [
      {
        ...source("src-a", "Source A", "connected", ["TW.NACB..BHZ"]),
        available_stations: 2,
      },
    ],
  })
  await page.locator("[data-browse-server-stations]").click()
  const dialog = page.locator("[data-server-stations-modal]")
  await expect(dialog).toContainText("2 stations · 1 nets")
  await dialog.locator("[data-browser-mode=map]").click()
  const canvas = dialog.locator(".maplibregl-canvas")
  await expect(canvas).toBeVisible()
  const box = await canvas.boundingBox()
  if (!box) {
    throw new Error("no map canvas")
  }
  const at = (lat: number, lon: number) => {
    const p = mercatorPx(lat, lon, { lat: 24, lon: 121.5 }, 3.5, box)
    return { x: box.x + p.x, y: box.y + p.y }
  }
  const tip = dialog.locator(".bottom-2.left-2")
  const a = at(24, 121.5)
  const b = at(24, 125)

  // The layers arrive with the style; hover until the first one answers.
  await expect
    .poll(async () => {
      await page.mouse.move(a.x + 1, a.y)
      await page.mouse.move(a.x, a.y)
      return tip.count()
    })
    .toBe(1)
  await expect(tip).toContainText("TW.AAA")
  await expect(tip).toContainText("3 ch")
  await expect(tip).toContainText("Subscribed")
  await expect(tip).toContainText("Alpha")
  await expect(canvas).toHaveCSS("cursor", "pointer")

  // Moving over the same dot keeps the same tip.
  for (const dx of [1, -1, 2, 0]) {
    await page.mouse.move(a.x + dx, a.y + 1)
    await expect(tip).toContainText("TW.AAA")
  }

  await page.mouse.move(b.x, b.y)
  await expect(tip).toContainText("TW.BBB")
  await expect(tip).toContainText("1 ch")
  await expect(tip).not.toContainText("Subscribed")

  // A click subscribes it; the next move over it says so.
  await page.mouse.click(b.x, b.y)
  await expect
    .poll(async () => {
      await page.mouse.move(b.x + 1, b.y)
      await page.mouse.move(b.x, b.y)
      return tip.textContent()
    })
    .toContain("Subscribed")
  await expect(tip).toContainText("TW.BBB")

  await page.mouse.move(b.x, b.y + 60)
  await expect(tip).toHaveCount(0)
  await expect(canvas).not.toHaveCSS("cursor", "pointer")
})

const openInstruments = (page: Page, scope: string, id: string) =>
  page.locator(`${scope} [data-station="${id}"] [data-instrument]`)

test("with sources the tree groups stations by source, and its folds and chips work", async ({
  page,
}) => {
  await openChannels(page)
  // Source A carries two NACB channels and KMNB's vertical, source B the
  // TATO vertical. Unclaimed channels join the first source, so A also lists
  // LONG and TATO's horizontals.
  await pushNotice(page, {
    type: "sources",
    sources: [
      source("src-a", "Source A", "connected", [
        "TW.NACB..BHZ",
        "TW.NACB..BHN",
        "TW.KMNB..BHZ",
      ]),
      source("src-b", "Source B", "error", ["IU.TATO.00.BHZ"]),
    ],
  })
  const a = "[data-source-group=src-a]"
  const b = "[data-source-group=src-b]"
  await expect(page.locator(`${a} > button`)).toHaveText("Source A4 stations")
  await expect(page.locator(`${b} > button`)).toHaveText("Source B1 stations")
  const idsIn = (scope: string) =>
    page
      .locator(`${scope} [data-station]`)
      .evaluateAll((nodes) =>
        nodes.map((node) => node.getAttribute("data-station"))
      )
  expect(await idsIn(a)).toEqual(["TW.NACB", "TW.KMNB", "TW.LONG", "IU.TATO"])
  expect(await idsIn(b)).toEqual(["IU.TATO"])

  // Stations with a wave row were open when the list arrived, in every source.
  await expect(openInstruments(page, a, "TW.NACB")).toHaveCount(2)
  await expect(openInstruments(page, a, "IU.TATO")).toHaveCount(1)
  await expect(openInstruments(page, b, "IU.TATO")).toHaveCount(1)
  await expect(openInstruments(page, a, "TW.LONG")).toHaveCount(0)

  // A closed station opens only under the source it was clicked in.
  await page.locator(`${a} [data-station="TW.LONG"] [data-station-row]`).click()
  await expect(openInstruments(page, a, "TW.LONG")).toHaveCount(2)
  // Closing a station opened by its rows closes it under every source; opening
  // it again opens it only where it was clicked.
  await page.locator(`${a} [data-station="IU.TATO"] [data-station-row]`).click()
  await expect(openInstruments(page, a, "IU.TATO")).toHaveCount(0)
  await expect(openInstruments(page, b, "IU.TATO")).toHaveCount(0)
  await page.locator(`${b} [data-station="IU.TATO"] [data-station-row]`).click()
  await expect(openInstruments(page, b, "IU.TATO")).toHaveCount(1)
  await expect(openInstruments(page, a, "IU.TATO")).toHaveCount(0)

  // A chip under a source toggles the row like any other chip.
  const bhz = page.locator(`${b} [data-channel="IU.TATO.00.BHZ"]`)
  await expect(bhz).toHaveAttribute("aria-pressed", "true")
  await bhz.click()
  await expect
    .poll(() => viewportRows(page))
    .toEqual(DEFAULT_ROWS.filter((nslc) => nslc !== "IU.TATO.00.BHZ"))
  await expect(bhz).toHaveAttribute("aria-pressed", "false")
  await expect(
    page.locator(`${b} [data-station="IU.TATO"] [data-in-waves]`)
  ).toHaveCount(0)
  const lonBhn = page.locator(`${a} [data-channel="TW.LONG..BHN"]`)
  await lonBhn.click()
  await expect(lonBhn).toHaveAttribute("aria-pressed", "true")
  await expect(
    page.locator(`${a} [data-station="TW.LONG"] [data-in-waves]`)
  ).toHaveCount(1)

  // The network header folds its stations under that source only.
  await page.locator(`${a} [data-network=IU] > button`).click()
  await expect(page.locator(`${a} [data-station="IU.TATO"]`)).toHaveCount(0)
  await expect(page.locator(`${b} [data-station="IU.TATO"]`)).toHaveCount(1)
  // The source header folds the whole source.
  await page.locator(`${a} > button`).click()
  await expect(page.locator(`${a} [data-station]`)).toHaveCount(0)
  await page.locator(`${a} > button`).click()
  expect(await idsIn(a)).toEqual(["TW.NACB", "TW.KMNB", "TW.LONG"])
  await expect(openInstruments(page, a, "TW.LONG")).toHaveCount(2)
})

test("open stations and chips survive a station refresh and a panel resize, and changed stations redraw", async ({
  page,
}) => {
  await openChannels(page)
  await stationRow(page, "TW.LONG").click()
  await chip(page, "TW.LONG..BHN").click()
  await expect(chip(page, "TW.LONG..BHN")).toHaveAttribute(
    "aria-pressed",
    "true"
  )
  // The same list again, as new objects: nothing changes.
  await pushStations(page, structuredClone(STATIONS))
  await expect(
    station(page, "TW.LONG").locator("[data-instrument]")
  ).toHaveCount(2)
  await expect(chip(page, "TW.LONG..BHN")).toHaveAttribute(
    "aria-pressed",
    "true"
  )
  await expect(
    stationRow(page, "TW.LONG").locator("[data-in-waves]")
  ).toHaveCount(1)

  // A station whose name or channels changed redraws.
  const changed = structuredClone(STATIONS)
  changed[2].name = "Renamed"
  changed[2].channels.push({ loc: "10", cha: "HNE" })
  await pushStations(page, changed)
  await expect(stationRow(page, "TW.LONG")).toContainText("Renamed")
  await expect(chip(page, "TW.LONG.10.HNE")).toHaveText("E")
  await expect(chip(page, "TW.LONG.10.HNE")).toHaveAttribute(
    "aria-pressed",
    "false"
  )

  // Dragging the panel edge resizes it and leaves the tree as it was.
  const panel = page.locator("[data-left-panel]")
  const edge = await page.locator("[data-left-splitter]").boundingBox()
  if (!edge) {
    throw new Error("missing splitter")
  }
  const x = edge.x + edge.width / 2
  const y = edge.y + edge.height / 2
  await page.mouse.move(x, y)
  await page.mouse.down()
  await page.mouse.move(x + 40, y, { steps: 4 })
  // Mid-drag the panel already follows the pointer.
  await expect
    .poll(async () => Math.round((await panel.boundingBox())?.width ?? 0))
    .toBe(360)
  await page.mouse.move(x + 80, y, { steps: 4 })
  await page.mouse.up()
  await expect
    .poll(async () => Math.round((await panel.boundingBox())?.width ?? 0))
    .toBe(400)
  await expect(
    station(page, "TW.LONG").locator("[data-instrument]")
  ).toHaveCount(2)
  await expect(chip(page, "TW.LONG..BHN")).toHaveAttribute(
    "aria-pressed",
    "true"
  )
  // Below the minimum it stops at 240 px.
  const edge2 = await page.locator("[data-left-splitter]").boundingBox()
  if (!edge2) {
    throw new Error("missing splitter")
  }
  await page.mouse.move(edge2.x + edge2.width / 2, y)
  await page.mouse.down()
  await page.mouse.move(edge2.x - 400, y, { steps: 4 })
  await page.mouse.up()
  await expect
    .poll(async () => Math.round((await panel.boundingBox())?.width ?? 0))
    .toBe(240)
})

test("the map is built the first time its tab is shown and draws the stations pushed before", async ({
  page,
}) => {
  // A later launch: the boot cache holds the stored layout, so the first
  // paint already shows 頻道.
  await keepStoreAcrossReloads(page)
  await openShell(page, {
    store: {
      config: [
        {
          type: "set",
          section: "workspace",
          base_revision: 0,
          patch: { left: { tab: "channels", collapsed: false } },
        },
      ],
    },
  })
  await page.reload()
  await waitReady(page)
  await expect(leftTab(page, "channels")).toHaveAttribute(
    "aria-selected",
    "true"
  )
  await pushStations(page, STATIONS)
  await expect(station(page, "TW.NACB")).toBeVisible()
  // No MapLibre map (no WebGL context, no tiles) until the tab is shown.
  await expect(page.locator("[data-map]")).toHaveCount(0)

  await leftTab(page, "map").click()
  await expect(page.locator("[data-panel=map] [data-map] canvas")).toBeVisible()
  await expect(page.locator("[data-map] [data-station-code]")).toHaveCount(
    STATIONS.length,
    { timeout: 15_000 }
  )
  await expect(
    page.locator("[data-map] [data-station-code='TW.NACB']")
  ).toHaveText("NACB")
  // Once built it stays: back to 頻道 and again to 地圖 keeps the same map.
  await page.evaluate(() => {
    ;(window as unknown as { __qnFirstMap: unknown }).__qnFirstMap =
      window.__QN_MAP
  })
  await leftTab(page, "channels").click()
  await expect(page.locator("[data-panel=channels]")).toBeVisible()
  await expect(page.locator("[data-map]")).toHaveCount(1)
  await leftTab(page, "map").click()
  await expect(page.locator("[data-panel=map] [data-map] canvas")).toBeVisible()
  expect(
    await page.evaluate(
      () =>
        (window as unknown as { __qnFirstMap: unknown }).__qnFirstMap ===
        window.__QN_MAP
    )
  ).toBe(true)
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

// Subscriptions belong to the engine (docs/STATE.md, "Subscriptions"): the live
// engine pins what the page subscribes and unpins what it unsubscribes; the
// page keeps no copy, and a manual window never touches them.

/** The mock engine's settings view, as `config_command{get}` returns it. */
const settingsView = (page: Page) =>
  page.evaluate(() =>
    (window.__QN_ENGINE as MockEngine).config({ type: "get" })
  )

/** Every `unsubscribeChannels` call the page made. */
const unsubscribeCalls = (page: Page) =>
  page.evaluate(() => (window.__QN_ENGINE as MockEngine).unsubscribeCalls)

/** The server search answers `streams`, and records each query in `__qnSearches`. */
async function serverStreams(page: Page, streams: string[]) {
  await page.evaluate((list) => {
    const engine = window.__QN_ENGINE as MockEngine
    const queries: string[] = []
    ;(window as unknown as { __qnSearches: string[] }).__qnSearches = queries
    engine.searchAvailableStreams = (query: string) => {
      queries.push(query)
      return Promise.resolve(list)
    }
  }, streams)
}

const NACB_CHANNELS = [
  "TW.NACB..BHZ",
  "TW.NACB..BHN",
  "TW.NACB..BHE",
  "TW.NACB.00.HHZ",
  "TW.NACB.00.HHN",
  "TW.NACB.00.HHE",
]

test("the stored pins are the engine's: the page does not send them", async ({
  page,
}) => {
  await openShell(page, { store: { pins: ["JP.YOJ..BHZ"] } })
  expect((await settingsView(page)).subscriptions).toEqual({
    pinned: ["JP.YOJ.--.BHZ"],
    unpinned: [],
  })
  // The engine streams its pins itself: a running source does not make
  // the page subscribe them (docs/STATE.md, "Startup").
  await pushNotice(page, {
    type: "sources",
    sources: [source("src-a", "Source A", "connected", ["TW.NACB..BHZ"])],
  })
  await page.waitForTimeout(200)
  expect(
    await page.evaluate(() => (window.__QN_ENGINE as MockEngine).subscribeCalls)
  ).toEqual([])
})

test("subscribing from the server pins the channel in the engine, not in the page", async ({
  page,
}) => {
  await openChannels(page)
  await serverStreams(page, ["JP.YOJ..BHE", "JP.YOJ..BHN", "JP.YOJ..BHZ"])
  await page.locator("[data-channel-search]").fill("YOJ")
  const matches = page.locator("[data-server-stream-matches]")
  await expect(matches).toBeVisible()
  await matches.locator('[data-subscribe-channel="JP.YOJ..BHZ"]').click()

  await expect
    .poll(async () => (await settingsView(page)).subscriptions)
    .toEqual({ pinned: ["JP.YOJ.--.BHZ"], unpinned: [] })
  await expect
    .poll(() => viewportRows(page))
    .toEqual([...DEFAULT_ROWS, "JP.YOJ..BHZ"])
})

test("unsubscribing a station in the live window unpins it in the engine", async ({
  page,
}) => {
  await openChannels(page)
  await pushNotice(page, {
    type: "sources",
    sources: [
      source("src-a", "Source A", "connected", NACB_CHANNELS.slice(0, 3)),
    ],
  })
  const menu = page.locator("[data-station-menu]")
  await stationRow(page, "TW.NACB").click({ button: "right" })
  const unsubscribe = menu.locator("[data-menu=unsubscribe]")
  await expect(unsubscribe).toHaveText("Unsubscribe station")
  await unsubscribe.click()

  // Turned off for good: discovery leaves these out from now on.
  await expect
    .poll(async () => (await settingsView(page)).subscriptions)
    .toEqual({
      pinned: [],
      unpinned: [
        "TW.NACB.--.BHE",
        "TW.NACB.--.BHN",
        "TW.NACB.--.BHZ",
        "TW.NACB.00.HHE",
        "TW.NACB.00.HHN",
        "TW.NACB.00.HHZ",
      ],
    })
  expect(await unsubscribeCalls(page)).toEqual([NACB_CHANNELS])
  await expect
    .poll(() => viewportRows(page))
    .toEqual(DEFAULT_ROWS.filter((nslc) => !nslc.startsWith("TW.NACB.")))
})

test("a manual window offers no server subscription, and its remove edits only the loaded data", async ({
  page,
}) => {
  await blockExternal(page)
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto("/harness.html?mode=manual&theme=dark&locale=en")
  await expect(page.locator("[data-manual-empty]")).toBeVisible({
    timeout: 15_000,
  })
  await serverStreams(page, ["JP.YOJ..BHZ"])
  const before = await settingsView(page)
  await pushStations(page, STATIONS)
  // Even a server's station count (the live engine's) offers nothing here.
  await pushNotice(page, {
    type: "sources",
    sources: [
      {
        ...source("src-a", "Source A", "connected", NACB_CHANNELS.slice(0, 3)),
        available_stations: 2,
      },
    ],
  })
  await showChannelsTab(page)
  await expect(page.locator("[data-browse-server-stations]")).toHaveCount(0)
  // The loaded stations are not the live source's, whose status the
  // window mirrors: no source group.
  await expect(stationRow(page, "TW.NACB")).toBeVisible()
  await expect(page.locator("[data-source-group]")).toHaveCount(0)
  // Station health is the monitor wall's: none here.
  await expect(page.locator("[data-health-summary]")).toHaveCount(0)
  await expect(page.locator("[data-station-health]")).toHaveCount(0)
  await page.locator("[data-channel-search]").fill("YOJ")
  await expect(page.locator("[data-panel=channels]")).toContainText(
    "No station matches the search."
  )
  // Past the search's debounce: the server was never asked.
  await page.waitForTimeout(400)
  await expect(page.locator("[data-server-stream-matches]")).toHaveCount(0)
  expect(
    await page.evaluate(
      () => (window as unknown as { __qnSearches: string[] }).__qnSearches
    )
  ).toEqual([])
  await page.locator("[data-channel-search]").fill("")

  // "Remove" is a dataset edit: the manual engine drops the channels, and
  // the settings, the live window's pins among them, stay as they were.
  await stationRow(page, "TW.NACB").click({ button: "right" })
  const remove = page.locator("[data-station-menu] [data-menu=unsubscribe]")
  await expect(remove).toHaveText("Remove station from workspace")
  await remove.click()
  await expect.poll(() => unsubscribeCalls(page)).toEqual([NACB_CHANNELS])
  const after = await settingsView(page)
  expect(after.revision).toBe(before.revision)
  expect(after.subscriptions).toEqual({ pinned: [], unpinned: [] })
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
