import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import {
  BUILTIN_SOURCES,
  type ConfigCommand,
  type MockEngine,
} from "../src/engine/client.ts"
import {
  assertShellLayout,
  blockExternal,
  displayOffset,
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
import {
  keepStoreAcrossReloads,
  settingsSent,
  storeSettings,
  storedSettings,
} from "./helpers-prefs.ts"
import { openWave } from "./helpers-wave.ts"

// Settings (docs/DESIGN.md "Modals", "Keyboard"): one dialog with a tab per
// category (一般, 資料來源, 顯示, 自動監測, 時間與網路, 快捷鍵, 備份, 關於). ⚙ and ⌘,
// open it on 一般; `?` opens it on 快捷鍵, the editable shortcut sheet.

const shots = `${SHOTS}/shots-settings-v2`

/** 2024-02-29 00:00:00 UTC, 08:00:00 in Taipei. */
const EPOCH = 1_709_164_800

const SETTINGS_TABS = [
  "general",
  "sources",
  "display",
  "monitor",
  "time",
  "shortcuts",
  "backup",
  "about",
]

/**
 * Opens Settings on `tab`. `?` opens it on 快捷鍵, then the side nav switches.
 */
async function openSettingsTab(page: Page, tab: string) {
  await page.keyboard.press("?")
  const settings = modal(page, "settings")
  await expect(settings).toBeVisible()
  await expect(settings.locator("[data-settings-pane]")).toHaveAttribute(
    "data-settings-pane",
    "shortcuts"
  )
  const nav = settings.locator(`[data-settings-tab=${tab}]`)
  await nav.click()
  await expect(nav).toHaveAttribute("aria-selected", "true")
  await expect(settings.locator("[data-settings-pane]")).toHaveAttribute(
    "data-settings-pane",
    tab
  )
}

async function closeModal(page: Page) {
  await page.keyboard.press("Escape")
  await expect(page.locator("[data-overlay=modal]")).toHaveCount(0)
}

/** The `set{time}` patches the page sent, oldest first. */
async function timeSets(page: Page): Promise<unknown[]> {
  return page.evaluate(() =>
    ((window.__QN_ENGINE as MockEngine | undefined)?.configCommands ?? [])
      .filter((cmd) => cmd.type === "set" && cmd.section === "time")
      .map((cmd) => (cmd.type === "set" ? cmd.patch : null))
  )
}

/** `time.ntp_server` as the engine stores it. */
async function storedNtp(page: Page): Promise<string | null> {
  return page.evaluate(async () => {
    const engine = window.__QN_ENGINE as MockEngine | undefined
    return engine
      ? (await engine.config({ type: "get" })).time.ntp_server
      : null
  })
}

/** Opens a tab of the right column: 定位 (`locate`) or 事件 (`event`). */
async function rightTab(page: Page, tab: "locate" | "event") {
  const button = page.locator(`[data-event-panel] [data-right-tab=${tab}]`)
  await expect(button).toBeVisible()
  if ((await button.getAttribute("aria-selected")) !== "true") {
    await button.click()
  }
  await expect(button).toHaveAttribute("aria-selected", "true")
}

/** The 事件 tab's 挑選 table. */
async function showPicks(page: Page) {
  await rightTab(page, "event")
  const button = page.locator("[data-event-panel] [data-event-subtab=picks]")
  await expect(button).toBeVisible()
  if ((await button.getAttribute("aria-selected")) !== "true") {
    await button.click()
  }
  await expect(button).toHaveAttribute("aria-selected", "true")
}

/** Unfolds the 定位 tab's 目錄 section (it starts folded). */
async function openCatalog(page: Page) {
  const section = page.locator("[data-section=catalog]")
  await expect(section).toBeVisible()
  if ((await section.getAttribute("data-open")) !== "true") {
    await section.locator("button[aria-expanded]").first().click()
  }
  await expect(section).toHaveAttribute("data-open", "true")
}

/**
 * `assertShellLayout` with the open settings pane judged as the scroll region
 * it is (`overflow-y: auto`): rows below its fold are not spills.
 */
async function assertSettingsLayout(page: Page) {
  const marked = await page.evaluate(() => {
    const pane = document.querySelector<HTMLElement>("[data-settings-pane]")
    if (!pane || pane.hasAttribute("data-scroll")) {
      return false
    }
    pane.setAttribute("data-scroll", "")
    return true
  })
  try {
    await assertShellLayout(page)
  } finally {
    if (marked) {
      await page.evaluate(() => {
        document
          .querySelector<HTMLElement>("[data-settings-pane]")
          ?.removeAttribute("data-scroll")
      })
    }
  }
}

test("the display zone defaults to UTC+8, and UTC follows through every time shown", async ({
  page,
}) => {
  // The zone is the engine's `general.timezone` (docs/STATE.md P18), which
  // outlives the page.
  await keepStoreAcrossReloads(page)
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
  const catalogRow = page.locator("[data-catalog=early]")
  await expect.poll(() => displayOffset(page, "viewport")).toBe(28_800)
  await showPicks(page)
  await expect(pickRow).toContainText("08:00:00.000")
  await expect(page.locator("[data-clock=local]")).toBeVisible()
  await expect(page.locator("[data-clock=utc]")).toBeVisible()
  await rightTab(page, "locate")
  await openCatalog(page)
  await expect(catalogRow).toContainText("02-29 08:00:00")

  await openSettingsTab(page, "time")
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
  expect(await settingsSent(page, "general")).toEqual([{ timezone: "utc" }])
  await closeModal(page)

  await expect.poll(() => displayOffset(page, "viewport")).toBe(0)
  await expect(catalogRow).toContainText("02-29 00:00:00")
  await expect(page.locator("[data-clock=local]")).toHaveCount(0)
  await expect(page.locator("[data-clock=utc]")).toBeVisible()
  await showPicks(page)
  await expect(pickRow).toContainText("00:00:00.000")
  await expect(pickRow).not.toContainText("08:00:00")

  await page.reload()
  await waitReady(page)
  await expect.poll(() => displayOffset(page, "viewport")).toBe(0)
  await expect(page.locator("[data-clock=local]")).toHaveCount(0)
  await openSettingsTab(page, "time")
  await expect(page.locator("[data-timezone]")).toHaveAttribute(
    "data-timezone",
    "utc"
  )

  // The helicorder window follows the saved zone.
  await page.goto(
    "/harness.html?theme=dark&locale=en&frame=live&mode=helicorder&nslc=TW.NACB..BHZ"
  )
  await expect(page.locator("[data-heli]")).toBeVisible({ timeout: 15_000 })
  await expect.poll(() => displayOffset(page, "helicorder")).toBe(0)

  // So does the manual window's time field: it shows and reads the display
  // zone.
  const at = zoned(0, 2026, 11, 9, 19, 43)
  await openWave(page, { manual: { t0: at - 300, t1: at + 300 } })
  await page.locator("[data-time-field]").click()
  const picker = page.locator("[data-time-picker]")
  await expect(picker).toBeVisible()
  await expect(picker).toContainText("UTC")
  await expect(picker).not.toContainText("UTC+8")
  await expect(picker.locator("[data-time-zone]")).toHaveText("UTC")
  const input = picker.locator("[data-time-input]")
  await expect(input).toHaveValue("2026-11-09 19:43:00")
  await input.fill("19:42:00")
  await picker.locator("[data-time-submit]").click()
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({
      kind: "fixed",
      t0: at - 60 - 300,
      t1: at - 60 + 300,
    })
})

test("NTP shows the configured and the in-use server; Set stores a trimmed host in the engine", async ({
  page,
}) => {
  await openShell(page)
  await openSettingsTab(page, "time")
  const input = page.locator("[data-ntp-host]")
  const set = modal(page, "settings").getByRole("button", {
    name: "Set",
    exact: true,
  })
  const inUse = page.locator("[data-ntp-in-use]")
  // Nothing configured: the field is empty and names the built-in server;
  // the clock reports the server it uses.
  await expect(input).toHaveValue("")
  await expect(input).toHaveAttribute(
    "placeholder",
    "Built-in (time.exptech.com.tw)"
  )
  await expect(set).toBeDisabled()
  await expect(inUse).toHaveText("In use: time.exptech.com.tw")
  await expect(page.locator("[data-ntp-status]")).toHaveText(
    "Synced, offset +2 ms"
  )

  const stats = (synced: boolean, offset: number, server: string) => ({
    type: "stats" as const,
    packets_per_s: 42,
    median_latency_s: 1.2,
    now: 1_794_253_734,
    ntp: { synced, offset_s: offset, server },
    latency: [],
  })
  await pushNotice(page, stats(false, 0, "time.exptech.com.tw"))
  await expect(page.locator("[data-ntp-status]")).toHaveText("Not synced")
  await pushNotice(page, stats(true, -0.015, "time.exptech.com.tw"))
  await expect(page.locator("[data-ntp-status]")).toHaveText(
    "Synced, offset −15 ms"
  )

  await input.fill("   ")
  await expect(set).toBeDisabled()
  await input.fill("  ntp.example  ")
  await expect(set).toBeEnabled()
  await set.click()
  await expect
    .poll(() => timeSets(page))
    .toEqual([{ ntp_server: "ntp.example" }])
  await expect.poll(() => storedNtp(page)).toBe("ntp.example")
  await expect(input).toHaveValue("ntp.example")
  await expect(set).toBeDisabled()
  // The in-use line follows the clock, not the field.
  await expect(inUse).toHaveText("In use: time.exptech.com.tw")
  await pushNotice(page, stats(true, 0.001, "ntp.example"))
  await expect(inUse).toHaveText("In use: ntp.example")

  // A change from another window shows in the field.
  await page.evaluate(async () => {
    const engine = window.__QN_ENGINE as MockEngine | undefined
    await engine?.config({
      type: "set",
      section: "time",
      patch: { ntp_server: "other.example:1123" },
    })
  })
  await expect(input).toHaveValue("other.example:1123")

  // A refused host says so and changes nothing.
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
  expect(await storedNtp(page)).toBe("other.example:1123")

  // Emptying the field goes back to the built-in server.
  await page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine | undefined
    if (engine) {
      engine.rejectNtp = false
    }
  })
  await input.fill("")
  await expect(set).toBeEnabled()
  await set.click()
  await expect.poll(() => storedNtp(page)).toBeNull()
  expect((await timeSets(page)).at(-1)).toEqual({ ntp_server: null })
})

test("a stored NTP host shows in the field, without a command", async ({
  page,
}) => {
  await openShell(page, {
    store: {
      config: [
        { type: "set", section: "time", patch: { ntp_server: "ntp.example" } },
      ],
    },
  })
  await openSettingsTab(page, "time")
  await expect(page.locator("[data-ntp-host]")).toHaveValue("ntp.example")
  expect(await storedNtp(page)).toBe("ntp.example")
  expect(await timeSets(page)).toEqual([])
})

test("startup leaves NTP alone when nothing was saved", async ({ page }) => {
  await openShell(page)
  await expect.poll(() => displayOffset(page, "viewport")).toBe(28_800)
  expect(await storedNtp(page)).toBeNull()
  expect(await timeSets(page)).toEqual([])
})

/** The source commands the page sent, oldest first. */
async function sourceCommands(page: Page): Promise<ConfigCommand[]> {
  return page.evaluate(() =>
    (window.__QN_ENGINE as MockEngine).configCommands.filter((cmd) =>
      cmd.type.startsWith("source")
    )
  )
}

test("a manual window's 資料來源 shows the live sources' status and refreshes FDSN on the live engine", async ({
  page,
}) => {
  // The shell mirrors the live engine's `sources` and `status` into every
  // manual window (docs/STATE.md 3.2); source commands go to the live
  // engine from any window.
  await blockExternal(page)
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto("/harness.html?mode=manual&theme=dark&locale=en")
  await expect(page.locator("[data-manual-empty]")).toBeVisible({
    timeout: 15_000,
  })
  await pushNotice(page, {
    type: "sources",
    sources: [
      {
        id: "exptech-studio",
        name: "ExpTech Studio",
        protocol: "seedlink",
        endpoint: "",
        phase: "connected",
        detail: "",
        channels: 3,
        streams: ["TW.NACB..BHZ", "TW.NACB..BHN", "TW.NACB..BHE"],
      },
    ],
  })
  await openSettingsTab(page, "sources")
  const pane = modal(page, "settings").locator("[data-sources-settings]")
  const row = pane.locator("[data-source-row=exptech-studio]")
  await expect(row).toContainText("1 sta · 3 ch subscribed")
  // The status dot (the SeedLink transport tick is green too).
  await expect(row.locator(".rounded-full.bg-live")).toHaveCount(1)
  // The idle source shows no status.
  const idle = pane.locator("[data-source-row=earthscope-tw]")
  await expect(idle.locator(".rounded-full.bg-dim")).toHaveCount(1)
  await expect(idle.locator(".rounded-full.bg-live")).toHaveCount(0)

  await pane.locator("[data-source-edit=exptech-studio]").click()
  // The editor takes the list's place.
  const refresh = modal(page, "settings").locator("[data-source-refresh-fdsn]")
  await expect(refresh).toBeVisible()
  await refresh.click()
  await expect
    .poll(async () => (await sourceCommands(page)).at(-1))
    .toEqual({ type: "source_refresh_fdsn", id: "exptech-studio" })
})

test("資料來源 shows the engine's sources; each change is a command and Apply clears the highlight", async ({
  page,
}) => {
  // docs/STATE.md P9: the engine owns the list. A change is saved at once
  // and waits for Apply, which the engine computes (needs_apply).
  await openShell(page)
  await openSettingsTab(page, "sources")
  const pane = modal(page, "settings").locator("[data-sources-settings]")
  const apply = pane.locator("[data-sources-apply]")
  await expect(pane.locator("[data-source-row]")).toHaveCount(2)
  await expect(pane.locator("[data-source-builtin]")).toHaveCount(2)
  // Built-ins cannot be deleted; no button offers it.
  await expect(pane.locator("[data-source-delete]")).toHaveCount(0)
  await expect(apply).toHaveAttribute("data-needs-apply", "false")

  await pane.locator("[data-source-toggle=exptech-studio]").click()
  await expect(
    pane.locator("[data-source-row=exptech-studio]")
  ).toHaveAttribute("data-source-enabled", "false")
  await expect(apply).toHaveAttribute("data-needs-apply", "true")
  expect((await sourceCommands(page)).at(-1)).toMatchObject({
    type: "source_upsert",
    source: { id: "exptech-studio", enabled: false, streams: [] },
  })

  // A preset is a new, removable source.
  await pane.locator('[data-source-preset="Local SeedLink"]').click()
  const added = pane.locator('[data-source-row^="src-local-seedlink-"]')
  await expect(added).toHaveCount(1)
  await added.locator("[data-source-delete]").click()
  await expect(added).toHaveCount(0)
  const [upsert, remove] = (await sourceCommands(page)).slice(-2)
  expect(upsert).toMatchObject({
    type: "source_upsert",
    source: { name: "Local SeedLink", endpoint: "127.0.0.1:18000" },
  })
  expect(remove).toMatchObject({ type: "source_remove" })

  await apply.click()
  await expect(apply).toHaveAttribute("data-needs-apply", "false")
  expect((await sourceCommands(page)).at(-1)).toEqual({
    type: "sources_apply",
  })
})

test("資料來源 lists the stored sources in their order, enabled ones first", async ({
  page,
}) => {
  const [earthscope] = BUILTIN_SOURCES
  await openShell(page, {
    store: {
      config: [
        {
          type: "source_upsert",
          source: { ...earthscope, enabled: false },
        },
        {
          type: "source_upsert",
          source: {
            id: "my-local",
            name: "My local",
            protocol: "seedlink",
            enabled: true,
            auto_connect: false,
            endpoint: "127.0.0.1:18000",
            fdsn: "",
            discover_taiwan: false,
            filter: "",
            poll_secs: 10,
            use_seedlink: true,
            use_fdsn: false,
          },
        },
        { type: "source_move", id: "my-local", before: earthscope.id },
      ],
    },
  })
  await openSettingsTab(page, "sources")
  const pane = modal(page, "settings").locator("[data-sources-settings]")
  await expect(
    pane.locator("[data-sources-enabled-section] [data-source-row]")
  ).toHaveText([/My local/, /ExpTech Studio/])
  await expect(
    pane.locator("[data-sources-disabled-section] [data-source-row]")
  ).toHaveText([/EarthScope/])
  await expect(pane.locator("[data-source-row=my-local]")).toHaveCount(1)
  await expect(
    pane.locator("[data-source-auto-toggle=my-local]")
  ).toHaveAttribute("aria-checked", "false")
})

// The responses section of 一般 listens for native file drops only inside
// Tauri (P15), so ⚙ opens 一般 in the harness too.
test("⚙ opens Settings on 一般: theme, language and the event folder", async ({
  page,
}) => {
  await openShell(page)
  await pushSaved(
    page,
    "/Users/someone/Documents/QuakeNeko/events/a/rather/deep/folder/for/events",
    []
  )
  await page.locator("[data-open=settings]").click()
  const settings = modal(page, "settings")
  await expect(settings).toBeVisible()
  await expect(settings.locator("[data-settings-pane]")).toHaveAttribute(
    "data-settings-pane",
    "general"
  )
  await assertSettingsLayout(page)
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
    "/Users/someone/Documents/QuakeNeko/events/a/rather/deep/folder/for/events"
  )
})

// docs/STATE.md P18: theme, language and both toggles are the engine's
// `general`. Each click is one set{general} of what changed; a change made in
// another window applies at once; the next session starts with it (X1, X2).
test("一般 writes the engine's general, and follows a change from another window", async ({
  page,
}) => {
  await keepStoreAcrossReloads(page)
  await openShell(page)
  const html = page.locator("html")
  await page.locator("[data-open=settings]").click()
  const settings = modal(page, "settings")
  await expect(settings).toBeVisible()
  const background = settings.locator("[data-setting-background-run]")
  const gpu = settings.locator("[data-setting-hardware-acceleration]")
  await expect(background).toBeChecked()
  await expect(gpu).toBeChecked()

  await settings.getByRole("button", { name: "Light", exact: true }).click()
  await expect(html).toHaveClass(/\blight\b/)
  await settings.getByRole("button", { name: "Light", exact: true }).click()
  await background.uncheck()
  await gpu.uncheck()
  await expect(gpu).not.toBeChecked()
  expect(await settingsSent(page, "general")).toEqual([
    { theme: "light" },
    { run_in_background: false },
    { hardware_acceleration: false },
  ])
  // Outside the desktop shell nothing reports the running process, so no
  // restart banner shows.
  await expect(settings.locator("[data-gpu-restart]")).toHaveCount(0)
  // The page keeps no copy: the boot cache is all it writes.
  expect(await page.evaluate(() => Object.keys(localStorage))).toEqual([
    "qn.boot.v1",
  ])

  // Another window changes the look and the language.
  await storeSettings(page, {
    type: "set",
    section: "general",
    patch: { theme: "dark", locale: "ja", run_in_background: true },
  })
  await expect(html).toHaveClass(/\bdark\b/)
  await expect(html).toHaveAttribute("lang", "ja")
  await expect(
    settings.getByRole("button", { name: "ダーク", exact: true })
  ).toHaveAttribute("aria-pressed", "true")
  await expect(background).toBeChecked()

  await page.reload()
  await waitReady(page)
  await expect(html).toHaveClass(/\bdark\b/)
  await expect(html).toHaveAttribute("lang", "ja")
  expect((await storedSettings(page)).general).toEqual({
    locale: "ja",
    timezone: "taipei",
    theme: "dark",
    run_in_background: true,
    hardware_acceleration: false,
  })
  await page.locator("[data-open=settings]").click()
  await expect(gpu).not.toBeChecked()
})

/** A response epoch of `XQ.<sta>.00.HHZ` from 2020, as the store lists it. */
function responseEpoch(sta: string) {
  return {
    net: "XQ",
    sta,
    loc: "00",
    cha: "HHZ",
    start_ms: 1_577_836_800_000,
    start: 1_577_836_800,
    end: null,
    format: "stationxml",
    source_file: `${sta.toLowerCase()}.xml`,
    stage_count: 1,
    sensitivity: 4.2e8,
    input_units: "M/S",
  }
}

// D18 (P15): the response library shows the `responses` notice, which every
// window gets after an import, a download, a delete or a clear anywhere. It
// used to read the summary once and miss an import from an analysis window.
test("一般 › the response library follows imports from another window, deletes and clears", async ({
  page,
}) => {
  await openShell(page)
  await page.locator("[data-open=settings]").click()
  const settings = modal(page, "settings")
  const library = settings.locator("[data-responses-settings]")
  const counts = library.locator("[data-responses-summary]")
  await expect(counts).toHaveText("0 sta · 0 ch · 0 epochs")
  await expect(library.locator("[data-responses-last-import]")).toHaveCount(0)

  // An import in an analysis window: the summary and the rows follow.
  const epochs = [responseEpoch("QNAA"), responseEpoch("QNBB")]
  await page.evaluate((list) => {
    ;(window.__QN_ENGINE as MockEngine).addResponseEpochs(list, 2)
  }, epochs)
  await expect(counts).toHaveText("2 sta · 2 ch · 2 epochs")
  await expect(library.locator("[data-responses-last-import]")).toHaveText(
    "Last import: 2 files · +2 added · 0 overwritten"
  )
  await expect(library.locator("[data-response-row]")).toHaveCount(2)

  // A delete here.
  await library
    .locator("[data-response-row='XQ.QNAA.00.HHZ']")
    .getByTitle("Delete epoch")
    .click()
  await expect(counts).toHaveText("1 sta · 1 ch · 1 epochs")
  await expect(library.locator("[data-response-row]")).toHaveCount(1)
  await expect(
    library.locator("[data-response-row='XQ.QNBB.00.HHZ']")
  ).toBeVisible()

  // A clear here: the section is empty again.
  await library.locator("[data-settings-clear-responses]").click()
  await library.getByRole("button", { name: "Confirm clear" }).click()
  await expect(counts).toHaveText("0 sta · 0 ch · 0 epochs")
  await expect(library.locator("[data-response-row]")).toHaveCount(0)
  await expect(library.locator("[data-responses-last-import]")).toHaveCount(0)
})

test("Settings has a tab per category; About shows the version and Quit quits", async ({
  page,
}) => {
  await openShell(page)
  await openSettingsTab(page, "about")
  const settings = modal(page, "settings")
  const tabs = await settings
    .locator("[data-settings-nav] [data-settings-tab]")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getAttribute("data-settings-tab"))
    )
  expect(tabs).toEqual(SETTINGS_TABS)
  await expect(settings.locator("[data-settings-tab=about]")).toHaveText(
    "About & updates"
  )

  await expect(settings).toContainText("QuakeNeko • 0.1")
  await expect(settings).toContainText("Version 0.1")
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

/**
 * The shortcut sheet, by pane: the binding id of every editable row
 * (src/state/keybindings.ts BINDINGS), then the fixed rows (i18n key).
 */
const BINDINGS = {
  global: {
    editable: [
      "global.undo",
      "global.redo",
      "global.save",
      "global.new",
      "global.goto",
      "global.settings",
      "global.shortcuts",
    ],
    fixed: ["keys.escape"],
  },
  wave: {
    editable: [
      "wave.pan_left",
      "wave.pan_right",
      "wave.zoom_in",
      "wave.zoom_out",
      "wave.back",
      "wave.live",
      "wave.view_wave",
      "wave.view_spectra",
      "wave.view_spectrogram",
      "wave.view_particle",
      "wave.filter",
      "wave.pick_p",
      "wave.pick_s",
      "wave.polarity_up",
      "wave.polarity_down",
      "wave.polarity_unknown",
      "wave.associate",
      "wave.unassociate",
      "wave.delete",
      "wave.select_up",
      "wave.select_down",
      "wave.select_all",
    ],
    fixed: ["keys.weight"],
  },
  helicorder: {
    editable: ["heli.scroll_left", "heli.scroll_right", "heli.now"],
    fixed: [],
  },
}

test("the shortcut sheet lists every binding, grouped by pane", async ({
  page,
}) => {
  await openShell(page)
  await page.keyboard.press("?")
  const sheet = modal(page, "settings")
  await expect(sheet).toBeVisible()
  await expect(sheet.locator("[data-settings-pane]")).toHaveAttribute(
    "data-settings-pane",
    "shortcuts"
  )
  await expect(sheet.locator("[data-settings-tab=shortcuts]")).toHaveAttribute(
    "aria-selected",
    "true"
  )
  const groups = await sheet
    .locator("[data-shortcut-group]")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getAttribute("data-shortcut-group"))
    )
  expect(groups).toEqual(Object.keys(BINDINGS))
  for (const [group, { editable, fixed }] of Object.entries(BINDINGS)) {
    const section = sheet.locator(`[data-shortcut-group=${group}]`)
    const ids = (attr: string) =>
      section
        .locator(`[${attr}]`)
        .evaluateAll(
          (nodes, name) => nodes.map((node) => node.getAttribute(name)),
          attr
        )
    expect(await ids("data-shortcut")).toEqual(editable)
    expect(await ids("data-shortcut-fixed")).toEqual(fixed)
  }
  const row = (id: string) => sheet.locator(`[data-shortcut='${id}']`)
  const fixedRow = (label: string) =>
    sheet.locator(`[data-shortcut-fixed='${label}']`)
  const kbd = (locator: ReturnType<typeof row>) =>
    locator
      .locator("kbd")
      .evaluateAll((nodes) => nodes.map((node) => node.textContent ?? ""))
  const caps = (id: string) => kbd(row(id))
  const mod = expect.stringMatching(/^(⌘|Ctrl)$/)
  expect(await caps("global.undo")).toEqual([mod, "Z"])
  expect(await caps("global.redo")).toEqual([
    expect.stringMatching(/^(⇧|Shift)$/),
    mod,
    "Z",
    mod,
    "Y",
  ])
  expect(await caps("wave.view_spectra")).toEqual(["."])
  expect(await caps("wave.view_wave")).toEqual(["W", ","])
  expect(await caps("wave.pick_p")).toEqual(["P"])
  expect(await caps("wave.pick_s")).toEqual(["S"])
  expect(await caps("wave.polarity_up")).toEqual(["C"])
  expect(await caps("wave.polarity_down")).toEqual(["D"])
  expect(await caps("wave.polarity_unknown")).toEqual(["N"])
  expect(await caps("wave.associate")).toEqual(["A"])
  expect(await caps("wave.unassociate")).toEqual(["U"])
  expect(await caps("heli.now")).toEqual(["End"])
  expect(await kbd(fixedRow("keys.escape"))).toEqual(["Esc"])
  expect(await kbd(fixedRow("keys.weight"))).toEqual(["0", "4"])
  await expect(row("global.undo")).toContainText(
    "Undo (picks, origin and magnitudes)"
  )
  await expect(fixedRow("keys.escape")).toContainText(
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
    await page.keyboard.press("?")
    const settings = modal(page, "settings")
    await expect(settings.locator("[data-shortcut-group]")).toHaveCount(3)
    await assertSettingsLayout(page)
    await page.screenshot({ path: `${shots}/${name}-shortcuts.png` })

    await settings.locator("[data-settings-tab=time]").click()
    await expect(page.locator("[data-ntp-status]")).toBeVisible()
    await assertSettingsLayout(page)
    await page.screenshot({ path: `${shots}/${name}-settings.png` })

    await settings.locator("[data-settings-tab=backup]").click()
    await expect(settings.locator("[data-backup-export-list]")).toBeVisible()
    await assertSettingsLayout(page)
    await page.screenshot({ path: `${shots}/${name}-backup.png` })

    await settings.locator("[data-settings-tab=about]").click()
    await expect(settings.locator("[data-quit]")).toBeVisible()
    await assertSettingsLayout(page)
    await closeModal(page)
  })
}
