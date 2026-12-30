import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import {
  DEFAULT_MONITOR_SETTINGS,
  emptyEventItem,
  type AutoEventItem,
  type ManualWindowOptions,
  type MockEngine,
  type MonitorCommand,
  type MonitorPickItem,
  type MonitorSettings,
  type MonitorView,
  type SavedEvent,
} from "../src/engine/client.ts"
import {
  assertShellLayout,
  commands,
  eventGroup,
  expectMapCentre,
  FIXTURE_NOW,
  modal,
  openShell,
  origin,
  pick,
  pushCatalog,
  pushEvent,
  pushNotice,
  pushSaved,
  SHOTS,
  showEventGroup,
  SIZES,
  TAIPEI,
  THEMES,
  viewportWindow,
  zoned,
} from "./helpers-shell.ts"
import { stationList } from "./helpers-event.ts"
import { storedLayout } from "./helpers-prefs.ts"

// The auto monitor's page side (docs/DESIGN.md, "Auto monitor"): the top bar
// control and its popover, the settings and what they send, the 自動 list
// (the 自動 group of the live 事件 column) with unread tracking, the map
// circles (the left panel's 地圖 tab), and the alert banner on top of the
// wave pane. The mock engine records the monitor commands the page sends
// and stores the settings, as the shell does; it also runs the engine's own
// startup from the stored settings (configure, then start with autostart),
// which the page does not send (docs/STATE.md, "Startup"). Every other notice
// is pushed here.

const shots = `${SHOTS}/monitor-ui`

/** 2026-11-10 03:43:20 in Taipei, 5 min 34 s before the fixture's now. */
const AT = zoned(TAIPEI, 2026, 11, 10, 3, 43, 20)

function monitorView(extra: Partial<MonitorView> = {}): MonitorView {
  return {
    state: "running",
    stations_live: 12,
    stations_total: 18,
    last_cycle_at: AT,
    cycle_ms: 820,
    lag_s: 3.2,
    picks_10m: 14,
    events_today: 2,
    error: null,
    replay: null,
    teleseisms: [],
    ...extra,
  }
}

function auto(id: string, extra: Partial<AutoEventItem> = {}): AutoEventItem {
  const time = extra.origin?.time ?? AT
  return {
    id,
    status: "open",
    revision: 1,
    created_at: time + 20,
    updated_at: time + 40,
    magnitude: { value: 3.4, type: "ML" },
    picks: 14,
    stations: 8,
    place: null,
    path: `/mock/QuakeNeko/events/auto/${id}.xml`,
    ...extra,
    origin: {
      time,
      lat: 23.85,
      lon: 121.6,
      depth_km: 12,
      rms: 0.2,
      quality: "B",
      ...extra.origin,
    },
  }
}

/** Newest first, as the engine sends them: open, open with a place, final, withdrawn. */
const MIXED = [
  auto("qn-a", { revision: 3 }),
  auto("qn-d", {
    origin: {
      time: AT - 900,
      lat: 24.1,
      lon: 121.75,
      depth_km: 8.4,
      rms: 0.3,
      quality: "C",
    },
    magnitude: null,
    place: "花蓮縣秀林鄉",
    picks: 6,
    stations: 4,
  }),
  auto("qn-b", {
    status: "final",
    revision: 5,
    origin: {
      time: AT - 3600,
      lat: 23.3,
      lon: 121.4,
      depth_km: 21.7,
      rms: 0.4,
      quality: "A",
    },
    magnitude: { value: 4.1, type: "ML" },
  }),
  auto("qn-c", {
    status: "withdrawn",
    revision: 2,
    origin: {
      time: AT - 5400,
      lat: 22.9,
      lon: 121.1,
      depth_km: 5,
      rms: null,
      quality: null,
    },
  }),
]

function mixed(id: string): AutoEventItem {
  const found = MIXED.find((item) => item.id === id)
  if (!found) {
    throw new Error(`no event ${id}`)
  }
  return found
}

async function monitorCommands(page: Page): Promise<MonitorCommand[]> {
  return page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine | undefined
    return engine ? [...engine.monitorCommands] : []
  })
}

async function monitorTypes(page: Page): Promise<string[]> {
  return (await monitorCommands(page)).map((cmd) => cmd.type)
}

/** What the engine's own startup ran (the mock's `monitorStartup`). */
async function monitorStartup(page: Page): Promise<MonitorCommand[]> {
  return page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine | undefined
    return engine ? [...engine.monitorStartup] : []
  })
}

/** The monitor settings the engine stores (`ConfigView.monitor`). */
async function storedMonitor(page: Page): Promise<MonitorSettings | null> {
  return page.evaluate(async () => {
    const engine = window.__QN_ENGINE as MockEngine | undefined
    return engine ? (await engine.config({ type: "get" })).monitor : null
  })
}

async function pushMonitor(page: Page, extra: Partial<MonitorView> = {}) {
  await pushNotice(page, { type: "monitor", monitor: monitorView(extra) })
}

async function pushAuto(page: Page, items: AutoEventItem[]) {
  await pushNotice(page, { type: "auto_events", items })
}

/** A saved event as the engine lists it: unlocated and from no review unless `extra` says. */
function savedItem(path: string, extra: Partial<SavedEvent> = {}): SavedEvent {
  return {
    path,
    name: path.replace(/\.json$/, ""),
    time: AT - 1800,
    magnitude: 3.2,
    mag_type: "ML",
    n_picks: 6,
    located: extra.lat != null,
    lat: null,
    lon: null,
    source: null,
    ...extra,
  }
}

async function rowIds(page: Page): Promise<string[]> {
  return page
    .locator("[data-auto]")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getAttribute("data-auto") ?? "")
    )
}

async function unreadIds(page: Page): Promise<string[]> {
  return page
    .locator("[data-auto][data-auto-unread=true]")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getAttribute("data-auto") ?? "")
    )
}

function configure(settings: MonitorSettings): MonitorCommand {
  return { type: "monitor_configure", ...settings }
}

/**
 * Opens Settings on its 自動監測 tab. `?` opens the dialog on 快捷鍵; ⚙
 * opens 一般, which takes the harness page down (see settings.spec.ts).
 */
async function openMonitorSettings(page: Page) {
  await page.keyboard.press("?")
  const settings = modal(page, "settings")
  await expect(settings).toBeVisible()
  await settings.locator("[data-settings-tab=monitor]").click()
  await expect(settings.locator("[data-settings-pane]")).toHaveAttribute(
    "data-settings-pane",
    "monitor"
  )
}

test("the LED and label follow each monitor state, after the source control", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  const control = page.locator("[data-monitor-control]")
  const led = page.locator("[data-led=monitor]")
  const state = page.locator("[data-monitor-state]")
  const ledColour = () =>
    led.evaluate((node) => getComputedStyle(node).backgroundColor)

  // Nothing reported yet: no state is made up.
  await expect(control).toHaveAttribute("data-state", "unknown")
  await expect(control).toContainText("自動監測")
  await expect(state).toHaveText("—")
  await expect(led).toHaveAttribute("data-tone", "off")

  const source = await page.locator("[data-source-control]").boundingBox()
  const box = await control.boundingBox()
  expect(source && box && box.x >= source.x + source.width).toBe(true)
  expect(box?.height).toBe(22)

  const cases = [
    {
      view: "running",
      word: "運作中",
      tone: "ok",
      colour: "rgb(62, 207, 126)",
    },
    {
      view: "stopped",
      word: "已停止",
      tone: "off",
      colour: "rgb(82, 92, 102)",
    },
    {
      view: "no_data",
      word: "測站不足",
      tone: "warn",
      colour: "rgb(227, 198, 74)",
    },
    { view: "error", word: "錯誤", tone: "danger", colour: "rgb(240, 86, 74)" },
  ] as const
  for (const item of cases) {
    await pushMonitor(page, {
      state: item.view,
      error: item.view === "error" ? "picker failed" : null,
    })
    await expect(control).toHaveAttribute("data-state", item.view)
    await expect(state).toHaveText(item.word)
    await expect(control).toContainText(`自動監測·${item.word}`)
    await expect(led).toHaveAttribute("data-tone", item.tone)
    await expect.poll(ledColour).toBe(item.colour)
    if (item.view === "error") {
      await expect(state).toHaveClass(/text-danger/)
    } else {
      await expect(state).not.toHaveClass(/text-danger/)
    }
  }
})

test("the popover shows the engine's measured values, — for null, the error in danger and a replay", async ({
  page,
}) => {
  mkdirSync(shots, { recursive: true })
  await openShell(page, { locale: "zh-TW", width: 1280, height: 800 })
  const control = page.locator("[data-monitor-control]")
  const popover = page.locator("[data-monitor-popover]")
  const value = (id: string) => popover.locator(`[data-monitor-value=${id}]`)

  await control.click()
  await expect(popover).toBeVisible()
  await expect(popover.locator("[data-monitor-unreported]")).toHaveText(
    "引擎尚未回報監測狀態"
  )
  for (const id of [
    "stations",
    "last_cycle",
    "cycle_ms",
    "lag",
    "picks_10m",
    "events_today",
  ]) {
    await expect(value(id)).toHaveText("—")
  }
  await expect(popover.locator("[data-monitor-toggle]")).toHaveText("開始")

  await pushMonitor(page)
  await expect(popover.locator("[data-monitor-unreported]")).toHaveCount(0)
  await expect(popover.locator("[data-monitor-popover-state]")).toHaveText(
    "自動監測 · 運作中"
  )
  await expect(popover).toContainText("監測測站")
  await expect(value("stations")).toHaveText("12 / 18")
  await expect(popover).toContainText("上一輪")
  await expect(value("last_cycle")).toHaveText("03:43:20")
  await expect(popover).toContainText("週期耗時")
  await expect(value("cycle_ms")).toHaveText("820 ms")
  await expect(popover).toContainText("延遲")
  await expect(value("lag")).toHaveText("3.2 s")
  await expect(popover).toContainText("近 10 分鐘挑選筆數")
  await expect(value("picks_10m")).toHaveText("14")
  await expect(popover).toContainText("今日事件數")
  await expect(value("events_today")).toHaveText("2")
  await expect(popover.locator("[data-monitor-error]")).toHaveCount(0)

  // The popover sits above the workbench (MENU_POSITIONER's z-index).
  const onTop = await popover.evaluate((node) => {
    const rect = node.getBoundingClientRect()
    const hit = document.elementFromPoint(
      rect.left + rect.width / 2,
      rect.top + rect.height - 6
    )
    return hit !== null && node.contains(hit)
  })
  expect(onTop).toBe(true)
  // Let the Start → Stop button finish its 120 ms colour transition.
  await page.waitForTimeout(300)
  await page.screenshot({ path: `${shots}/popover-running.png` })

  await pushMonitor(page, {
    state: "stopped",
    last_cycle_at: null,
    cycle_ms: null,
    lag_s: null,
    picks_10m: 0,
    events_today: 0,
  })
  await expect(value("last_cycle")).toHaveText("—")
  await expect(value("cycle_ms")).toHaveText("—")
  await expect(value("lag")).toHaveText("—")
  await expect(value("picks_10m")).toHaveText("0")
  await expect(value("stations")).toHaveText("12 / 18")

  await pushMonitor(page, {
    state: "error",
    error: "auto picker: model not found",
  })
  const error = popover.locator("[data-monitor-error]")
  await expect(error).toHaveText("auto picker: model not found")
  await expect(error).toHaveClass(/text-danger/)

  // A replay shows its clock and window in the display zone.
  await pushMonitor(page, {
    replay: { t0: AT - 600, t1: AT + 300, now: AT + 75 },
  })
  await expect(popover.locator("[data-monitor-replay]")).toContainText("重播中")
  await expect(popover.locator("[data-monitor-replay-now]")).toHaveText(
    "03:44:35"
  )
  await expect(popover.locator("[data-monitor-replay-window]")).toHaveText(
    "03:33:20–03:48:20"
  )
  await expect(control.locator("[data-monitor-replaying]")).toHaveText("重播中")

  // The replay clock moves on with each report while the popover is open,
  // and the replay leaves both places when it ends.
  await pushMonitor(page, {
    replay: { t0: AT - 600, t1: AT + 300, now: AT + 80 },
  })
  await expect(popover.locator("[data-monitor-replay-now]")).toHaveText(
    "03:44:40"
  )
  await expect(control.locator("[data-monitor-replaying]")).toHaveText("重播中")
  await pushMonitor(page, { replay: null })
  await expect(popover.locator("[data-monitor-replay]")).toHaveCount(0)
  await expect(control.locator("[data-monitor-replaying]")).toHaveCount(0)

  await page.keyboard.press("Escape")
  await expect(popover).toHaveCount(0)
})

test("Start and Stop send monitor_start and monitor_stop", async ({ page }) => {
  await openShell(page, { locale: "zh-TW" })
  // Autostart is on by default: the engine's startup configures, then
  // starts. The page sends none of it.
  await expect
    .poll(async () => (await monitorStartup(page)).map((cmd) => cmd.type))
    .toEqual(["monitor_configure", "monitor_start"])
  expect(await monitorTypes(page)).toEqual([])
  await page.locator("[data-monitor-control]").click()
  const toggle = page.locator("[data-monitor-popover] [data-monitor-toggle]")

  await pushMonitor(page, { state: "stopped" })
  await expect(toggle).toHaveAttribute("data-monitor-toggle", "start")
  await expect(toggle).toHaveText("開始")
  await toggle.click()
  await expect.poll(() => monitorTypes(page)).toEqual(["monitor_start"])

  await pushMonitor(page, { state: "running" })
  await expect(toggle).toHaveText("停止")
  await toggle.click()
  await expect
    .poll(() => monitorTypes(page))
    .toEqual(["monitor_start", "monitor_stop"])

  // Too few stations or an error: the monitor is still on, so it stops.
  for (const state of ["no_data", "error"] as const) {
    await pushMonitor(page, { state })
    await expect(toggle).toHaveAttribute("data-monitor-toggle", "stop")
  }
  // The page waits for the engine: a click alone does not change the state.
  await expect(page.locator("[data-monitor-state]")).toHaveText("錯誤")
})

test("settings are validated against the engine's limits, stored by the engine and sent", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  await expect
    .poll(() => monitorStartup(page))
    .toEqual([configure(DEFAULT_MONITOR_SETTINGS), { type: "monitor_start" }])
  expect(await monitorCommands(page)).toEqual([])

  await openMonitorSettings(page)
  const settings = modal(page, "settings")
  await expect(settings.locator("[data-settings-tab=monitor]")).toHaveText(
    "自動監測"
  )
  const section = settings.locator("[data-monitor-settings]")
  const field = (id: string) => section.locator(`[data-monitor-setting=${id}]`)
  const error = (id: string) =>
    section.locator(`[data-monitor-error-for=${id}]`)
  await expect(section).toContainText("啟動時自動開始")
  await expect(field("autostart")).toBeChecked()
  await expect(section).toContainText("通知門檻")
  await expect(field("threshold")).toHaveValue("3")
  await expect(field("threshold")).toHaveAttribute("step", "0.1")
  await expect(section).toContainText("提示音")
  await expect(field("sound")).toBeChecked()
  await expect(section).toContainText("自動定位到地震時彈出視窗")
  await expect(field("popup")).toBeChecked()
  await expect(field("step")).toHaveCount(0)

  await section.locator("[data-monitor-advanced]").click()
  await expect(section.locator("[data-monitor-advanced]")).toHaveText("進階")
  await expect(section).toContainText("週期（s）")
  await expect(section).toContainText("關聯時間窗（s）")
  await expect(section).toContainText("排除測站")
  await expect(field("step")).toHaveValue("30")
  await expect(field("window")).toHaveValue("300")
  await expect(field("exclude")).toHaveValue("")

  // An invalid value says why, with the engine's ranges, and sends nothing.
  await expect(field("threshold")).toHaveAttribute("min", "-5")
  await expect(field("threshold")).toHaveAttribute("max", "10")
  await field("threshold").fill("12")
  await field("threshold").press("Enter")
  await expect(error("threshold")).toHaveText("須介於 -5 到 10 之間")
  await expect(field("threshold")).toHaveAttribute("aria-invalid", "true")
  await field("threshold").fill("3.5")
  await expect(error("threshold")).toHaveCount(0)
  await field("threshold").press("Enter")
  await expect
    .poll(async () => (await monitorCommands(page)).at(-1))
    .toEqual(configure({ ...DEFAULT_MONITOR_SETTINGS, notify_magnitude: 3.5 }))

  await field("step").fill("0")
  await field("step").press("Tab")
  await expect(error("step")).toHaveText("須介於 1 到 600 之間")
  // Leaving a valid field applies it (the window still holds two cycles).
  await field("step").fill("60")
  await field("window").fill("100")
  await expect
    .poll(async () => (await monitorCommands(page)).at(-1))
    .toMatchObject({ type: "monitor_configure", step_s: 60, window_s: 300 })
  const before = (await monitorCommands(page)).length
  await field("window").press("Enter")
  await expect(error("window")).toHaveText("至少要是週期的兩倍（120 秒）")
  await page.waitForTimeout(100)
  expect(await monitorCommands(page)).toHaveLength(before)
  await field("window").fill("600")
  await field("window").press("Enter")
  await expect
    .poll(async () => (await monitorCommands(page)).at(-1))
    .toMatchObject({ type: "monitor_configure", step_s: 60, window_s: 600 })

  await field("exclude").fill("TW.NACB, bad")
  await field("exclude").press("Enter")
  await expect(error("exclude")).toHaveText("「bad」不是 NET.STA 測站代碼")
  await field("exclude").fill("tw.nacb, IU.TATO")
  await field("exclude").press("Tab")
  await expect
    .poll(async () => (await monitorCommands(page)).at(-1))
    .toMatchObject({ exclude: ["TW.NACB", "IU.TATO"] })

  await field("sound").uncheck()
  await expect
    .poll(async () => (await monitorCommands(page)).at(-1))
    .toMatchObject({ sound: false, popup: true, autostart: true })
  await field("popup").uncheck()
  await expect
    .poll(async () => (await monitorCommands(page)).at(-1))
    .toMatchObject({ sound: false, popup: false, autostart: true })
  await field("autostart").uncheck()
  const saved: MonitorSettings = {
    step_s: 60,
    window_s: 600,
    notify_magnitude: 3.5,
    sound: false,
    popup: false,
    autostart: false,
    exclude: ["TW.NACB", "IU.TATO"],
  }
  await expect
    .poll(async () => (await monitorCommands(page)).at(-1))
    .toEqual(configure(saved))
  // The engine stores them; the page keeps no copy of its own.
  await expect.poll(() => storedMonitor(page)).toEqual(saved)

  // A typed value that was never confirmed still applies when the dialog closes.
  await field("threshold").fill("4")
  await page.keyboard.press("Escape")
  await expect(settings).toHaveCount(0)
  await expect
    .poll(async () => (await monitorCommands(page)).at(-1))
    .toEqual(configure({ ...saved, notify_magnitude: 4 }))
  await expect
    .poll(() => storedMonitor(page))
    .toEqual({ ...saved, notify_magnitude: 4 })
  // The startup ran once, before any of it; nothing ran it again.
  expect(await monitorStartup(page)).toHaveLength(2)

  // The form shows what the engine stored, also a change from another
  // window, and sends nothing back for a field it did not edit.
  await openMonitorSettings(page)
  await expect(field("threshold")).toHaveValue("4")
  await expect(field("autostart")).not.toBeChecked()
  await page.evaluate(
    async (next) => {
      const engine = window.__QN_ENGINE as MockEngine | undefined
      await engine?.monitor(next)
    },
    configure({ ...saved, notify_magnitude: 5 })
  )
  await expect(field("threshold")).toHaveValue("5")
  const sent = (await monitorCommands(page)).length
  await page.keyboard.press("Escape")
  await expect(settings).toHaveCount(0)
  await page.waitForTimeout(200)
  expect(await monitorCommands(page)).toHaveLength(sent)
})

test("the engine's startup uses the stored settings: configures, and starts only with autostart", async ({
  page,
}) => {
  const seeded: MonitorSettings = {
    step_s: 60,
    window_s: 600,
    notify_magnitude: 4,
    sound: false,
    popup: false,
    autostart: false,
    exclude: ["TW.NACB"],
  }
  await openShell(page, { locale: "zh-TW", store: { monitor: seeded } })
  // Without autostart the engine only configures; the page sends nothing.
  await expect.poll(() => monitorStartup(page)).toEqual([configure(seeded)])
  await expect.poll(() => storedMonitor(page)).toEqual(seeded)
  await page.waitForTimeout(200)
  expect(await monitorStartup(page)).toEqual([configure(seeded)])
  expect(await monitorCommands(page)).toEqual([])
  await openMonitorSettings(page)
  const section = modal(page, "settings").locator("[data-monitor-settings]")
  await expect(section.locator("[data-monitor-setting=threshold]")).toHaveValue(
    "4"
  )
  await expect(
    section.locator("[data-monitor-setting=autostart]")
  ).not.toBeChecked()
  await page.keyboard.press("Escape")
  await page.waitForTimeout(100)
  expect(await monitorCommands(page)).toEqual([])
})

test("with autostart stored the engine's startup configures, then starts", async ({
  page,
}) => {
  const seeded: MonitorSettings = {
    ...DEFAULT_MONITOR_SETTINGS,
    notify_magnitude: 4.5,
    autostart: true,
  }
  await openShell(page, { locale: "zh-TW", store: { monitor: seeded } })
  await expect
    .poll(() => monitorStartup(page))
    .toEqual([configure(seeded), { type: "monitor_start" }])
  expect(await monitorCommands(page)).toEqual([])
})

test("the 自動 list: newest first, status chips, unread dots and the filter's badge, withdrawn muted", async ({
  page,
}) => {
  mkdirSync(shots, { recursive: true })
  await openShell(page, { locale: "zh-TW", width: 1280, height: 800 })
  // 自動 is the 事件 column's first group and the one shown at start; the
  // monitor moves no panel.
  await pushMonitor(page)
  const first = await page
    .locator("[data-event-panel] [data-event-group]")
    .first()
    .getAttribute("data-event-group")
  expect(first).toBe("auto")
  await expect(eventGroup(page, "auto")).toHaveAttribute("aria-pressed", "true")
  // Another group shown: the 自動 filter button counts what is unread.
  await showEventGroup(page, "catalog")
  const badge = eventGroup(page, "auto").locator("[data-auto-badge]")
  await pushAuto(page, MIXED)
  // The withdrawn event is not counted.
  await expect(badge).toHaveText("3")

  await showEventGroup(page, "auto")
  const section = page.locator("[data-section=auto]")
  await expect(section).toBeVisible()
  await expect(badge).toHaveCount(0)
  expect(await rowIds(page)).toEqual(["qn-a", "qn-d", "qn-b", "qn-c"])
  // The group's header with the monitor state.
  await expect(section.locator("[data-auto-monitor]")).toHaveText("運作中")

  const row = (id: string) => page.locator(`[data-auto=${id}]`)
  await expect(row("qn-a")).toContainText("ML 3.4")
  await expect(row("qn-a")).toContainText("11-10 03:43:20")
  await expect(row("qn-a").locator("[data-auto-place]")).toHaveText(
    "23.85°N 121.60°E"
  )
  await expect(row("qn-a").locator("[data-auto-facts]")).toHaveText(
    "12.0 kmB14/8"
  )
  await expect(row("qn-d").locator("[data-auto-place]")).toHaveText(
    "花蓮縣秀林鄉"
  )
  await expect(row("qn-d")).toContainText("—")
  await expect(row("qn-d").locator("[data-auto-facts]")).toHaveText(
    "8.4 kmC6/4"
  )
  await expect(row("qn-b")).toContainText("ML 4.1")
  await expect(row("qn-a").locator("[data-auto-chip]")).toHaveText("更新中 r3")
  await expect(row("qn-d").locator("[data-auto-chip]")).toHaveText("更新中 r1")
  await expect(row("qn-b").locator("[data-auto-chip]")).toHaveText("定案")
  await expect(row("qn-c").locator("[data-auto-chip]")).toHaveText("撤銷")
  await expect(row("qn-c")).toHaveAttribute("data-status", "withdrawn")
  // The muting sits on the row's wrapper (with its share and delete buttons).
  const opacity = (id: string) =>
    row(id).evaluate((node) => {
      let value = 1
      for (
        let at: Element | null = node;
        at && !at.matches("[data-section]");
        at = at.parentElement
      ) {
        value *= Number(getComputedStyle(at).opacity)
      }
      return value
    })
  expect(await opacity("qn-c")).toBeLessThan(0.75)
  expect(await opacity("qn-a")).toBe(1)

  // Arrived since the list was last viewed: everything but the withdrawn one.
  expect(await unreadIds(page)).toEqual(["qn-a", "qn-d", "qn-b"])
  await expect(row("qn-a").locator("[data-auto-dot=true]")).toBeVisible()
  await page.screenshot({ path: `${shots}/auto-list.png` })

  // Viewed: coming back shows no dots.
  await showEventGroup(page, "catalog")
  await expect(badge).toHaveCount(0)
  await showEventGroup(page, "auto")
  expect(await unreadIds(page)).toEqual([])

  // A change and a new event while the list is away.
  await showEventGroup(page, "catalog")
  const changed = auto("qn-a", {
    revision: 4,
    magnitude: { value: 3.6, type: "ML" },
  })
  const fresh = auto("qn-e", {
    origin: {
      time: AT + 60,
      lat: 23.6,
      lon: 121.5,
      depth_km: 15,
      rms: 0.2,
      quality: "B",
    },
  })
  const kept = [mixed("qn-d"), mixed("qn-b"), mixed("qn-c")]
  await pushAuto(page, [fresh, changed, ...kept])
  await expect(badge).toHaveText("2")
  await showEventGroup(page, "auto")
  await expect(badge).toHaveCount(0)
  expect(await unreadIds(page)).toEqual(["qn-e", "qn-a"])
  await expect(row("qn-a").locator("[data-auto-chip]")).toHaveText("更新中 r4")

  // While the list is shown a new event gets its dot but no badge.
  const later = auto("qn-f", {
    origin: {
      time: AT + 120,
      lat: 23.7,
      lon: 121.4,
      depth_km: 9,
      rms: 0.2,
      quality: "B",
    },
  })
  await pushAuto(page, [later, fresh, changed, ...kept])
  await expect(row("qn-f")).toHaveAttribute("data-auto-unread", "true")
  await page.waitForTimeout(100)
  await expect(badge).toHaveCount(0)

  // The seen revisions persist with the workspace, in the engine's store
  // (docs/STATE.md, "The main window's layout"), 1 s after the last change.
  await expect
    .poll(async () => (await storedLayout(page))?.auto_seen)
    .toMatchObject({ "qn-a": 4, "qn-e": 1, "qn-f": 1 })

  // Empty: say so, and how to start when the monitor is off.
  await pushAuto(page, [])
  const empty = section.locator("[data-auto-empty]")
  await expect(empty).toContainText("尚無自動事件")
  await expect(empty).not.toContainText("自動監測")
  await expect(empty.locator("[data-auto-start]")).toHaveCount(0)
  // The monitor turning off moves no panel: the right column stays open on
  // 自動, whose list says how to start, and its Start button starts.
  const panel = page.locator("[data-event-panel]")
  await pushMonitor(page, { state: "stopped" })
  await expect(page.locator("[data-monitor-control]")).toHaveAttribute(
    "data-state",
    "stopped"
  )
  await expect(panel).toHaveAttribute("data-panel-collapsed", "false")
  await expect(eventGroup(page, "auto")).toHaveAttribute("aria-pressed", "true")
  await expect(empty).toContainText("在上方列的「自動監測」按開始")
  await empty.locator("[data-auto-start]").click()
  await expect
    .poll(async () => (await monitorCommands(page)).at(-1))
    .toEqual({ type: "monitor_start" })
})

/**
 * What the left panel and the right column show: their fold and selected
 * tab, or for the live 事件 column, which has no tabs, its shown group.
 */
async function panels(page: Page) {
  return page.evaluate(() => {
    const at = (selector: string, tab: string, chosen: string) => {
      const panel = document.querySelector(selector)
      return {
        collapsed: panel?.getAttribute("data-panel-collapsed") ?? null,
        tab:
          panel?.querySelector(`[${tab}][${chosen}=true]`)?.getAttribute(tab) ??
          null,
      }
    }
    return {
      left: at("[data-left-panel]", "data-tab", "aria-selected"),
      right: at("[data-event-panel]", "data-event-group", "aria-pressed"),
    }
  })
}

// Nothing reorganises itself (docs/DESIGN.md, principle 5): starting or
// stopping the monitor leaves the left tab, the right column's group and both
// folds as the user left them. Each layout below is one the monitor's old
// layout patch would have changed.
test("starting and stopping the monitor moves no panel", async ({ page }) => {
  await openShell(page, { locale: "zh-TW" })
  const control = page.locator("[data-monitor-control]")
  const left = page.locator("[data-left-panel]")
  const right = page.locator("[data-event-panel]")
  const monitor = async (state: MonitorView["state"]) => {
    await pushMonitor(page, { state })
    await expect(control).toHaveAttribute("data-state", state)
    // Give a reaction to the notice time to show.
    await page.waitForTimeout(150)
  }

  // 頻道 open, the right column folded; the monitor starts.
  await left.locator("[data-tab=channels]").click()
  await right.locator("[data-event-toggle]").click()
  const channelsFolded = {
    left: { collapsed: "false", tab: "channels" },
    right: { collapsed: "true", tab: null },
  }
  expect(await panels(page)).toEqual(channelsFolded)
  await monitor("running")
  expect(await panels(page)).toEqual(channelsFolded)
  await monitor("stopped")
  expect(await panels(page)).toEqual(channelsFolded)

  // The left panel folded, the right column open on 目錄 with an event
  // open; the monitor starts, stops, and starts again.
  await pushEvent(page, {
    revision: 1,
    picks: [pick("TW.NACB..BHZ", "P", AT + 4)],
  })
  await right.locator("[data-event-toggle]").click()
  await showEventGroup(page, "catalog")
  await left.locator("[data-panel-toggle]").click()
  const eventOpen = {
    left: { collapsed: "true", tab: null },
    right: { collapsed: "false", tab: "catalog" },
  }
  expect(await panels(page)).toEqual(eventOpen)
  await monitor("running")
  expect(await panels(page)).toEqual(eventOpen)
  await monitor("stopped")
  expect(await panels(page)).toEqual(eventOpen)
  await monitor("no_data")
  expect(await panels(page)).toEqual(eventOpen)

  // 地圖 and 自動 open; the monitor stops.
  await left.locator("[data-tab=map]").click()
  await showEventGroup(page, "auto")
  const mapLocate = {
    left: { collapsed: "false", tab: "map" },
    right: { collapsed: "false", tab: "auto" },
  }
  expect(await panels(page)).toEqual(mapLocate)
  await monitor("stopped")
  expect(await panels(page)).toEqual(mapLocate)

  // The store holds the user's layout, not a patched one (the live column's
  // group is the page's own, not stored).
  await expect
    .poll(() => storedLayout(page))
    .toMatchObject({
      left: { tab: "map", collapsed: false },
      event_panel: { collapsed: false },
    })
})

test("a row opens the automatic event at once, also when the current event is dirty", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  await pushMonitor(page)
  await pushAuto(page, MIXED)
  await showEventGroup(page, "auto")
  const row = (id: string) => page.locator(`[data-auto=${id}]`)
  const autoOpens = async () =>
    (await commands(page)).filter((cmd) => cmd.type === "open_auto_event")

  // An event with the same origin is not the automatic one: only the
  // engine's `auto_id` marks a row as opened.
  await pushEvent(page, {
    revision: 3,
    origin: origin({ time: AT, lat: 23.85, lon: 121.6 }),
  })
  await expect(row("qn-a")).toHaveAttribute("data-opened", "false")

  await row("qn-a").click()
  await expect(modal(page, "confirm")).toHaveCount(0)
  await expect
    .poll(autoOpens)
    .toEqual([{ type: "open_auto_event", id: "qn-a" }])
  await expect(row("qn-a")).toHaveAttribute("data-opened", "false")

  // The engine answers: the automatic event is the current event, no path.
  const t0 = AT - 30
  const t1 = AT + 150
  await pushEvent(page, {
    revision: 7,
    auto_id: "qn-a",
    picks: [pick("TW.NACB..BHZ", "P", AT + 4)],
    origin: origin({ time: AT, lat: 23.85, lon: 121.6 }),
    scope: {
      t0,
      t1,
      channels: ["TW.NACB..BHZ", "TW.NACB..BHN", "TW.NACB..BHE"],
    },
  })
  await expect(row("qn-a")).toHaveAttribute("data-opened", "true")
  await expect(row("qn-b")).toHaveAttribute("data-opened", "false")
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({ kind: "fixed", t0, t1 })

  // Edited: it stays the opened one, and opening another one still sends at
  // once (nothing is discarded: the edited event stays in the workspace).
  await pushEvent(page, {
    revision: 8,
    auto_id: "qn-a",
    dirty: true,
    picks: [
      pick("TW.NACB..BHZ", "P", AT + 4),
      pick("TW.NACB..BHZ", "S", AT + 9),
    ],
    origin: origin({ time: AT, lat: 23.85, lon: 121.6 }),
  })
  await expect(row("qn-a")).toHaveAttribute("data-opened", "true")
  await row("qn-b").click()
  await expect.poll(autoOpens).toEqual([
    { type: "open_auto_event", id: "qn-a" },
    { type: "open_auto_event", id: "qn-b" },
  ])
  await expect(page.locator("[data-confirm]")).toHaveCount(0)
  expect(
    (await commands(page)).filter((cmd) => cmd.type === "save_event")
  ).toHaveLength(0)
  await pushEvent(page, {
    revision: 9,
    current_id: "e2",
    events: [
      {
        ...emptyEventItem("e1", 1),
        auto_id: "qn-a",
        dirty: true,
        n_picks: 2,
      },
    ],
    auto_id: "qn-b",
    origin: origin({ time: AT - 3600, lat: 23.3, lon: 121.4 }),
    scope: { t0: AT - 3630, t1: AT - 3450, channels: ["TW.NACB..BHZ"] },
  })
  await expect(row("qn-b")).toHaveAttribute("data-opened", "true")
  await expect(row("qn-a")).toHaveAttribute("data-opened", "false")
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({ kind: "fixed", t0: AT - 3630, t1: AT - 3450 })
  // The live window has no event list (清單 is manual only), so the edited
  // e1 kept in the workspace is not shown here.

  // A new event (or any other open) clears it, and no row stays marked.
  await pushEvent(page, { revision: 10, auto_id: null })
  await expect(page.locator("[data-auto][data-opened=true]")).toHaveCount(0)
})

// A row click is not asking for the map (docs/DESIGN.md principle 5): it
// opens the event and points the map's camera at it; the left panel keeps
// its tab and fold, and 地圖 shows the event when the user opens it. The
// alert banner's 地圖 still switches (`地圖 shows the alert's event …`).
test("an event row points the map's camera at its event and leaves the left panel as the user left it", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  await pushMonitor(page)
  await pushAuto(page, MIXED)
  await pushCatalog(page, {
    state: "ready",
    items: [
      {
        id: "us-row",
        time: AT - 7200,
        lat: 22.4,
        lon: 120.5,
        depth_km: 10,
        magnitude: 4.6,
        mag_type: "mb",
        place: "Pingtung, Taiwan",
      },
    ],
    fetched_at: AT,
    message: null,
  })
  await pushSaved(page, "/mock/QuakeNeko/events", [
    savedItem("row.json", { lat: 24.6, lon: 121.9 }),
  ])
  const left = page.locator("[data-left-panel]")
  const tab = (id: "channels" | "map") => left.locator(`[data-tab=${id}]`)
  const showTab = async (id: "channels" | "map") => {
    await tab(id).click()
    await expect(tab(id)).toHaveAttribute("aria-selected", "true")
  }
  const toggleLeft = async (collapsed: "true" | "false") => {
    await left.locator("[data-panel-toggle]").click()
    await expect(left).toHaveAttribute("data-panel-collapsed", collapsed)
  }
  const opens = async () =>
    (await commands(page)).filter((cmd) =>
      ["open_auto_event", "load_catalog_event", "open_event"].includes(cmd.type)
    )
  // After a quiet moment, the left panel is still as the user left it.
  const leftAsLeft = async (expected: {
    collapsed: "true" | "false"
    tab: string | null
  }) => {
    await page.waitForTimeout(400)
    expect((await panels(page)).left).toEqual(expected)
  }

  // On 測站, unfolded: an 自動 row opens its event and moves the camera only.
  await showTab("channels")
  await showEventGroup(page, "auto")
  await page.locator("[data-auto=qn-b]").click()
  await expect.poll(opens).toEqual([{ type: "open_auto_event", id: "qn-b" }])
  await leftAsLeft({ collapsed: "false", tab: "channels" })
  await showTab("map")
  await expectMapCentre(page, 23.3, 121.4)

  // Folded: the 自動, 目錄 and 已存 rows leave it folded.
  await showTab("channels")
  await toggleLeft("true")
  await page.locator("[data-auto=qn-d]").click()
  await expect.poll(async () => (await opens()).length).toBe(2)
  await leftAsLeft({ collapsed: "true", tab: null })
  await showEventGroup(page, "catalog")
  await page.locator("[data-catalog=us-row]").click()
  await expect
    .poll(async () => (await opens()).at(-1))
    .toEqual({ type: "load_catalog_event", id: "us-row" })
  await leftAsLeft({ collapsed: "true", tab: null })
  await showEventGroup(page, "saved")
  await page.locator("[data-saved='row.json']").click()
  await expect
    .poll(async () => (await opens()).at(-1))
    .toEqual({ type: "open_event", path: "row.json" })
  await leftAsLeft({ collapsed: "true", tab: null })
  // Unfolded by the user: still 測站, and 地圖 shows the last row's event.
  await toggleLeft("false")
  await expect(tab("channels")).toHaveAttribute("aria-selected", "true")
  await showTab("map")
  await expectMapCentre(page, 24.6, 121.9)

  // On 地圖: a row moves the camera and the tab stays.
  await showEventGroup(page, "catalog")
  await page.locator("[data-catalog=us-row]").click()
  await expectMapCentre(page, 22.4, 120.5)
  await leftAsLeft({ collapsed: "false", tab: "map" })
})

test("an automatic event shows 已審閱 once a saved event reviewed from it is listed", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  await pushMonitor(page)
  await pushAuto(page, MIXED)
  await showEventGroup(page, "auto")
  const dir = "/mock/QuakeNeko/events"
  const row = (id: string) => page.locator(`[data-auto=${id}]`)
  const chip = (id: string) => row(id).locator("[data-auto-reviewed-chip]")
  const chips = page.locator("[data-auto-reviewed-chip]")

  // Saved events without a source mark nothing.
  await pushSaved(page, dir, [savedItem("plain.json")])
  await expect(
    eventGroup(page, "saved").locator("[data-group-count]")
  ).toHaveText("1")
  await expect(chips).toHaveCount(0)
  await expect(row("qn-b")).toHaveAttribute("data-auto-reviewed", "false")

  // A listing with a review of qn-b (a save in any window refreshes every
  // window's list): its row says so, in the ok colour, beside its status.
  await pushSaved(page, dir, [
    savedItem("review.json", { source: { kind: "auto", id: "qn-b" } }),
    savedItem("plain.json"),
  ])
  await expect(chip("qn-b")).toHaveText("已審閱")
  await expect(chip("qn-b")).toHaveAttribute(
    "aria-label",
    "已審閱：這個自動事件已審閱並儲存"
  )
  await expect(chip("qn-b")).toHaveAttribute("role", "img")
  await expect(row("qn-b")).toHaveAttribute("data-auto-reviewed", "true")
  await expect(chips).toHaveCount(1)
  await expect(row("qn-b").locator("[data-auto-chip]")).toHaveText("定案")
  expect(
    await chip("qn-b").evaluate((node) => getComputedStyle(node).color)
  ).toBe("rgb(62, 207, 126)")
  await assertShellLayout(page)

  // Saved in this window: the event opened from the monitor is written with
  // its automatic id, and the engine's new listing marks that row instead.
  await pushEvent(page, {
    revision: 2,
    auto_id: "qn-a",
    picks: [pick("TW.NACB..BHZ", "P", AT + 4)],
    origin: origin({ time: AT, lat: 23.85, lon: 121.6 }),
  })
  await page.evaluate(() =>
    (window.__QN_ENGINE as MockEngine | undefined)?.event({
      type: "save_event",
    })
  )
  await expect(chip("qn-a")).toHaveText("已審閱")
  await expect(chips).toHaveCount(1)

  // Gone from the folder: the next listing drops the mark.
  await pushSaved(page, dir, [savedItem("plain.json")])
  await expect(chips).toHaveCount(0)
})

test("a monitor error shows on the 自動 filter and its error line, and in the list's header", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  await pushMonitor(page)
  await pushAuto(page, MIXED)
  await showEventGroup(page, "saved")
  const line = page.locator("[data-event-panel] [data-group-error=auto]")
  const failed = eventGroup(page, "auto").locator("[data-group-failed]")
  await expect(line).toHaveCount(0)
  await expect(failed).toHaveCount(0)

  // Nothing unfolded: ✕ on 自動 and the line with the engine's text.
  await pushMonitor(page, { state: "error", error: "picker crashed" })
  await expect(failed).toBeVisible()
  await expect(line).toHaveText("自動：picker crashed")
  await expect(eventGroup(page, "saved")).toHaveAttribute(
    "aria-pressed",
    "true"
  )

  // On 自動 the list's own header says it instead.
  await showEventGroup(page, "auto")
  await expect(line).toHaveCount(0)
  const header = page.locator("[data-section=auto] [data-auto-monitor]")
  await expect(header).toHaveAttribute("data-auto-monitor", "error")
  await expect(header).toContainText("錯誤")
  await expect(header.locator("[data-auto-error]")).toHaveText("picker crashed")

  // Running again clears it.
  await pushMonitor(page)
  await expect(failed).toHaveCount(0)
  await expect(header.locator("[data-auto-error]")).toHaveCount(0)
})

async function autoFeatures(page: Page) {
  return page.evaluate(() => {
    const map = window.__QN_MAP
    const found = new Map<
      string,
      { status: string; newest: boolean; opened: boolean }
    >()
    for (const feature of map?.querySourceFeatures("auto") ?? []) {
      const id = feature.properties?.id
      if (typeof id === "string") {
        found.set(id, {
          status: String(feature.properties?.status),
          newest: feature.properties?.newest === true,
          opened: feature.properties?.opened === true,
        })
      }
    }
    return Object.fromEntries([...found].sort(([a], [b]) => a.localeCompare(b)))
  })
}

test("a new automatic location centres the map on its epicentre once", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" })
  await openShell(page, { locale: "zh-TW" })
  // Monitor first, then the retained baseline, while the map is still
  // hidden: mounting the map afterwards seeds its seen set with qn-b, so
  // the baseline does not centre the map.
  await pushMonitor(page)
  await pushAuto(page, [mixed("qn-b")])
  await page.locator("[data-left-panel] [data-tab=map]").click()
  await expect(page.locator("[data-left-panel] [data-tab=map]")).toHaveAttribute(
    "aria-selected",
    "true"
  )
  await expect.poll(() => autoFeatures(page)).toHaveProperty("qn-b")
  await expectMapCentre(page, 23.65, 121)

  const fresh = auto("fresh")
  await pushAuto(page, [fresh, mixed("qn-b")])
  await expectMapCentre(page, fresh.origin.lat, fresh.origin.lon)

  await page.evaluate(() => window.__QN_MAP?.jumpTo({ center: [121, 24] }))
  await pushAuto(page, [{ ...fresh, revision: 2, status: "final" }])
  await expect
    .poll(async () => (await autoFeatures(page)).fresh?.status)
    .toBe("final")
  await expectMapCentre(page, 24, 121)
})

test("returning from replay to live does not refocus the map on a seen automatic location", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" })
  await openShell(page, { locale: "zh-TW" })
  // Monitor first, then a seen live event, while the map is still hidden:
  // mounting the map afterwards seeds its seen set with replay-seen, so
  // the baseline must not centre the map.
  await pushMonitor(page)
  await pushAuto(page, [
    auto("replay-seen", {
      origin: {
        time: AT - 3600,
        lat: 24.2,
        lon: 121.9,
        depth_km: 12,
        rms: 0.2,
        quality: "B",
      },
    }),
  ])
  await page.locator("[data-left-panel] [data-tab=map]").click()
  await expect(page.locator("[data-left-panel] [data-tab=map]")).toHaveAttribute(
    "aria-selected",
    "true"
  )
  await expect.poll(() => autoFeatures(page)).toHaveProperty("replay-seen")
  await expectMapCentre(page, 23.65, 121)

  // A replay-only event must not centre the map either.
  await pushMonitor(page, {
    replay: { t0: AT - 600, t1: AT + 300, now: AT + 75 },
  })
  await pushAuto(page, [
    auto("replay-only", {
      origin: {
        time: AT - 600,
        lat: 24.3,
        lon: 122.0,
        depth_km: 12,
        rms: 0.2,
        quality: "B",
      },
    }),
  ])
  await expect.poll(() => autoFeatures(page)).toHaveProperty("replay-only")
  await expectMapCentre(page, 23.65, 121)

  // Returning to live with an already-seen event must not refocus on it:
  // the seen set must only grow, not be replaced by the replay list.
  await pushMonitor(page, { replay: null })
  await pushAuto(page, [
    auto("replay-seen", {
      origin: {
        time: AT - 3600,
        lat: 24.2,
        lon: 121.9,
        depth_km: 12,
        rms: 0.2,
        quality: "B",
      },
    }),
  ])
  await expect.poll(() => autoFeatures(page)).toHaveProperty("replay-seen")
  await expectMapCentre(page, 23.65, 121)
})

test("an unlocated automatic event does not centre the map until its origin becomes finite", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" })
  await openShell(page, { locale: "zh-TW" })
  await pushMonitor(page)
  // An explicitly empty list first: it establishes a valid (empty)
  // baseline, so the map's startup fit stays at the default centre.
  await pushAuto(page, [])
  await page.locator("[data-left-panel] [data-tab=map]").click()
  await expect(page.locator("[data-left-panel] [data-tab=map]")).toHaveAttribute(
    "aria-selected",
    "true"
  )
  await expectMapCentre(page, 23.65, 121)

  // A non-finite origin is type-valid but not locatable: it must not
  // centre the map.
  await pushAuto(page, [
    auto("unlocated", {
      origin: {
        time: AT,
        lat: Number.NaN,
        lon: Number.NaN,
        depth_km: 12,
        rms: 0.2,
        quality: "B",
      },
    }),
  ])
  await page.waitForTimeout(300)
  await expectMapCentre(page, 23.65, 121)

  // The same id becoming locatable, and latest, must centre on it.
  await pushAuto(page, [
    auto("unlocated", {
      origin: {
        time: AT + 120,
        lat: 23.9,
        lon: 121.7,
        depth_km: 12,
        rms: 0.2,
        quality: "B",
      },
    }),
  ])
  await expectMapCentre(page, 23.9, 121.7)
})

test("a new automatic location received while the map is hidden centres it on showing", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" })
  await openShell(page, { locale: "zh-TW" })
  await pushMonitor(page)
  // An explicitly empty list first: it must establish a valid (empty)
  // baseline, not suppress the fit for the new event that follows.
  await pushAuto(page, [])
  // Hide the map first: switching the left panel to channels unmounts
  // the map's visible state, so the new event must be deferred.
  await page.locator("[data-left-panel] [data-tab=channels]").click()
  await expect(page.locator("[data-panel=channels]")).toBeVisible()
  const hidden = auto("qn-hidden", {
    origin: {
      time: AT + 120,
      lat: 23.7,
      lon: 121.4,
      depth_km: 9,
      rms: 0.2,
      quality: "B",
    },
  })
  await pushAuto(page, [hidden])
  await page.waitForTimeout(300)

  // Showing the map applies the deferred fit to the new event.
  await page.locator("[data-left-panel] [data-tab=map]").click()
  await expect(page.locator("[data-left-panel] [data-tab=map]")).toHaveAttribute(
    "aria-selected",
    "true"
  )
  await expectMapCentre(page, hidden.origin.lat, hidden.origin.lon)
})

test("the map draws the last 24 h of automatic events, withdrawn hidden, and a click opens one", async ({
  page,
}) => {
  mkdirSync(shots, { recursive: true })
  await page.emulateMedia({ reducedMotion: "reduce" })
  await openShell(page, { locale: "zh-TW", width: 1600, height: 1000 })
  await pushMonitor(page)
  await pushNotice(page, { type: "stations", stations: stationList() })
  const day = 86_400
  await pushAuto(page, [
    auto("m-new", {
      revision: 2,
      origin: {
        time: FIXTURE_NOW - 60,
        lat: 24.0,
        lon: 121.95,
        depth_km: 10,
        rms: 0.2,
        quality: "B",
      },
      magnitude: { value: 4.4, type: "ML" },
    }),
    auto("m-gone", {
      status: "withdrawn",
      origin: {
        time: FIXTURE_NOW - 600,
        lat: 23.2,
        lon: 121.0,
        depth_km: 10,
        rms: 0.2,
        quality: "B",
      },
    }),
    auto("m-final", {
      status: "final",
      origin: {
        time: FIXTURE_NOW - 2 * 3600,
        lat: 23.45,
        lon: 121.62,
        depth_km: 15,
        rms: 0.2,
        quality: "A",
      },
      magnitude: { value: 3.8, type: "ML" },
    }),
    auto("m-open", {
      origin: {
        time: FIXTURE_NOW - 23 * 3600,
        lat: 24.3,
        lon: 121.2,
        depth_km: 7,
        rms: 0.2,
        quality: "C",
      },
      magnitude: { value: 2.9, type: "ML" },
    }),
    auto("m-old", {
      status: "final",
      origin: {
        time: FIXTURE_NOW - day - 600,
        lat: 22.8,
        lon: 120.9,
        depth_km: 9,
        rms: 0.2,
        quality: "B",
      },
    }),
  ])
  const mapTab = page.locator("[data-left-panel] [data-tab=map]")
  await mapTab.click()
  await expect(mapTab).toHaveAttribute("aria-selected", "true")
  await expect(page.locator("[data-map] canvas")).toBeVisible()
  await page.waitForFunction(
    () => window.__QN_MAP?.isStyleLoaded() === true,
    null,
    {
      timeout: 20_000,
    }
  )
  await expect
    .poll(() => autoFeatures(page), { timeout: 15_000 })
    .toEqual({
      "m-final": { status: "final", newest: false, opened: false },
      "m-new": { status: "open", newest: true, opened: false },
      "m-open": { status: "open", newest: false, opened: false },
    })
  await page.evaluate(() =>
    window.__QN_MAP?.jumpTo({ center: [121.4, 23.85], zoom: 7.2 })
  )
  await page.waitForFunction(() => window.__QN_MAP?.isMoving() === false)
  await page.waitForTimeout(300)
  await page.screenshot({ path: `${shots}/map-auto.png` })

  // A click on a circle does what a click on its row does.
  const point = await page.evaluate(() => {
    const at = window.__QN_MAP?.project([121.62, 23.45])
    return at ? { x: at.x, y: at.y } : null
  })
  const canvas = await page.locator("[data-map] canvas").boundingBox()
  if (!point || !canvas) {
    throw new Error("map is not on screen")
  }
  await page.mouse.move(canvas.x + point.x, canvas.y + point.y)
  await expect(page.locator("[data-map-tip=auto]")).toContainText("ML 3.8")
  await expect(page.locator("[data-map-tip=auto]")).toContainText("定案")
  await page.mouse.click(canvas.x + point.x, canvas.y + point.y)
  await expect
    .poll(async () =>
      (await commands(page)).filter((cmd) => cmd.type === "open_auto_event")
    )
    .toEqual([{ type: "open_auto_event", id: "m-final" }])

  // Once the engine has opened it, its circle gets the accent ring.
  await pushEvent(page, {
    revision: 4,
    auto_id: "m-final",
    origin: origin({ time: FIXTURE_NOW - 2 * 3600, lat: 23.45, lon: 121.62 }),
  })
  await expect
    .poll(async () => (await autoFeatures(page))["m-final"]?.opened)
    .toBe(true)
  await expect
    .poll(async () => (await autoFeatures(page))["m-new"]?.opened)
    .toBe(false)

  // A later list replaces the circles; a newly withdrawn event leaves.
  await pushAuto(page, [
    auto("m-new", {
      status: "withdrawn",
      revision: 3,
      origin: {
        time: FIXTURE_NOW - 60,
        lat: 24.0,
        lon: 121.95,
        depth_km: 10,
        rms: 0.2,
        quality: "B",
      },
    }),
    auto("m-final", {
      status: "final",
      origin: {
        time: FIXTURE_NOW - 2 * 3600,
        lat: 23.45,
        lon: 121.62,
        depth_km: 15,
        rms: 0.2,
        quality: "A",
      },
    }),
  ])
  await expect
    .poll(() => autoFeatures(page))
    .toEqual({ "m-final": { status: "final", newest: true, opened: true } })
})

/** The alert banner on top of the wave pane (one at a time). */
const banner = (page: Page) => page.locator("[data-alert-banner]")

/** Every `openManualWindow` call's options, in order. */
async function manualWindows(
  page: Page
): Promise<(ManualWindowOptions | null)[]> {
  return page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine | undefined
    return engine ? [...engine.manualWindows] : []
  })
}

/** 花蓮縣秀林鄉, ML 5.1, 30 s after qn-a. */
const PLACED = auto("qn-p", {
  magnitude: { value: 5.1, type: "ML" },
  place: "花蓮縣秀林鄉",
  origin: {
    time: AT + 30,
    lat: 24.1,
    lon: 121.7,
    depth_km: 21.6,
    rms: 0.2,
    quality: "A",
  },
})

function monitorPick(
  nslc: string,
  time: number,
  autoId: string | null
): MonitorPickItem {
  return {
    id: `${nslc}-${time}`,
    nslc,
    phase: "P",
    time,
    probability: 0.9,
    method: "auto",
    auto_id: autoId,
  }
}

test("a monitor alert is a banner on top of the wave pane, kept until ✕; other notices do not raise one", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  await pushMonitor(page)
  await pushAuto(page, MIXED)
  await pushMonitor(page, { events_today: 3 })
  await pushEvent(page, { revision: 2 })
  await page.waitForTimeout(200)
  await expect(banner(page)).toHaveCount(0)

  await pushNotice(page, { type: "monitor_alert", event: mixed("qn-a") })
  const shown = page.locator("[data-pane=wave] [data-alert-banner=qn-a]")
  await expect(shown).toBeVisible()
  await expect(shown).toHaveAttribute("data-monitor-toast", "qn-a")
  await expect(shown.locator("[data-alert-text]")).toHaveText(
    "ML 3.4 自動定位 23.85°N 121.60°E 深 12 km 03:43:20"
  )
  await expect(shown.locator("[data-alert-more]")).toHaveCount(0)
  await expect(shown.locator("[data-alert-review]")).toHaveText("審閱⏎")
  await expect(shown.locator("[data-alert-map]")).toHaveText("地圖")
  await expect(shown.locator("[data-alert-dismiss]")).toHaveAttribute(
    "aria-label",
    "關閉通知"
  )
  // In the wave pane, under its toolbar and above the rows; nothing floats.
  await expect(page.locator("[data-overlay=toast]")).toHaveCount(0)
  const toolbar = await page.locator("[data-wave-toolbar]").boundingBox()
  const box = await shown.boundingBox()
  const rows = await page.locator("[data-wave-rows]").boundingBox()
  expect(toolbar && box && rows).toBeTruthy()
  if (toolbar && box && rows) {
    expect(box.y).toBeGreaterThanOrEqual(toolbar.y + toolbar.height - 1)
    expect(box.y + box.height).toBeLessThanOrEqual(rows.y + 1)
    expect(box.width).toBeGreaterThan(rows.width - 2)
  }

  // It stays: time passes, other notices and a click on the waves leave it.
  await page.waitForTimeout(1200)
  await pushMonitor(page, { events_today: 4 })
  await page.locator("[data-row='TW.NACB..BHZ']").click()
  await expect(shown).toBeVisible()
  // It shows the engine's latest values for the event.
  await pushAuto(page, [
    auto("qn-a", { revision: 4, magnitude: { value: 3.6, type: "ML" } }),
    ...MIXED.slice(1),
  ])
  await expect(shown.locator("[data-alert-text]")).toContainText(
    "ML 3.6 自動定位"
  )

  // ✕ dismisses without opening anything.
  await shown.locator("[data-monitor-toast-close]").click()
  await expect(banner(page)).toHaveCount(0)
  expect(
    (await commands(page)).filter((cmd) => cmd.type === "open_auto_event")
  ).toEqual([])
  expect(await manualWindows(page)).toEqual([])

  // The engine alerts once per event; a repeated notice is not a new alert.
  await pushNotice(page, { type: "monitor_alert", event: mixed("qn-a") })
  await page.waitForTimeout(200)
  await expect(banner(page)).toHaveCount(0)
})

test("several alerts: the newest shows with +n, ✕ shows the next, 審閱 and Enter hand the event to the review desk", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  await pushMonitor(page)
  await pushAuto(page, [PLACED, ...MIXED])
  // The monitor's picks name each event's stations.
  await pushNotice(page, {
    type: "monitor_picks",
    picks: [
      monitorPick("TW.SSLB..BHZ", AT + 37, "qn-p"),
      monitorPick("TW.NACB..BHZ", AT + 35, "qn-p"),
      monitorPick("TW.NACB..BHN", AT + 39, "qn-p"),
      monitorPick("TW.YULB..BHZ", AT + 36, null),
    ],
  })

  await pushNotice(page, { type: "monitor_alert", event: mixed("qn-a") })
  await pushNotice(page, { type: "monitor_alert", event: PLACED })
  await pushNotice(page, { type: "monitor_alert", event: mixed("qn-b") })
  await expect(banner(page)).toHaveCount(1)
  await expect(banner(page)).toHaveAttribute("data-alert-banner", "qn-b")
  await expect(banner(page).locator("[data-alert-text]")).toHaveText(
    "ML 4.1 自動定位 23.30°N 121.40°E 深 22 km 02:43:20"
  )
  await expect(banner(page).locator("[data-alert-more]")).toHaveText("+2")

  // ✕ shows the next newest.
  await banner(page).locator("[data-alert-dismiss]").click()
  await expect(banner(page)).toHaveAttribute("data-alert-banner", "qn-p")
  await expect(banner(page).locator("[data-alert-text]")).toHaveText(
    "ML 5.1 自動定位 花蓮縣秀林鄉 深 22 km 03:43:50"
  )
  await expect(banner(page).locator("[data-alert-more]")).toHaveText("+1")

  // 審閱 hands the event to the review desk: its id, origin time and the
  // stations of its picks, earliest first. The live window loads nothing.
  await banner(page).locator("[data-alert-review]").click()
  await expect
    .poll(() => manualWindows(page))
    .toEqual([
      {
        tab: "history",
        event: {
          kind: "auto",
          id: "qn-p",
          time: AT + 30,
          stations: ["TW.NACB", "TW.SSLB"],
        },
      },
    ])
  // Reviewed, it gives way to the last one.
  await expect(banner(page)).toHaveAttribute("data-alert-banner", "qn-a")
  await expect(banner(page).locator("[data-alert-more]")).toHaveCount(0)

  // Enter while the banner has focus reviews too; without picks the event
  // goes by its id and time.
  await banner(page).focus()
  await expect(banner(page)).toBeFocused()
  await page.keyboard.press("Enter")
  await expect
    .poll(async () => (await manualWindows(page)).at(-1))
    .toEqual({
      tab: "history",
      event: { kind: "auto", id: "qn-a", time: AT, stations: [] },
    })
  expect(await manualWindows(page)).toHaveLength(2)
  await expect(banner(page)).toHaveCount(0)
  expect(
    (await commands(page)).filter((cmd) => cmd.type === "open_auto_event")
  ).toEqual([])
})

test("地圖 shows the alert's event on the map and keeps the banner", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  await pushMonitor(page)
  await pushAuto(page, MIXED)
  const channels = page.locator("[data-left-panel] [data-tab=channels]")
  await channels.click()
  await expect(channels).toHaveAttribute("aria-selected", "true")

  await pushNotice(page, { type: "monitor_alert", event: mixed("qn-a") })
  await banner(page).locator("[data-alert-map]").click()
  await expect(
    page.locator("[data-left-panel] [data-tab=map]")
  ).toHaveAttribute("aria-selected", "true")
  await expect(page.locator("[data-map]").first()).toBeVisible()
  await expect(banner(page)).toHaveAttribute("data-alert-banner", "qn-a")
  expect(await manualWindows(page)).toEqual([])
})

for (const size of SIZES) {
  for (const theme of THEMES) {
    test(`the live window with an alert banner fits ${size.width} ${theme}`, async ({
      page,
    }) => {
      mkdirSync(shots, { recursive: true })
      await openShell(page, { ...size, theme, locale: "zh-TW" })
      await pushMonitor(page)
      await pushAuto(page, [PLACED, ...MIXED])
      await pushNotice(page, { type: "monitor_alert", event: mixed("qn-a") })
      await pushNotice(page, { type: "monitor_alert", event: PLACED })
      await expect(banner(page)).toHaveAttribute("data-alert-banner", "qn-p")
      await expect(banner(page).locator("[data-alert-more]")).toHaveText("+1")
      // Its short fade has ended.
      await expect(banner(page)).toHaveCSS("opacity", "1")
      await assertShellLayout(page)
      await page.screenshot({
        path: `${shots}/banner-${size.width}-${theme}.png`,
      })
    })
  }
}
