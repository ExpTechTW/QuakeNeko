import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import type { MockEngine } from "../src/engine/client.ts"
import { NTP_HOST_KEY } from "../src/engine/ntp.ts"
import {
  assertShellLayout,
  displayOffset,
  leftTab,
  LOCALES,
  modal,
  openShell,
  pick,
  pushCatalog,
  pushEvent,
  pushNotice,
  pushSaved,
  SHOTS,
  viewportWindow,
  waitReady,
  zoned,
} from "./helpers-shell.ts"

// Settings and the shortcut sheet (docs/DESIGN.md "Modals", "Keyboard"):
// display zone, NTP server, theme, language, event folder, About.

const shots = `${SHOTS}/shots-settings-v2`

/** 2024-02-29 00:00:00 UTC, 08:00:00 in Taipei. */
const EPOCH = 1_709_164_800

async function openSettings(page: Page) {
  await page.locator("[data-open=settings]").click()
  await expect(modal(page, "settings")).toBeVisible()
}

async function closeModal(page: Page) {
  await page.keyboard.press("Escape")
  await expect(page.locator("[data-overlay=modal]")).toHaveCount(0)
}

async function ntpServers(page: Page): Promise<string[]> {
  return page.evaluate(
    () => (window.__QN_ENGINE as MockEngine | undefined)?.ntpServers ?? []
  )
}

test("the display zone defaults to UTC+8, and UTC follows through every time shown", async ({
  page,
}) => {
  await openShell(page)
  await pushEvent(page, {
    revision: 1,
    dirty: true,
    picks: [pick("TW.NACB..BHZ", "P", EPOCH)],
  })
  await pushCatalog(page, {
    state: "ready",
    items: [
      {
        id: "early",
        time: EPOCH,
        lat: 23.5,
        lon: 121.4,
        depth_km: 10,
        magnitude: 4.2,
        mag_type: "mb",
        place: "Hualien, Taiwan",
      },
    ],
    fetched_at: EPOCH,
    message: null,
  })
  const pickRow = page.locator("[data-pick-row]")
  await expect.poll(() => displayOffset(page, "viewport")).toBe(28_800)
  await expect.poll(() => displayOffset(page, "helicorder")).toBe(28_800)
  await expect(pickRow).toContainText("08:00:00.000")
  await expect(page.locator("[data-clock=local]")).toBeVisible()
  await expect(page.locator("[data-clock=utc]")).toBeVisible()
  await leftTab(page, "events").click()
  await expect(page.locator("[data-catalog=early]")).toContainText(
    "02-29 08:00:00"
  )

  await openSettings(page)
  const zones = page.locator("[data-timezone]")
  const taipei = zones.getByRole("button", { name: "UTC+8 (Taipei)" })
  const utc = zones.getByRole("button", { name: "UTC", exact: true })
  await expect(zones).toHaveAttribute("data-timezone", "taipei")
  await expect(taipei).toHaveAttribute("aria-pressed", "true")
  await expect(utc).toHaveAttribute("aria-pressed", "false")
  await utc.click()
  await expect(zones).toHaveAttribute("data-timezone", "utc")
  await expect(utc).toHaveAttribute("aria-pressed", "true")
  await expect(taipei).toHaveAttribute("aria-pressed", "false")
  await closeModal(page)

  await expect.poll(() => displayOffset(page, "viewport")).toBe(0)
  await expect.poll(() => displayOffset(page, "helicorder")).toBe(0)
  await expect(pickRow).toContainText("00:00:00.000")
  await expect(pickRow).not.toContainText("08:00:00")
  await expect(page.locator("[data-catalog=early]")).toContainText(
    "02-29 00:00:00"
  )
  await expect(page.locator("[data-clock=local]")).toHaveCount(0)
  await expect(page.locator("[data-clock=utc]")).toBeVisible()

  // The time field reads the display zone too.
  const field = page.locator("[data-time-field]")
  await field.fill("2026-11-09 19:43")
  await field.press("Enter")
  const at = zoned(0, 2026, 11, 9, 19, 43)
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({
      kind: "fixed",
      t0: at - 150,
      t1: at + 150,
    })

  await page.reload()
  await waitReady(page)
  await expect.poll(() => displayOffset(page, "viewport")).toBe(0)
  await expect(page.locator("[data-clock=local]")).toHaveCount(0)
  await openSettings(page)
  await expect(page.locator("[data-timezone]")).toHaveAttribute(
    "data-timezone",
    "utc"
  )
})

test("NTP shows the server in use and Set applies a trimmed host", async ({
  page,
}) => {
  await openShell(page)
  await openSettings(page)
  const input = page.locator("[data-ntp-host]")
  const set = modal(page, "settings").getByRole("button", {
    name: "Set",
    exact: true,
  })
  await expect(input).toHaveValue("time.exptech.com.tw")
  await expect(set).toBeDisabled()
  await expect(page.locator("[data-ntp-status]")).toHaveText(
    "Synced, offset +2 ms"
  )

  const stats = (synced: boolean, offset: number) => ({
    type: "stats" as const,
    packets_per_s: 42,
    median_latency_s: 1.2,
    now: 1_794_253_734,
    ntp: { synced, offset_s: offset, server: "time.exptech.com.tw" },
    latency: [],
  })
  await pushNotice(page, stats(false, 0))
  await expect(page.locator("[data-ntp-status]")).toHaveText("Not synced")
  await pushNotice(page, stats(true, -0.015))
  await expect(page.locator("[data-ntp-status]")).toHaveText(
    "Synced, offset −15 ms"
  )

  await input.fill("")
  await expect(set).toBeDisabled()
  await input.fill("  pool.ntp.org  ")
  await expect(set).toBeEnabled()
  await set.click()
  await expect.poll(() => ntpServers(page)).toEqual(["pool.ntp.org"])
  await expect(input).toHaveValue("pool.ntp.org")

  await page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine | undefined
    if (engine) {
      engine.rejectNtp = true
    }
  })
  await input.fill("bad.example")
  await set.click()
  const error = page.locator("[data-ntp-error]")
  await expect(error).toHaveText("Invalid server name")
  await expect(error).toHaveClass(/text-danger/)
  await expect
    .poll(() => ntpServers(page))
    .toEqual(["pool.ntp.org", "bad.example"])
})

test("a saved NTP host is applied at startup", async ({ page }) => {
  await openShell(page, { storage: { [NTP_HOST_KEY]: "pool.ntp.org" } })
  await expect.poll(() => ntpServers(page)).toEqual(["pool.ntp.org"])
})

test("startup leaves NTP alone when nothing was saved", async ({ page }) => {
  await openShell(page)
  await expect.poll(() => displayOffset(page, "viewport")).toBe(28_800)
  expect(await ntpServers(page)).toEqual([])
})

test("Settings holds theme, language, the event folder, About and Quit", async ({
  page,
}) => {
  await openShell(page)
  await pushSaved(page, "/mock/QuakeNeko/events", [])
  await openSettings(page)
  const settings = modal(page, "settings")
  const html = page.locator("html")

  await expect(html).toHaveClass(/\bdark\b/)
  await settings.getByRole("button", { name: "Light", exact: true }).click()
  await expect(html).toHaveClass(/\blight\b/)
  await expect(
    settings.getByRole("button", { name: "Light", exact: true })
  ).toHaveAttribute("aria-pressed", "true")
  await settings.getByRole("button", { name: "Dark", exact: true }).click()
  await expect(html).toHaveClass(/\bdark\b/)

  await settings.getByRole("button", { name: "日本語", exact: true }).click()
  await expect(html).toHaveAttribute("lang", "ja")
  await expect(page.locator("[data-open=settings]")).toHaveAttribute(
    "aria-label",
    "設定"
  )
  await expect(
    settings.getByRole("button", { name: "ライト", exact: true })
  ).toBeVisible()
  await settings.getByRole("button", { name: "English", exact: true }).click()
  await expect(html).toHaveAttribute("lang", "en")

  await expect(settings.locator("[data-event-folder]")).toHaveText(
    "/mock/QuakeNeko/events"
  )
  await expect(settings).toContainText("About QuakeNeko")
  await expect(settings).toContainText("Version 0.1.0")
  await settings.locator("[data-quit]").click()
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (window.__QN_ENGINE as MockEngine | undefined)?.quitRequested ?? null
      )
    )
    .toBe(true)
})

/** DESIGN.md "Keyboard", by pane: the i18n key of every row. */
const BINDINGS = {
  global: [
    "keys.undo",
    "keys.redo",
    "keys.save",
    "keys.new",
    "keys.goto",
    "keys.settings",
    "keys.shortcuts",
    "keys.escape",
  ],
  wave: [
    "keys.pan",
    "keys.zoom",
    "keys.back",
    "keys.live",
    "keys.kind_wave",
    "keys.kind_spectra",
    "keys.kind_spectrogram",
    "keys.kind_particle",
    "keys.filter",
    "keys.pick",
    "keys.polarity",
    "keys.weight",
    "keys.associate",
    "keys.unassociate",
    "keys.delete",
    "keys.select_step",
    "keys.select_all",
  ],
  helicorder: ["keys.heli_scroll", "keys.heli_now"],
}

test("the shortcut sheet lists every binding, grouped by pane", async ({
  page,
}) => {
  await openShell(page)
  await page.locator("[data-open=shortcuts]").click()
  const sheet = modal(page, "shortcuts")
  await expect(sheet).toBeVisible()
  for (const [group, labels] of Object.entries(BINDINGS)) {
    const section = sheet.locator(`[data-shortcut-group=${group}]`)
    const found = await section
      .locator("[data-shortcut]")
      .evaluateAll((nodes) =>
        nodes.map((node) => node.getAttribute("data-shortcut"))
      )
    expect(found).toEqual(labels)
  }
  const row = (label: string) => sheet.locator(`[data-shortcut='${label}']`)
  const caps = (label: string) =>
    row(label)
      .locator("kbd")
      .evaluateAll((nodes) => nodes.map((node) => node.textContent ?? ""))
  expect(await caps("keys.undo")).toEqual([
    expect.stringMatching(/^(⌘|Ctrl)$/),
    "Z",
  ])
  expect(await caps("keys.redo")).toEqual([
    expect.stringMatching(/^(⇧|Shift)$/),
    expect.stringMatching(/^(⌘|Ctrl)$/),
    "Z",
  ])
  expect(await caps("keys.kind_spectra")).toEqual(["."])
  expect(await caps("keys.kind_wave")).toEqual(["W", ","])
  expect(await caps("keys.pick")).toEqual(["P", "S"])
  expect(await caps("keys.polarity")).toEqual(["C", "D", "N"])
  expect(await caps("keys.associate")).toEqual(["A"])
  expect(await caps("keys.unassociate")).toEqual(["U"])
  expect(await caps("keys.heli_now")).toEqual(["End"])
  await expect(row("keys.undo")).toContainText(
    "Undo (picks, origin and magnitudes)"
  )
  await expect(row("keys.escape")).toContainText(
    "Close menu or dialog → cancel drag → disarm P/S → clear selection"
  )
})

const MODAL_CASES = [
  ...LOCALES.map((locale) => ({
    width: 1280,
    height: 800,
    theme: "dark" as const,
    locale,
  })),
  { width: 1920, height: 1080, theme: "light" as const, locale: "en" as const },
]

for (const item of MODAL_CASES) {
  test(`settings and shortcut sheet fit ${item.width} ${item.theme} ${item.locale}`, async ({
    page,
  }) => {
    mkdirSync(shots, { recursive: true })
    const name = `${item.width}-${item.theme}-${item.locale}`
    await openShell(page, item)
    await pushSaved(
      page,
      "/Users/someone/Documents/QuakeNeko/events/a/rather/deep/folder/for/events",
      []
    )
    await openSettings(page)
    await expect(page.locator("[data-ntp-status]")).toBeVisible()
    await assertShellLayout(page)
    await page.screenshot({ path: `${shots}/${name}-settings.png` })
    await closeModal(page)

    await page.keyboard.press("?")
    await expect(modal(page, "shortcuts")).toBeVisible()
    await assertShellLayout(page)
    await page.screenshot({ path: `${shots}/${name}-shortcuts.png` })
  })
}
