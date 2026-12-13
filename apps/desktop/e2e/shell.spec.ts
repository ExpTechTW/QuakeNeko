import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import {
  emptyEventItem,
  type MockEngine,
  type Station,
} from "../src/engine/client.ts"
import {
  assertShellLayout,
  commands,
  commandTypes,
  DEFAULT_ROWS,
  FIXTURE_NOW,
  leftTab,
  LOCALES,
  modal,
  openShell,
  origin,
  pick,
  pushCatalog,
  pushEvent,
  pushProblem,
  pushSaved,
  pushStations,
  pushStatus,
  SHOTS,
  SIZES,
  storedWorkspace,
  TAIPEI,
  THEMES,
  topTab,
  viewportRows,
  viewportWindow,
  waitReady,
  zoned,
} from "./helpers-shell.ts"

// The v2 workbench (docs/DESIGN.md "Layout", "Top bar", "Keyboard",
// "Frontend state"): layout at every size, theme and language; the top bar;
// global keys; panels; the persisted workspace.

const shots = `${SHOTS}/shots-shell-v2`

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
      { loc: "", cha: "BHN" },
      { loc: "", cha: "BHE" },
    ],
  },
  {
    id: { net: "TW", sta: "LONG" },
    name: "Central Weather Administration seismographic station with an unusually long official name",
    lat: 23.1,
    lon: 121.2,
    channels: [
      { loc: "", cha: "BHZ" },
      { loc: "10", cha: "HN1" },
      { loc: "10", cha: "HN2" },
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

const BANDPASS = { kind: "bandpass", low_hz: 1, high_hz: 10 }

/** The display filter the wave viewport was last sent with. */
async function viewportFilter(page: Page) {
  return page.evaluate(
    () =>
      (window.__QN_ENGINE as MockEngine | undefined)?.viewports.get("main")
        ?.display.filter ?? null
  )
}

const LONG_PLACE =
  "124 km ESE of Hualien City, Taiwan, where the Philippine Sea plate meets the Ryukyu trench"

/** Everything the panels can show at once, so the layout check sees it all. */
async function fillWorkbench(page: Page) {
  await pushStations(page, STATIONS)
  await pushCatalog(page, {
    state: "ready",
    items: [
      {
        id: "us7000long",
        time: FIXTURE_NOW - 3600,
        lat: 23.9,
        lon: 121.6,
        depth_km: 14.6,
        magnitude: 5.6,
        mag_type: "mww",
        place: LONG_PLACE,
      },
      {
        id: "us7000none",
        time: FIXTURE_NOW - 7200,
        lat: 23.5,
        lon: 121.4,
        depth_km: null,
        magnitude: null,
        mag_type: null,
        place: "Taitung, Taiwan",
      },
    ],
    fetched_at: FIXTURE_NOW - 60,
    message: null,
  })
  await pushSaved(
    page,
    "/Users/someone/Documents/QuakeNeko/events/with/a/deep/path",
    [
      {
        path: "20261110T033800Z_us7000long.json",
        name: LONG_PLACE,
        time: FIXTURE_NOW - 3600,
        magnitude: 5.4,
        mag_type: "ML",
        n_picks: 14,
        located: true,
      },
    ]
  )
  await pushEvent(page, {
    revision: 4,
    dirty: true,
    reference: {
      catalog_id: "us7000long",
      time: FIXTURE_NOW - 3600,
      lat: 23.9,
      lon: 121.6,
      depth_km: 14.6,
      magnitude: 5.6,
      mag_type: "mww",
      place: LONG_PLACE,
    },
    picks: [
      pick("TW.NACB..BHZ", "P", FIXTURE_NOW - 3590, { weight: 1 }),
      pick("TW.NACB..BHZ", "S", FIXTURE_NOW - 3586),
      pick("TW.KMNB..BHZ", "P", FIXTURE_NOW - 3570),
    ],
    origin: origin(),
    magnitudes: [{ mag_type: "ML", value: 5.4, uncertainty: 0.2, n_used: 3 }],
  })
  for (const text of [
    "fdsn: dataselect TW.NACB..BHZ timed out after 30 s",
    "seedlink: reconnecting",
  ]) {
    await pushProblem(page, text)
  }
}

for (const size of SIZES) {
  for (const theme of THEMES) {
    for (const locale of LOCALES) {
      test(`layout ${size.width} ${theme} ${locale}`, async ({ page }) => {
        mkdirSync(shots, { recursive: true })
        const name = `${size.width}-${theme}-${locale}`
        await openShell(page, { ...size, theme, locale })
        await fillWorkbench(page)
        await expect(page.locator("[data-catalog]")).toHaveCount(0)
        await expect(page.locator("[data-problems]")).toBeVisible()
        await expect(page.locator("[data-heli]")).toBeVisible()
        await assertShellLayout(page)
        await page.screenshot({ path: `${shots}/${name}-channels.png` })

        await leftTab(page, "events").click()
        await expect(page.locator("[data-catalog]")).toHaveCount(2)
        await expect(page.locator("[data-saved]")).toHaveCount(1)
        await assertShellLayout(page)

        await leftTab(page, "log").click()
        await expect(page.locator("[data-log-line]")).toHaveCount(2)
        await assertShellLayout(page)

        await topTab(page, "map").click()
        await expect(page.locator("[data-map] canvas")).toBeVisible()
        await assertShellLayout(page)
        await page.screenshot({ path: `${shots}/${name}-map.png` })

        await pushStatus(
          page,
          "error",
          "connection refused by rtserve.earthscope.org:18000 after 5 attempts"
        )
        await page.locator("[data-left-panel] [data-panel-toggle]").click()
        await page.locator("[data-event-panel] [data-event-toggle]").click()
        await page.locator("[data-top-collapse]").click()
        await expect(page.locator("[data-left-panel]")).toHaveAttribute(
          "data-panel-collapsed",
          "true"
        )
        await expect(page.locator("[data-event-panel]")).toHaveAttribute(
          "data-panel-collapsed",
          "true"
        )
        await assertShellLayout(page)
        await page.screenshot({ path: `${shots}/${name}-collapsed.png` })
      })
    }
  }
}

test("the top bar holds the source, the time field, ⌨ and ⚙, and no mode switch", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  const header = page.locator("header")
  await expect(header).toContainText("QuakeNeko")
  // DESIGN.md sizes: top bar 36 px, status bar 22 px, pane toolbars 30 px.
  expect((await header.boundingBox())?.height).toBe(36)
  expect((await page.locator("[data-status-bar]").boundingBox())?.height).toBe(
    22
  )
  expect(
    (await page.locator("[data-wave-toolbar]").boundingBox())?.height
  ).toBe(30)
  await expect(page.locator("[data-source]")).toHaveText("EarthScope")
  await expect(page.locator("[data-source-state]")).toHaveText("已連線")
  await expect(page.locator("[data-time-field]")).toHaveAttribute(
    "placeholder",
    /^跳到時間 \((⌘|Ctrl\+)G\)$/
  )
  await expect(header.locator("[data-open=shortcuts]")).toHaveAttribute(
    "aria-label",
    "快捷鍵"
  )
  await expect(header.locator("[data-open=settings]")).toHaveAttribute(
    "aria-label",
    "設定"
  )
  // Settings has one entry point, and there is no Monitor/Analyze or view switch.
  await expect(
    page.getByRole("button", { name: "設定", exact: true })
  ).toHaveCount(1)
  for (const name of ["監看", "分析", "Monitor", "Analyze"]) {
    await expect(page.getByRole("button", { name, exact: true })).toHaveCount(0)
  }
  await expect(page.locator("[data-top-tab]")).toHaveCount(2)
})

test("the source control shows the link state, the error in danger, and its menu connects", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  const control = page.locator("[data-source-control]")
  const led = page.locator("[data-led=source]")
  const state = page.locator("[data-source-state]")
  const connected = () =>
    page.evaluate(
      () => (window.__QN_ENGINE as MockEngine | undefined)?.connected ?? null
    )
  await expect(led).toHaveAttribute("data-state", "live")
  await expect(state).toHaveText("已連線")
  await expect(state).not.toHaveClass(/text-danger/)

  await pushStatus(page, "reconnecting", "rtserve.earthscope.org:18000")
  await expect(state).toHaveText("重新連線中…")
  await expect(led).not.toHaveAttribute("data-state", "live")

  await pushStatus(page, "error", "connection refused")
  await expect(state).toHaveText("錯誤：connection refused")
  await expect(state).toHaveClass(/text-danger/)
  await expect(led).toHaveAttribute("data-state", "error")

  await control.click()
  const menu = page.getByRole("menu")
  await expect(menu).toContainText("connection refused")
  await expect(menu.locator("[data-menu=disconnect]")).toHaveCount(0)
  await menu.locator("[data-menu=connect]").click()
  await expect.poll(connected).toBe(true)
  await expect(page.getByRole("menu")).toHaveCount(0)

  await pushStatus(page, "connected")
  await expect(state).toHaveText("已連線")
  await control.click()
  await expect(menu.locator("[data-menu=connect]")).toHaveCount(0)
  await menu.locator("[data-menu=disconnect]").click()
  await expect.poll(connected).toBe(false)
})

test("⌘G focuses the time field; a date, a clock time, a relative time and now move the waves", async ({
  page,
}) => {
  await openShell(page)
  const field = page.locator("[data-time-field]")
  const span = 300
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({
      kind: "live",
      span_s: span,
    })

  await page.locator("[data-row='TW.NACB..BHZ']").click()
  await page.keyboard.press("ControlOrMeta+g")
  await expect(field).toBeFocused()
  const at = zoned(TAIPEI, 2026, 11, 10, 3, 43)
  await field.fill("2026-11-10 03:43")
  await field.press("Enter")
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({
      kind: "fixed",
      t0: at - span / 2,
      t1: at + span / 2,
    })
  await expect(field).not.toBeFocused()
  await expect(page.locator("[data-go-live]")).toBeVisible()
  await expect(page.locator("[data-live]")).toHaveCount(0)

  await page.keyboard.press("ControlOrMeta+g")
  await expect(field).toBeFocused()
  await field.fill("03:43:20")
  await field.press("Enter")
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({
      kind: "fixed",
      t0: at + 20 - span / 2,
      t1: at + 20 + span / 2,
    })

  await page.keyboard.press("ControlOrMeta+g")
  await field.fill("-10m")
  await field.press("Enter")
  await expect
    .poll(async () => {
      const shown = await viewportWindow(page)
      if (shown?.kind !== "fixed") {
        return null
      }
      const centre = (shown.t0 + shown.t1) / 2 - (FIXTURE_NOW - 600)
      return { span: shown.t1 - shown.t0, late: centre >= 0 && centre < 60 }
    })
    .toEqual({ span, late: true })

  await page.keyboard.press("ControlOrMeta+g")
  await field.fill("now")
  await field.press("Enter")
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({
      kind: "live",
      span_s: span,
    })
  await expect(page.locator("[data-live]")).toBeVisible()
})

test("an unrecognised time says so in danger and leaves the window alone", async ({
  page,
}) => {
  await openShell(page)
  const field = page.locator("[data-time-field]")
  const before = { kind: "live", span_s: 300 }
  await expect.poll(() => viewportWindow(page)).toEqual(before)
  for (const text of ["tomorrow", "25:00", "2026-13-01 00:00"]) {
    await field.fill(text)
    await field.press("Enter")
    const error = page.locator("[data-time-error]")
    await expect(error).toHaveText(
      "Unrecognised time. Try 2026-11-10 03:43, 03:43:20, -10m or now."
    )
    await expect(error).toHaveClass(/text-danger/)
    await expect(field).toHaveAttribute("aria-invalid", "true")
    await expect(field).toBeFocused()
    expect(await viewportWindow(page)).toEqual(before)
  }
  await field.press("Backspace")
  await expect(page.locator("[data-time-error]")).toHaveCount(0)
  await expect(field).toHaveAttribute("aria-invalid", "false")
})

test("⌘Z and ⇧⌘Z send undo and redo; ⌘S saves the event", async ({ page }) => {
  await openShell(page, { locale: "zh-TW" })
  await pushEvent(page, {
    revision: 2,
    dirty: true,
    picks: [pick("TW.NACB..BHZ", "P", FIXTURE_NOW - 300)],
  })
  await expect(page.locator("[data-event-state=dirty]")).toBeVisible()
  await page.keyboard.press("ControlOrMeta+z")
  await page.keyboard.press("ControlOrMeta+Shift+z")
  await expect.poll(() => commandTypes(page)).toEqual(["undo", "redo"])

  await page.keyboard.press("ControlOrMeta+s")
  await expect
    .poll(() => commandTypes(page))
    .toEqual(["undo", "redo", "save_event"])
  await expect(page.locator("[data-event-state=saved]")).toContainText("已儲存")

  // While a job runs the event is locked: undo and save send nothing. A new
  // event cancels the job (the engine's rule), so ⌘N still sends.
  await pushEvent(page, {
    revision: 5,
    dirty: true,
    pending: "autopick",
    progress: { stage: "picking", done: 1, total: 8, rows: [] },
    picks: [pick("TW.NACB..BHZ", "P", FIXTURE_NOW - 300)],
  })
  await page.keyboard.press("ControlOrMeta+z")
  await page.keyboard.press("ControlOrMeta+s")
  await page.waitForTimeout(200)
  expect(await commandTypes(page)).toEqual(["undo", "redo", "save_event"])
  await page.keyboard.press("ControlOrMeta+n")
  await expect
    .poll(() => commandTypes(page))
    .toEqual(["undo", "redo", "save_event", "new_event"])
  await expect(modal(page, "confirm")).toHaveCount(0)
})

test("⌘N adds a new event at once, also when the current one is dirty", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  const list = page.locator("[data-event-panel] [data-event-row]")
  await pushEvent(page, {
    revision: 1,
    picks: [pick("TW.NACB..BHZ", "P", FIXTURE_NOW - 300)],
    path: "20261110T034354Z_event.json",
  })
  await page.keyboard.press("ControlOrMeta+n")
  await expect.poll(() => commandTypes(page)).toEqual(["new_event"])
  await expect(modal(page, "confirm")).toHaveCount(0)
  await expect(page.locator("[data-event-state=empty]")).toHaveText("空白")
  await expect(list).toHaveCount(2)

  // Opening never discards, so unsaved edits do not ask: the edited event
  // stays in the workspace.
  await pushEvent(page, {
    revision: 7,
    dirty: true,
    picks: [pick("TW.NACB..BHZ", "P", FIXTURE_NOW - 300)],
  })
  await expect(page.locator("[data-event-state=dirty]")).toBeVisible()
  await page.keyboard.press("ControlOrMeta+n")
  await expect
    .poll(() => commandTypes(page))
    .toEqual(["new_event", "new_event"])
  await expect(page.locator("[data-confirm]")).toHaveCount(0)
  await expect(page.locator("[data-event-state=empty]")).toBeVisible()
  await expect(list).toHaveCount(2)
  await expect(list.nth(0)).toHaveAttribute("data-dirty", "true")
  await expect(list.nth(0)).toHaveAttribute("data-current", "false")
  expect(await commandTypes(page)).not.toContain("save_event")
})

test("removing a dirty event asks first: 取消 keeps it, 捨棄 removes it, 儲存後繼續 saves it first", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  const confirm = modal(page, "confirm")
  const list = page.locator("[data-event-panel] [data-event-row]")
  const t = FIXTURE_NOW - 300
  // #1 is current and dirty, #2 is another dirty event, #3 is clean.
  const workspace = (revision: number) => ({
    revision,
    dirty: true,
    picks: [pick("TW.NACB..BHZ", "P", t)],
    other_picks: [pick("TW.KMNB..BHZ", "P", t + 30, { event_id: "e2" })],
    events: [
      emptyEventItem("e1", 1),
      {
        ...emptyEventItem("e2", 2),
        time: t + 30,
        n_picks: 1,
        n_stations: 1,
        dirty: true,
        edited: true,
      },
      { ...emptyEventItem("e3", 3), time: t + 60 },
    ],
  })
  const removeVia = async (id: string, item: "remove-keep" | "remove-all") => {
    const row = page.locator(`[data-event-panel] [data-event-row=${id}]`)
    await row.hover()
    await row.locator("[data-event-row-menu]").click()
    await page.locator(`[data-event-row-popup] [data-menu=${item}]`).click()
  }
  const removes = async () =>
    (await commands(page)).filter((cmd) => cmd.type === "remove_event")

  await pushEvent(page, workspace(7))
  await expect(list).toHaveCount(3)
  await expect(list.nth(1)).toHaveAttribute("data-dirty", "true")

  // A clean event goes at once.
  await removeVia("e3", "remove-all")
  await expect
    .poll(removes)
    .toEqual([{ type: "remove_event", id: "e3", keep_picks: false }])
  await expect(confirm).toHaveCount(0)
  await expect(list).toHaveCount(2)
  // The row menu does not select the row it belongs to.
  await page.waitForTimeout(150)
  expect(await commandTypes(page)).toEqual(["remove_event"])

  // A dirty one asks first, naming it.
  await removeVia("e2", "remove-keep")
  await expect(confirm).toBeVisible()
  await expect(confirm.locator("[data-confirm-text]")).toHaveText(
    "事件 #2 有未儲存的變更。"
  )
  const save = confirm.locator("[data-confirm=save]")
  await expect(save).toHaveText("儲存後繼續")
  // The one accent action in the dialog.
  await expect(save).toHaveClass(/\bbg-accent\b/)
  await expect(confirm.locator("[data-confirm=discard]")).toHaveText("捨棄")
  await expect(confirm.locator("[data-confirm=cancel]")).toHaveText("取消")
  await confirm.locator("[data-confirm=cancel]").click()
  await expect(confirm).toHaveCount(0)
  await page.waitForTimeout(150)
  expect(await removes()).toHaveLength(1)
  await expect(list).toHaveCount(2)

  // 捨棄 removes it without saving; kept picks become unassociated.
  await removeVia("e2", "remove-keep")
  await confirm.locator("[data-confirm=discard]").click()
  await expect(confirm).toHaveCount(0)
  await expect
    .poll(async () => (await removes()).at(-1))
    .toEqual({ type: "remove_event", id: "e2", keep_picks: true })
  await expect(list).toHaveCount(1)
  await expect(
    page.locator("[data-event-panel] [data-unassociated-count]")
  ).toHaveAttribute("data-unassociated-count", "1")
  expect(await commandTypes(page)).not.toContain("save_event")

  // 儲存後繼續 selects that event and saves it, then removes it once it is
  // no longer dirty, and goes back to the current event (the page sends the
  // remove as soon as the save is in, so it may come before the way back).
  await pushEvent(page, workspace(9))
  await expect(list).toHaveCount(3)
  const before = (await commands(page)).length
  await removeVia("e2", "remove-all")
  await expect(confirm).toBeVisible()
  await save.click()
  await expect(confirm).toHaveCount(0)
  await expect
    .poll(async () => (await commands(page)).slice(before).length)
    .toBe(4)
  const sent = (await commands(page)).slice(before)
  expect(sent.slice(0, 2)).toEqual([
    { type: "select_event", id: "e2" },
    { type: "save_event" },
  ])
  expect(sent.slice(2)).toHaveLength(2)
  expect(sent.slice(2)).toEqual(
    expect.arrayContaining([
      { type: "remove_event", id: "e2", keep_picks: false },
      { type: "select_event", id: "e1" },
    ])
  )
  await expect(list).toHaveCount(2)
  await expect(
    page.locator("[data-event-panel] [data-event-row=e1]")
  ).toHaveAttribute("data-current", "true")
})

test("清空工作區 asks first when any event is dirty, and clears at once otherwise", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  const confirm = modal(page, "confirm")
  const list = page.locator("[data-event-panel] [data-event-row]")
  const clearVia = async () => {
    await page.locator("[data-event-panel] [data-events-menu]").click()
    await page
      .locator("[data-events-menu-popup] [data-menu=clear-workspace]")
      .click()
  }
  const clears = async () =>
    (await commands(page)).filter((cmd) => cmd.type === "clear_workspace")
  const t = FIXTURE_NOW - 300
  await pushEvent(page, {
    revision: 3,
    dirty: true,
    picks: [pick("TW.NACB..BHZ", "P", t)],
    events: [
      emptyEventItem("e1", 1),
      { ...emptyEventItem("e2", 2), dirty: true, edited: true },
      emptyEventItem("e3", 3),
    ],
  })
  await expect(list).toHaveCount(3)

  await clearVia()
  await expect(confirm).toBeVisible()
  await expect(confirm.locator("[data-confirm-text]")).toHaveText(
    "事件 #1、#2 有未儲存的變更。"
  )
  await confirm.locator("[data-confirm=cancel]").click()
  await expect(confirm).toHaveCount(0)
  await page.waitForTimeout(150)
  expect(await clears()).toHaveLength(0)
  await expect(list).toHaveCount(3)

  await clearVia()
  await confirm.locator("[data-confirm=discard]").click()
  await expect(confirm).toHaveCount(0)
  await expect.poll(clears).toHaveLength(1)
  await expect(list).toHaveCount(1)
  await expect(page.locator("[data-event-state=empty]")).toHaveText("空白")
  expect(await commandTypes(page)).not.toContain("save_event")

  // Nothing unsaved: no dialog.
  await clearVia()
  await expect.poll(clears).toHaveLength(2)
  await expect(page.locator("[data-confirm]")).toHaveCount(0)
})

test("⌘, opens Settings, ? and ⌨ open the shortcut sheet, one modal at a time", async ({
  page,
}) => {
  await openShell(page)
  const overlays = page.locator("[data-overlay=modal]")
  await page.keyboard.press("?")
  await expect(modal(page, "shortcuts")).toBeVisible()
  await page.keyboard.press("ControlOrMeta+,")
  await expect(overlays).toHaveCount(1)
  await expect(modal(page, "shortcuts")).toBeVisible()
  await page.keyboard.press("Escape")
  await expect(overlays).toHaveCount(0)

  await page.keyboard.press("ControlOrMeta+,")
  await expect(modal(page, "settings")).toBeVisible()
  await page.keyboard.press("?")
  await expect(overlays).toHaveCount(1)
  await expect(modal(page, "settings")).toBeVisible()
  await page.keyboard.press("Escape")
  await expect(overlays).toHaveCount(0)

  await page.locator("[data-open=shortcuts]").click()
  await expect(modal(page, "shortcuts")).toBeVisible()
  await modal(page, "shortcuts").getByRole("button", { name: "Close" }).click()
  await expect(overlays).toHaveCount(0)
  await page.locator("[data-open=settings]").click()
  await expect(modal(page, "settings")).toBeVisible()
  await expect(overlays).toHaveCount(1)
})

test("keys do nothing while typing in a field", async ({ page }) => {
  await openShell(page)
  const search = page.locator("[data-channel-search]")
  await search.click()
  await page.keyboard.press("?")
  await expect(search).toHaveValue("?")
  await page.keyboard.press("ControlOrMeta+s")
  await page.keyboard.press("ControlOrMeta+n")
  await page.keyboard.press("ControlOrMeta+z")
  await page.waitForTimeout(200)
  await expect(page.locator("[data-overlay=modal]")).toHaveCount(0)
  expect(await commandTypes(page)).toEqual([])
  await page.keyboard.press("Escape")
  await expect(search).not.toBeFocused()
  await page.keyboard.press("?")
  await expect(modal(page, "shortcuts")).toBeVisible()
})

test("Esc closes the modal, then disarms P/S, then clears the row selection", async ({
  page,
}) => {
  await openShell(page)
  const row = page.locator("[data-row='TW.NACB..BHZ']")
  const armed = page.locator("[data-pick-tool=P]")
  await row.click()
  await expect(row).toHaveAttribute("data-selected", "true")
  await armed.click()
  await expect(armed).toHaveAttribute("aria-pressed", "true")
  await page.keyboard.press("?")
  await expect(modal(page, "shortcuts")).toBeVisible()

  await page.keyboard.press("Escape")
  await expect(modal(page, "shortcuts")).toHaveCount(0)
  await expect(armed).toHaveAttribute("aria-pressed", "true")
  await expect(row).toHaveAttribute("data-selected", "true")

  await page.keyboard.press("Escape")
  await expect(armed).toHaveAttribute("aria-pressed", "false")
  await expect(row).toHaveAttribute("data-selected", "true")

  await page.keyboard.press("Escape")
  await expect(row).toHaveAttribute("data-selected", "false")
})

test("Esc closes an open menu and keeps the row selection", async ({
  page,
}) => {
  await openShell(page)
  const row = page.locator("[data-row='TW.NACB..BHZ']")
  await row.click()
  await expect(row).toHaveAttribute("data-selected", "true")
  await page.locator("[data-source-control]").click()
  await expect(page.getByRole("menu")).toBeVisible()
  await page.keyboard.press("Escape")
  await expect(page.getByRole("menu")).toHaveCount(0)
  await expect(row).toHaveAttribute("data-selected", "true")
})

test("panels collapse to strips, the top pane folds, and the splitter resizes it", async ({
  page,
}) => {
  await openShell(page)
  const plot = page.locator("[data-plot]").first()
  const left = page.locator("[data-left-panel]")
  const right = page.locator("[data-event-panel]")
  const top = page.locator("[data-pane=top]")
  const before = await plot.boundingBox()
  expect(before).toBeTruthy()
  expect(Math.round((await left.boundingBox())?.width ?? 0)).toBe(248)
  expect(Math.round((await right.boundingBox())?.width ?? 0)).toBe(320)

  await left.locator("[data-panel-toggle]").click()
  await expect(left).toHaveAttribute("data-panel-collapsed", "true")
  expect(Math.round((await left.boundingBox())?.width ?? 0)).toBe(28)
  await right.locator("[data-event-toggle]").click()
  await expect(right).toHaveAttribute("data-panel-collapsed", "true")
  expect(Math.round((await right.boundingBox())?.width ?? 0)).toBe(28)
  await expect
    .poll(async () => (await plot.boundingBox())?.width ?? 0)
    .toBeGreaterThan((before?.width ?? 0) + 500)

  // A strip icon opens the panel on that tab.
  await left.locator("[data-tab=events]").click()
  await expect(left).toHaveAttribute("data-panel-collapsed", "false")
  await expect(leftTab(page, "events")).toHaveAttribute("aria-pressed", "true")
  await right.locator("[data-event-toggle]").click()
  await expect(right).toHaveAttribute("data-panel-collapsed", "false")

  // Top pane: default 40% of the centre column; ⌃ folds it to its toolbar.
  const column = await page.locator("main").boundingBox()
  const open = await top.boundingBox()
  expect(
    Math.abs((open?.height ?? 0) - (column?.height ?? 0) * 0.4)
  ).toBeLessThan(3)
  await page.locator("[data-top-collapse]").click()
  await expect.poll(async () => (await top.boundingBox())?.height ?? 0).toBe(30)
  await page.locator("[data-top-collapse]").click()
  await expect
    .poll(async () => Math.round((await top.boundingBox())?.height ?? 0))
    .toBe(Math.round(open?.height ?? 0))

  // Double-click on the splitter toggles it; dragging sets its share.
  const splitter = page.locator("[data-splitter]")
  await splitter.dblclick()
  await expect.poll(async () => (await top.boundingBox())?.height ?? 0).toBe(30)
  expect((await storedWorkspace(page))?.top).toMatchObject({ collapsed: true })
  await splitter.dblclick()
  await expect
    .poll(async () => Math.round((await top.boundingBox())?.height ?? 0))
    .toBe(Math.round(open?.height ?? 0))

  const bar = await splitter.boundingBox()
  if (!bar || !column) {
    throw new Error("missing splitter")
  }
  const x = bar.x + bar.width / 2
  const y = bar.y + bar.height / 2
  await page.mouse.move(x, y)
  await page.mouse.down()
  await page.mouse.move(x, y + 60, { steps: 4 })
  await page.mouse.move(x, y + 120, { steps: 4 })
  await page.mouse.up()
  const wanted = (y + 120 - column.y) / column.height
  await expect
    .poll(async () => {
      const stored = (await storedWorkspace(page))?.top as
        { fraction?: number } | undefined
      return Math.abs((stored?.fraction ?? 0) - wanted) < 0.01
    })
    .toBe(true)
  await expect
    .poll(async () => (await top.boundingBox())?.height ?? 0)
    .toBeGreaterThan((open?.height ?? 0) + 100)
})

test("the pane under the pointer becomes active and shows the accent bar", async ({
  page,
}) => {
  await openShell(page)
  const wave = page.locator("[data-pane=wave]")
  const top = page.locator("[data-pane=top]")
  await page.locator("[data-wave-toolbar]").hover()
  await expect(wave).toHaveAttribute("data-active", "true")
  await expect(wave.locator("[data-active-bar]")).toHaveCount(1)
  await expect(top.locator("[data-active-bar]")).toHaveCount(0)
  await page.locator("[data-heli]").hover()
  await expect(top).toHaveAttribute("data-active", "true")
  await expect(wave).toHaveAttribute("data-active", "false")
  await expect(top.locator("[data-active-bar]")).toHaveCount(1)
})

test("the workspace persists across a reload under qn.workspace.v2", async ({
  page,
}) => {
  await openShell(page)
  await pushStations(page, STATIONS)
  await page.locator("[data-channel='TW.NACB..BHN']").click()
  await expect
    .poll(() => viewportRows(page))
    .toEqual([...DEFAULT_ROWS, "TW.NACB..BHN"])
  await page.locator("[data-zoom=out]").click()
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({
      kind: "live",
      span_s: 600,
    })
  // F toggles the wave filter on: the last filter (band-pass 1–10 Hz).
  await page.locator("[data-wave-toolbar]").hover()
  await page.keyboard.press("f")
  await expect.poll(() => viewportFilter(page)).toEqual(BANDPASS)
  await leftTab(page, "events").click()
  await topTab(page, "map").click()
  await expect(page.locator("[data-map] canvas")).toBeVisible()
  await page.locator("[data-section-header=locate]").click()
  await expect(page.locator("[data-section=locate]")).toHaveAttribute(
    "data-section-open",
    "false"
  )
  await page.locator("[data-event-panel] [data-event-toggle]").click()
  // A fixed window is not kept: only the live span is.
  await page.locator("[data-pan=back]").click()
  await expect
    .poll(async () => (await viewportWindow(page))?.kind)
    .toBe("fixed")

  const stored = await storedWorkspace(page)
  expect(stored).toMatchObject({
    liveSpan: 600,
    left: { tab: "events", collapsed: false },
    top: { tab: "map", collapsed: false },
    eventPanel: {
      collapsed: true,
      open: { picks: true, locate: false, magnitude: true },
    },
    filter: BANDPASS,
  })
  const rows = (stored?.rows ?? []) as { nslc: string }[]
  expect(rows.map((row) => row.nslc)).toEqual([...DEFAULT_ROWS, "TW.NACB..BHN"])

  await page.reload()
  await waitReady(page)
  await expect(leftTab(page, "events")).toHaveAttribute("aria-pressed", "true")
  await expect(topTab(page, "map")).toHaveAttribute("aria-pressed", "true")
  await expect(page.locator("[data-map] canvas")).toBeVisible()
  await expect(page.locator("[data-event-panel]")).toHaveAttribute(
    "data-panel-collapsed",
    "true"
  )
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({
      kind: "live",
      span_s: 600,
    })
  await expect
    .poll(() => viewportRows(page))
    .toEqual([...DEFAULT_ROWS, "TW.NACB..BHN"])
  await expect.poll(() => viewportFilter(page)).toEqual(BANDPASS)
  await page.locator("[data-event-panel] [data-event-toggle]").click()
  await expect(page.locator("[data-section=locate]")).toHaveAttribute(
    "data-section-open",
    "false"
  )
  await expect(page.locator("[data-section=picks]")).toHaveAttribute(
    "data-section-open",
    "true"
  )
})

test("a broken workspace value falls back to defaults, field by field", async ({
  page,
}) => {
  await openShell(page, { storage: { "qn.workspace.v2": "{not json" } })
  await expect(leftTab(page, "channels")).toHaveAttribute(
    "aria-pressed",
    "true"
  )
  await expect(topTab(page, "helicorder")).toHaveAttribute(
    "aria-pressed",
    "true"
  )
  await expect.poll(() => viewportRows(page)).toEqual(DEFAULT_ROWS)
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({
      kind: "live",
      span_s: 300,
    })
})

test("one broken workspace field does not reset the others", async ({
  page,
}) => {
  await openShell(page, {
    storage: {
      "qn.workspace.v2": JSON.stringify({
        left: { tab: "log", collapsed: false },
        top: "nonsense",
        rows: [{ nslc: "not-a-channel", kind: "wave" }],
        liveSpan: "long",
        eventPanel: { collapsed: true, open: { picks: false } },
      }),
    },
  })
  await expect(leftTab(page, "log")).toHaveAttribute("aria-pressed", "true")
  await expect(topTab(page, "helicorder")).toHaveAttribute(
    "aria-pressed",
    "true"
  )
  await expect(page.locator("[data-event-panel]")).toHaveAttribute(
    "data-panel-collapsed",
    "true"
  )
  await expect.poll(() => viewportRows(page)).toEqual(DEFAULT_ROWS)
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({
      kind: "live",
      span_s: 300,
    })
})
