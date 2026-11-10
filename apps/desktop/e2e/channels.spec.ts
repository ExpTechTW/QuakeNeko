import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import { HELICORDER_ID } from "../src/engine/client.ts"
import { assertLayout } from "./overlap.ts"

const shots = `${process.env.QN_SHOTS_DIR ?? "test-results/shots"}/shots-channels`

const START = 1_700_000_000
const LINE_S = 900

const stations = [
  {
    id: { net: "TW", sta: "NACB" },
    name: "Nanao",
    channels: [
      { loc: "", cha: "BHZ" },
      { loc: "", cha: "BHN" },
      { loc: "00", cha: "HHZ" },
    ],
  },
  {
    id: { net: "TW", sta: "KMNB" },
    name: "Kinmen",
    channels: [
      { loc: "", cha: "BHZ" },
      { loc: "", cha: "BHE" },
    ],
  },
  {
    id: { net: "TW", sta: "LONG" },
    name: "Taiwan Central Weather Administration Seismographic Station at Nanao with an unusually long official name",
    channels: [
      { loc: "", cha: "BHZ" },
      { loc: "00", cha: "HHZ" },
    ],
  },
]

function encodeFrame(meta: object, samples: number[]): Buffer {
  const json = Buffer.from(JSON.stringify(meta))
  const pad = (4 - (json.length % 4)) % 4
  const header = Buffer.alloc(12)
  header.write("QNFR", 0, "ascii")
  header.writeUInt16LE(1, 4)
  header.writeUInt32LE(json.length, 8)
  const payload = Buffer.alloc(samples.length * 4)
  const view = new DataView(
    payload.buffer,
    payload.byteOffset,
    payload.byteLength
  )
  for (let i = 0; i < samples.length; i += 1) {
    view.setFloat32(i * 4, samples[i] ?? Number.NaN, true)
  }
  return Buffer.concat([header, json, Buffer.alloc(pad), payload])
}

function heliFrame(coverage: string[][]): Buffer {
  const samples: number[] = []
  const rows = coverage.map((spans, index) => {
    samples.push(Number.NaN, Number.NaN)
    return {
      label: String(index),
      rate: 40,
      y_min: -1,
      y_max: 1,
      latency_s: null,
      mode: "columns",
      count: 1,
      coverage: spans.map((state) => ({ state, t0: 0, t1: LINE_S })),
    }
  })
  return encodeFrame(
    {
      viewport: HELICORDER_ID,
      now: START,
      t0: 0,
      t1: LINE_S,
      dt: LINE_S,
      k0: 0,
      rows,
      ticks: [],
      helicorder: {
        line_s: LINE_S,
        lines: rows.map((_, index) => START + index * LINE_S),
        now_line: null,
        now_offset_s: null,
        half: 1,
      },
    },
    samples
  )
}

async function openApp(
  page: Page,
  options: { rows?: string; theme?: string; width?: number; height?: number } = {}
) {
  await page.setViewportSize({
    width: options.width ?? 1280,
    height: options.height ?? 800,
  })
  const theme = options.theme ?? "dark"
  const rows = options.rows === undefined ? "" : `&rows=${options.rows}`
  await page.goto(
    `/harness.html?theme=${theme}&locale=en&frame=live&readback=1${rows}`
  )
  if (options.rows === "0") {
    await expect(page.locator("[data-waves-empty]")).toBeVisible({
      timeout: 15_000,
    })
  } else {
    await expect(page.getByText("NACB BHZ").first()).toBeVisible({
      timeout: 15_000,
    })
  }
}

async function pushStations(page: Page) {
  await page.evaluate((list) => {
    window.__QN_ENGINE?.pushEvent({ type: "stations", stations: list })
  }, stations)
}

async function pushFrame(page: Page, frame: Buffer) {
  await page.evaluate((encoded) => {
    const binary = atob(encoded)
    const bytes = new Uint8Array(binary.length)
    for (let i = 0; i < binary.length; i += 1) {
      bytes[i] = binary.charCodeAt(i)
    }
    window.__QN_ENGINE?.pushFrame(bytes.buffer)
  }, frame.toString("base64"))
}

async function configured(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const spec = window.__QN_ENGINE?.viewports.get("main")
    if (!spec) {
      return []
    }
    return spec.rows.map(
      (row) =>
        `${row.nslc.net}.${row.nslc.sta}.${row.nslc.loc}.${row.nslc.cha}`
    )
  })
}

async function heliNslc(page: Page): Promise<string> {
  return page.evaluate((id) => {
    const spec = window.__QN_ENGINE?.helicorders.get(id)
    if (!spec) {
      return ""
    }
    return `${spec.nslc.net}.${spec.nslc.sta}.${spec.nslc.loc}.${spec.nslc.cha}`
  }, HELICORDER_ID)
}

function channelRow(page: Page, id: string) {
  return page.locator(`[data-channel="${id}"]`)
}

function blankAnalyze() {
  return {
    mode: "analyze",
    window: { t0: 1_700_000_000, t1: 1_700_000_120 },
    channels: [],
    picks: [],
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

test("sources lists every channel, and + and ✓ add and remove it", async ({
  page,
}) => {
  await openApp(page)
  await expect.poll(() => configured(page)).toHaveLength(8)
  await pushStations(page)
  await page.locator("[data-rail=sources]").click()
  const bhn = channelRow(page, "TW.NACB..BHN")
  const bhz = channelRow(page, "TW.NACB..BHZ")
  await expect(bhn).toBeVisible()
  await expect(bhz).toBeVisible()
  await expect(channelRow(page, "TW.NACB.00.HHZ")).toContainText("00 HHZ")
  await expect(page.locator("[data-station='TW.NACB']")).toHaveAttribute(
    "aria-expanded",
    "true"
  )
  const name = page.locator("[data-station='TW.NACB'] [data-ui=label]")
  await expect(name).toHaveText("Nanao")
  await expect(name).toHaveClass(/text-muted-foreground/)

  const bhnButton = bhn.locator("button")
  await expect(bhnButton).toHaveAttribute("aria-label", "Add to waves")
  await expect(bhz.locator("button")).toHaveAttribute(
    "aria-label",
    "Remove from waves"
  )
  await expect(bhnButton).toHaveText("+")
  await expect(bhz.locator("button")).toHaveText("✓")

  await page.locator("[data-station='TW.NACB']").click()
  await expect(page.locator("[data-station='TW.NACB']")).toHaveAttribute(
    "aria-expanded",
    "false"
  )
  await expect(bhn).toHaveCount(0)
  await page.locator("[data-station='TW.NACB']").click()
  await expect(bhn).toBeVisible()

  const before = await configured(page)
  await bhn.locator("[data-ui=label]").dblclick()
  await page.waitForTimeout(250)
  expect(await configured(page)).toEqual(before)

  await bhnButton.click()
  await expect.poll(() => configured(page)).toContain("TW.NACB..BHN")
  await expect(bhnButton).toHaveAttribute("aria-label", "Remove from waves")
  await expect(bhnButton).toHaveText("✓")
  await bhnButton.click()
  await expect
    .poll(async () => (await configured(page)).includes("TW.NACB..BHN"))
    .toBe(false)
  await expect(bhnButton).toHaveAttribute("aria-label", "Add to waves")
})

test("the row menu opens a channel in the helicorder and can remove it", async ({
  page,
}) => {
  mkdirSync(shots, { recursive: true })
  await openApp(page)
  await page.locator("[data-row='TW.NACB..BHZ']").click({ button: "right" })
  const menu = page.locator("[data-row-menu]")
  await expect(menu.getByRole("menuitem", { name: "Open in helicorder" })).toBeVisible()
  await expect(menu.getByRole("menuitem", { name: "Remove this row" })).toBeVisible()
  await expect(menu.locator("[data-kind]")).toHaveCount(4)
  await page.screenshot({ path: `${shots}/menu-dark.png` })
  await menu.getByRole("menuitem", { name: "Open in helicorder" }).click()
  await expect(
    page.getByRole("button", { name: "Helicorder", exact: true })
  ).toHaveAttribute("aria-pressed", "true")
  await expect.poll(() => heliNslc(page), { timeout: 15_000 }).toBe("TW.NACB..BHZ")
  await expect(page.locator("[data-heli-channel]")).toHaveText("NACB BHZ")

  await page.getByRole("button", { name: "Waves", exact: true }).click()
  await page.locator("[data-row='TW.NACB..BHZ']").click({ button: "right" })
  await page
    .locator("[data-row-menu]")
    .getByRole("menuitem", { name: "Remove this row" })
    .click()
  await expect
    .poll(async () => (await configured(page)).includes("TW.NACB..BHZ"))
    .toBe(false)
})

test("remove is hidden for a single row and while analyzing", async ({
  page,
}) => {
  await openApp(page, { rows: "0" })
  await pushStations(page)
  await expect.poll(() => configured(page)).toEqual([])
  await page.locator("[data-rail=sources]").click()
  await channelRow(page, "TW.NACB..BHN").locator("button").click()
  await expect.poll(() => configured(page)).toEqual(["TW.NACB..BHN"])
  await page.getByRole("button", { name: "Close", exact: true }).click()
  await expect(page.locator("[data-drawer=sources]")).toHaveCount(0)
  await page.locator("[data-row='TW.KMNB..BHZ']").click({ button: "right" })
  const menu = page.locator("[data-row-menu]")
  await expect(menu.getByRole("menuitem", { name: "Open in helicorder" })).toBeVisible()
  await expect(menu.getByRole("menuitem", { name: "Remove this row" })).toHaveCount(0)
  await page.keyboard.press("Escape")

  await page.goto(
    "/harness.html?theme=dark&locale=en&frame=live&readback=1"
  )
  await expect(page.getByText("NACB BHZ").first()).toBeVisible({ timeout: 15_000 })
  await page.evaluate((event) => {
    window.__QN_ENGINE?.pushEvent({ type: "event", event })
  }, blankAnalyze())
  await expect(
    page.getByRole("button", { name: "Analyze", exact: true })
  ).toHaveAttribute("aria-pressed", "true")
  await page.locator("[data-row='TW.NACB..BHZ']").click({ button: "right" })
  await expect(
    page.locator("[data-row-menu]").getByRole("menuitem", { name: "Open in helicorder" })
  ).toBeVisible()
  await expect(
    page.locator("[data-row-menu]").getByRole("menuitem", { name: "Remove this row" })
  ).toHaveCount(0)
})

test("the helicorder follows the selected row until a pick or the row menu", async ({
  page,
}) => {
  await openApp(page)
  await pushStations(page)
  await page.getByRole("button", { name: "Helicorder", exact: true }).click()
  await expect.poll(() => heliNslc(page), { timeout: 15_000 }).toBe("TW.KMNB..BHZ")
  await expect(page.locator("[data-heli-channel]")).toHaveText("KMNB BHZ")

  await page.getByRole("button", { name: "Waves", exact: true }).click()
  await page.locator("[data-row='TW.NACB..BHZ']").click()
  await page.getByRole("button", { name: "Helicorder", exact: true }).click()
  await expect.poll(() => heliNslc(page), { timeout: 15_000 }).toBe("TW.NACB..BHZ")
  await page.locator("[data-heli-channel]").click()
  await page.getByRole("menuitem", { name: "KMNB BHE", exact: true }).click()
  await expect.poll(() => heliNslc(page), { timeout: 15_000 }).toBe("TW.KMNB..BHE")
  await expect(page.locator("[data-heli-channel]")).toHaveText("KMNB BHE")

  await page.getByRole("button", { name: "Waves", exact: true }).click()
  await page.locator("[data-row='TW.YULB..BHZ']").click()
  await page.getByRole("button", { name: "Helicorder", exact: true }).click()
  await expect.poll(() => heliNslc(page), { timeout: 15_000 }).toBe("TW.KMNB..BHE")

  await page.getByRole("button", { name: "Waves", exact: true }).click()
  await page.locator("[data-row='TW.SSLB..BHZ']").click({ button: "right" })
  await page
    .locator("[data-row-menu]")
    .getByRole("menuitem", { name: "Open in helicorder" })
    .click()
  await expect.poll(() => heliNslc(page), { timeout: 15_000 }).toBe("TW.SSLB..BHZ")
  await expect(page.locator("[data-heli-channel]")).toHaveText("SSLB BHZ")
})

test("the helicorder says when every line is empty", async ({ page }) => {
  mkdirSync(shots, { recursive: true })
  await openApp(page)
  await page.getByRole("button", { name: "Helicorder", exact: true }).click()
  await expect(page.locator("[data-heli-channel]")).toHaveText("KMNB BHZ")
  await expect(page.locator("[data-heli-empty]")).toHaveCount(0)

  await pushFrame(
    page,
    heliFrame([["empty"], ["failed"], ["empty"]])
  )
  const message = page.locator("[data-heli-empty]")
  await expect(message).toHaveText("No data for KMNB BHZ in this span")
  const plot = await page.locator("[data-heli] [data-plot]").boundingBox()
  const box = await message.boundingBox()
  expect(plot && box && plot.height).toBeTruthy()
  if (plot && box) {
    expect(Math.abs(box.x + box.width / 2 - (plot.x + plot.width / 2))).toBeLessThan(
      16
    )
    expect(Math.abs(box.y + box.height / 2 - (plot.y + plot.height / 2))).toBeLessThan(
      16
    )
  }
  await page.screenshot({ path: `${shots}/no-data-dark.png` })

  await pushFrame(page, heliFrame([[], ["empty"], ["failed"]]))
  await expect(page.locator("[data-heli-empty]")).toHaveCount(0)
  await pushFrame(page, heliFrame([["held"], ["empty"], ["failed"]]))
  await expect(page.locator("[data-heli-empty]")).toHaveCount(0)
  await pushFrame(page, heliFrame([["loading"], ["empty"]]))
  await expect(page.locator("[data-heli-empty]")).toHaveCount(0)
})

for (const item of [
  { width: 1280, height: 800, theme: "dark" },
  { width: 1280, height: 800, theme: "light" },
  { width: 1920, height: 1080, theme: "dark" },
  { width: 1920, height: 1080, theme: "light" },
]) {
  test(`channel list fits ${item.width} ${item.theme}`, async ({ page }) => {
    mkdirSync(shots, { recursive: true })
    await openApp(page, {
      theme: item.theme,
      width: item.width,
      height: item.height,
    })
    await pushStations(page)
    await page.locator("[data-rail=sources]").click()
    await expect(page.locator("[data-station='TW.LONG']")).toBeVisible()
    await expect(channelRow(page, "TW.LONG..BHZ")).toBeVisible()
    await expect(
      channelRow(page, "TW.NACB..BHZ").getByRole("button", {
        name: "Remove from waves",
      })
    ).toBeVisible()
    await assertLayout(page)
    await page.screenshot({
      path: `${shots}/${item.width}x${item.height}-${item.theme}.png`,
    })
  })
}
