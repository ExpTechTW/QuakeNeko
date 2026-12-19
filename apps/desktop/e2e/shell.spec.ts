import { mkdirSync } from "node:fs"

import { expect, test, type Locator, type Page } from "@playwright/test"

import {
  emptyEventItem,
  type MockEngine,
  type SourceStatusView,
  type Station,
} from "../src/engine/client.ts"
import {
  accentColor,
  assertShellLayout,
  blockExternal,
  commands,
  commandTypes,
  DEFAULT_ROWS,
  FIXTURE_NOW,
  LOCALES,
  modal,
  openShell,
  origin,
  pick,
  pushCatalog,
  pushEvent,
  pushNotice,
  pushProblem,
  pushSaved,
  pushStations,
  pushStatus,
  SHOTS,
  showEventDetails,
  showEventGroup,
  SIZES,
  TAIPEI,
  THEMES,
  viewportRows,
  viewportWindow,
  waitReady,
  zoned,
} from "./helpers-shell.ts"
import {
  keepStoreAcrossReloads,
  settingsSent,
  storeSettings,
  storedLayout,
  storedSettings,
} from "./helpers-prefs.ts"
import { openWave, zoneText } from "./helpers-wave.ts"

// The v2 workbench (docs/DESIGN.md "Layout", "Top bar", "Keyboard",
// "Frontend state"): layout at every size, theme and language; the top bar;
// global keys; panels; the persisted workspace.
//
// Since 65dd7b0 / 79ac7c9 / 3f67185 the main window has three columns and no
// top pane: the left panel holds 頻道 · 地圖 (it opens on 地圖), the right
// column 定位 · 事件, the helicorder and the log have their own windows.
// Event editing (undo/redo, ⌘N, the event list, P/S) lives in the manual
// window (`openWave(page, { manual })`); the ⌘G time field is in both;
// persistence is the live window's (the manual window stores nothing).

const shots = `${SHOTS}/shots-shell-v2`

/** The left panel's tab button: 頻道 or 地圖 (expanded bar or strip). */
function leftTab(page: Page, tab: "channels" | "map"): Locator {
  return page.locator(`[data-left-panel] [data-tab=${tab}]`)
}

async function showLeftTab(page: Page, tab: "channels" | "map") {
  await leftTab(page, tab).click()
  await expect(leftTab(page, tab)).toHaveAttribute("aria-selected", "true")
}

/**
 * 清單 (the event list) in the review inspector's event lists, unfolded. It
 * shows in the manual window once there are two events or unassociated
 * picks; the lists stay as the user left them.
 */
async function showEventList(page: Page) {
  const lists = await unfoldLists(page)
  await expect(lists.locator("[data-review-event-list]")).toBeVisible()
}

/**
 * Unfolds the review inspector's event lists. Their 已儲存 section asks for
 * the saved events once when it first shows.
 */
async function unfoldLists(page: Page) {
  const lists = page.locator("[data-event-panel] [data-review-events]")
  await expect(lists).toBeVisible()
  if ((await lists.getAttribute("data-open")) !== "true") {
    await lists.locator("[data-review-toggle]").click()
  }
  await expect(lists).toHaveAttribute("data-open", "true")
  return lists
}

/** 03:43 on 2026-11-10 in Taipei, five minutes before the live frame's now. */
const AT = zoned(TAIPEI, 2026, 11, 10, 3, 43)

/** The file the manual window loads: 03:38–03:44 Taipei. */
const FILE = { t0: AT - 300, t1: AT + 60 }

/** The manual window (zh-TW unless given) with `FILE` loaded. */
async function openManual(page: Page, locale = "zh-TW") {
  await openWave(page, { locale, manual: FILE })
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({ kind: "fixed", ...FILE })
}

/**
 * The types of the event commands sent after the first `from`, without the
 * manual window's automatic `locate` (useAutoLocate runs it 5 s after the
 * picks last changed).
 */
async function sentSince(page: Page, from: number): Promise<string[]> {
  return (await commandTypes(page))
    .slice(from)
    .filter((type) => type !== "locate")
}

/** One data source's link as the engine reports it (`sources` notice). */
function sourceStatus(
  id: string,
  name: string,
  phase: SourceStatusView["phase"],
  detail = "",
  channels = 0
): SourceStatusView {
  return {
    id,
    name,
    protocol: "seedlink",
    endpoint: "",
    phase,
    detail,
    channels,
  }
}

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
        await expect(page.locator("[data-problems]")).toBeVisible()
        // The log has its own window; the top bar's log button shows the
        // unread problems, and so does its ⚠ n.
        await expect(page.locator("[data-log-unread]")).toBeVisible()
        await expect(page.locator("header [data-top-problems]")).toHaveText("2")
        // The left panel opens on its map.
        await expect(leftTab(page, "map")).toHaveAttribute(
          "aria-selected",
          "true"
        )
        await expect(page.locator("[data-map] canvas")).toBeVisible()
        await assertShellLayout(page)
        await page.screenshot({ path: `${shots}/${name}-map.png` })

        await showLeftTab(page, "channels")
        await expect(page.locator("[data-panel=channels]")).toBeVisible()
        await assertShellLayout(page)
        await page.screenshot({ path: `${shots}/${name}-channels.png` })

        // The 事件 column: 自動 shows no catalogue or saved row; 目錄 and
        // 已存 show theirs, one group at a time.
        await expect(page.locator("[data-catalog]")).toHaveCount(0)
        await showEventGroup(page, "catalog")
        await expect(page.locator("[data-catalog]")).toHaveCount(2)
        await assertShellLayout(page)
        await showEventGroup(page, "saved")
        await expect(page.locator("[data-saved]")).toHaveCount(1)
        await assertShellLayout(page)

        // The opened event: its summary card and ▸ 詳情.
        await showEventDetails(page)
        await expect(page.locator("[data-event-state=dirty]")).toBeVisible()
        await assertShellLayout(page)

        await pushStatus(
          page,
          "error",
          "connection refused by rtserve.earthscope.org:18000 after 5 attempts"
        )
        await page.locator("[data-left-panel] [data-panel-toggle]").click()
        await page.locator("[data-event-panel] [data-event-toggle]").click()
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

/** The review hand-off the desk layout tests open with. */
const DESK_EVENT = {
  kind: "auto",
  id: "qn-a",
  time: FIXTURE_NOW - 1800,
  stations: ["TW.NACB", "TW.SSLB"],
}

/** Stations of the desk's data, with coordinates, for 頻道's distance sort. */
const DESK_STATIONS: Station[] = [
  ["TATO", 24.975, 121.497, "IU"],
  ["SSLB", 23.88, 121.53, "TW"],
  ["NACB", 24.08, 121.6, "TW"],
].map(([sta, lat, lon, net]) => ({
  id: { net: String(net), sta: String(sta) },
  name: String(sta),
  lat: Number(lat),
  lon: Number(lon),
  channels: ["BHZ", "BHN", "BHE"].map((cha) => ({ loc: "", cha })),
}))

// 900 px too: the monitor wall's top bar keeps its larger 開啟審閱台.
for (const size of [{ width: 900, height: 800 }, ...SIZES]) {
  for (const theme of THEMES) {
    test(`the live top bar fits ${size.width} ${theme}`, async ({ page }) => {
      await openShell(page, { ...size, theme, locale: "zh-TW" })
      const header = page.locator("header")
      await expect(header.locator("[data-role-chip=live]")).toHaveText("即時")
      const openDesk = header.locator("[data-open-manual-window]")
      await expect(openDesk).toHaveText("開啟審閱台")
      // The monitor wall's primary action: solid accent in either theme,
      // one step taller than the other top-bar controls and inside the bar.
      expect(
        await openDesk.evaluate(
          (node) => getComputedStyle(node).backgroundColor
        )
      ).toBe(await accentColor(page))
      const desk = await openDesk.boundingBox()
      const timeField = await header.locator("[data-time-field]").boundingBox()
      const bar = await header.boundingBox()
      expect(desk?.height ?? 0).toBeGreaterThan(timeField?.height ?? 0)
      expect(desk?.y ?? 0).toBeGreaterThanOrEqual(bar?.y ?? 0)
      expect((desk?.y ?? 0) + (desk?.height ?? 0)).toBeLessThanOrEqual(
        (bar?.y ?? 0) + (bar?.height ?? 0)
      )
      await assertShellLayout(page)
      // With unread problems, ⚠ n joins the bar, which still fits.
      await pushProblem(page, "fdsn: dataselect timed out")
      await pushProblem(page, "seedlink: reconnecting")
      await expect(header.locator("[data-top-problems]")).toHaveText("2")
      await assertShellLayout(page)
    })
  }
}

for (const size of SIZES) {
  for (const theme of THEMES) {
    test(`the review desk's shell fits ${size.width} ${theme}`, async ({
      page,
    }) => {
      mkdirSync(shots, { recursive: true })
      await blockExternal(page)
      await page.addInitScript((event) => {
        ;(
          window as unknown as { __QN_WINDOW_PARAMS__: unknown }
        ).__QN_WINDOW_PARAMS__ = {
          mode: "manual",
          tab: "history",
          event,
          label: "manual-1",
        }
      }, DESK_EVENT)
      await page.setViewportSize(size)
      await page.goto(`/harness.html?mode=manual&theme=${theme}&locale=zh-TW`)
      await expect(page.locator("[data-history-fetch]")).toBeVisible({
        timeout: 15_000,
      })
      const t0 = DESK_EVENT.time - 30
      const t1 = DESK_EVENT.time + 150
      // The scope fetch, as the engine reports it.
      await pushNotice(page, {
        type: "history",
        history: {
          state: "loading",
          t0,
          t1,
          channels: [],
          traces: 0,
          error: null,
          progress: {
            stage: "waveforms",
            done: 5,
            total: 8,
            elapsed_s: 3,
            eta_s: 2,
          },
        },
      })
      const chip = page.locator("header [data-scope-chip]")
      await expect(chip.locator("[data-scope-status]")).toHaveText(
        "撈取中 5 / 8 · 63%"
      )
      // Unread problems: ⚠ n in the desk's top bar too.
      await pushProblem(page, "fdsn: dataselect timed out")
      await expect(page.locator("header [data-top-problems]")).toHaveText("1")
      // Both side panels open on the hand-off; the left one on 資料.
      await expect(page.locator("[data-left-panel]")).toHaveAttribute(
        "data-panel-collapsed",
        "false"
      )
      await expect(page.locator("[data-event-panel]")).toHaveAttribute(
        "data-panel-collapsed",
        "false"
      )
      await expect(page.locator("[data-panel=data]")).toBeVisible()
      await assertShellLayout(page)
      await page.screenshot({
        path: `${shots}/desk-${size.width}-${theme}-data.png`,
      })

      await pushStations(page, DESK_STATIONS)
      await pushNotice(page, {
        type: "history",
        history: {
          state: "ready",
          t0,
          t1,
          channels: DESK_STATIONS.flatMap((st) =>
            st.channels.map((ch) => ({ ...st.id, loc: ch.loc, cha: ch.cha }))
          ),
          traces: 9,
          error: null,
        },
      })
      await pushEvent(page, {
        auto_id: "qn-a",
        dirty: true,
        picks: [pick("TW.NACB..BHZ", "P", DESK_EVENT.time + 5)],
        origin: origin({ time: DESK_EVENT.time, lat: 24.0, lon: 121.6 }),
        magnitudes: [
          { mag_type: "ML", value: 3.4, uncertainty: 0.2, n_used: 3 },
        ],
      })
      await expect(page.locator("header [data-role-chip=review]")).toHaveText(
        "審閱 #1 ML 3.4 ● 未儲存"
      )
      await expect(chip).toHaveAttribute("data-scope-state", "ready")
      // The located event shows on the map (App.tsx's EventEffects); the
      // panels stay open.
      await expect(page.locator("[data-left-panel]")).toHaveAttribute(
        "data-panel-collapsed",
        "false"
      )
      await expect(page.locator("[data-event-panel]")).toHaveAttribute(
        "data-panel-collapsed",
        "false"
      )
      await assertShellLayout(page)

      // 頻道, nearest the epicentre first, each with its distance.
      await page.locator("[data-left-panel] [data-tab=channels]").click()
      const list = page.locator("[data-station-sort=distance] [data-station]")
      await expect(list).toHaveCount(3)
      expect(
        await list.evaluateAll((nodes) =>
          nodes.map((node) => node.getAttribute("data-station"))
        )
      ).toEqual(["TW.NACB", "TW.SSLB", "IU.TATO"])
      await expect(list.first().locator("[data-station-distance]")).toHaveText(
        "9 km"
      )
      await assertShellLayout(page)
      await page.screenshot({
        path: `${shots}/desk-${size.width}-${theme}-channels.png`,
      })
    })
  }
}

test("the top bar holds the role chip, the source, the review-desk button, the log and ⚙, and no mode switch", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  const header = page.locator("header")
  await expect(header).toContainText("QuakeNeko")
  // The role chip says which window this is (phase 7b).
  await expect(header.locator("[data-role-chip=live]")).toHaveText("即時")
  // DESIGN.md sizes: top bar 36 px, status bar 22 px, pane toolbars 30 px.
  // The wave toolbar is at least 30 px: it wraps onto a second line when
  // the centre column is narrow (min-h-[30px] flex-wrap since 79ac7c9).
  expect((await header.boundingBox())?.height).toBe(36)
  expect((await page.locator("[data-status-bar]").boundingBox())?.height).toBe(
    22
  )
  expect(
    (await page.locator("[data-wave-toolbar]").boundingBox())?.height
  ).toBeGreaterThanOrEqual(30)
  await expect(page.locator("[data-source]")).toHaveText("EarthScope")
  await expect(page.locator("[data-source-state]")).toHaveText("已連線")
  // 開啟審閱台 is the monitor wall's primary action, solid accent
  // (docs/UI_REDESIGN.md decision 11).
  const openDesk = header.locator("[data-open-manual-window]")
  await expect(openDesk).toHaveText("開啟審閱台")
  expect(
    await openDesk.evaluate((node) => getComputedStyle(node).backgroundColor)
  ).toBe(await accentColor(page))
  // The time field (⌘G) is in both windows (phase 7a), and ? opens the
  // shortcuts in Settings: no ⌨ button (79ac7c9).
  await expect(header.locator("[data-time-field]")).toHaveAttribute(
    "title",
    /^跳到時間 \((⌘|Ctrl\+)G\)$/
  )
  await expect(header.locator("[data-open=shortcuts]")).toHaveCount(0)
  await expect(header.locator("[data-open=log]")).toHaveAttribute(
    "aria-label",
    "紀錄"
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
  // No top pane: the map is the left panel's other tab.
  await expect(page.locator("[data-top-tab]")).toHaveCount(0)
  await expect(page.locator("[data-left-panel] [data-tab]")).toHaveCount(2)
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
  // The menu sends source commands to the engine (docs/STATE.md P9).
  const lastSourceCommand = () =>
    page.evaluate(
      () =>
        (window.__QN_ENGINE as MockEngine).configCommands
          .filter((cmd) => cmd.type.startsWith("source"))
          .at(-1) ?? null
    )
  // The engine connected the saved sources at startup, after the import.
  await expect.poll(connected).toBe(true)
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

  // The menu has a row per configured source (79ac7c9): the failing one
  // carries its error in danger, the other is off and can be connected.
  await pushNotice(page, {
    type: "sources",
    sources: [
      sourceStatus(
        "earthscope-tw",
        "EarthScope",
        "error",
        "connection refused"
      ),
    ],
  })
  await control.click()
  const menu = page.getByRole("menu")
  const failing = menu.locator("[data-topbar-source=earthscope-tw]")
  await expect(failing.getByText("connection refused")).toHaveClass(
    /text-danger/
  )
  await expect(menu.locator("[data-topbar-source=exptech-studio]")).toHaveText(
    /已中斷/
  )
  await menu.locator("[data-topbar-source-action=exptech-studio]").click()
  await expect
    .poll(lastSourceCommand)
    .toEqual({ type: "source_connect", id: "exptech-studio" })
  await menu.locator("[data-menu=connect]").click()
  await expect.poll(lastSourceCommand).toEqual({ type: "sources_connect_all" })
  await expect.poll(connected).toBe(true)
  await expect(page.getByRole("menu")).toHaveCount(0)

  await pushStatus(page, "connected")
  await pushNotice(page, {
    type: "sources",
    sources: [
      sourceStatus("earthscope-tw", "EarthScope", "connected", "", 24),
      sourceStatus("exptech-studio", "ExpTech Studio", "connected", "", 12),
    ],
  })
  await expect(state).toHaveText("已連線")
  await control.click()
  await expect(menu.locator("[data-menu=connect]")).toHaveCount(0)
  await menu.locator("[data-topbar-source-action=earthscope-tw]").click()
  await expect
    .poll(lastSourceCommand)
    .toEqual({ type: "source_disconnect", id: "earthscope-tw" })
  await menu.locator("[data-menu=disconnect]").click()
  await expect
    .poll(lastSourceCommand)
    .toEqual({ type: "sources_disconnect_all" })
  await expect.poll(connected).toBe(false)

  // A source disconnected on its own keeps a row; one that is no longer
  // configured and not running has none.
  await pushNotice(page, {
    type: "sources",
    sources: [
      sourceStatus("earthscope-tw", "EarthScope", "disconnected"),
      sourceStatus("gone", "Gone", "disconnected"),
    ],
  })
  await control.click()
  await expect(menu.locator("[data-topbar-source=earthscope-tw]")).toHaveText(
    /已中斷/
  )
  await expect(menu.locator("[data-topbar-source=gone]")).toHaveCount(0)
  await expect(menu.locator("[data-menu=disconnect]")).toHaveCount(0)
  await expect(menu.locator("[data-menu=connect]")).toHaveCount(1)
})

test("⌘G opens the manual window's time field; a stamp, a clock time on the shown day and the range jumps move the waves", async ({
  page,
}) => {
  // One 24 h ISO text field (TimeField, phase 7a) replaced the native date
  // and time inputs; it reads `-10m` and `now` again.
  await openManual(page)
  const field = page.locator("[data-time-field]")
  const picker = page.locator("[data-time-picker]")
  const input = picker.locator("[data-time-input]")
  const span = FILE.t1 - FILE.t0
  await expect(field).toHaveAttribute("title", /^跳到時間 \((⌘|Ctrl\+)G\)$/)

  await page.locator("[data-row='TW.NACB..BHZ']").click()
  await page.keyboard.press("ControlOrMeta+g")
  await expect(picker).toBeVisible()
  await expect(input).toBeFocused()
  // It starts on the window's middle, 03:41 Taipei, and shows the zone.
  await expect(input).toHaveValue("2026-11-10 03:41:00")
  await expect(picker.locator("[data-time-zone]")).toHaveText("UTC+8")
  await expect(input).toHaveAttribute(
    "aria-describedby",
    (await picker.locator("[data-time-zone]").getAttribute("id")) ?? ""
  )
  await input.fill("2026-11-10 03:43:00")
  await input.press("Enter")
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({
      kind: "fixed",
      t0: AT - span / 2,
      t1: AT + span / 2,
    })
  await expect(picker).toHaveCount(0)

  // A clock time falls on the day the field shows, 2026-11-10.
  await page.keyboard.press("ControlOrMeta+g")
  await expect(input).toBeFocused()
  await input.fill("03:43:20")
  await input.press("Enter")
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({
      kind: "fixed",
      t0: AT + 20 - span / 2,
      t1: AT + 20 + span / 2,
    })

  // A stamp in another zone: 19:42 UTC the day before is 03:42 Taipei.
  await page.keyboard.press("ControlOrMeta+g")
  await input.fill("2026-11-09T19:42:00Z")
  await input.press("Enter")
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({
      kind: "fixed",
      t0: AT - 60 - span / 2,
      t1: AT - 60 + span / 2,
    })

  await page.keyboard.press("ControlOrMeta+g")
  await picker.locator("[data-time-jump=start]").click()
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({
      kind: "fixed",
      t0: FILE.t0 - span / 2,
      t1: FILE.t0 + span / 2,
    })
  await expect(picker).toHaveCount(0)

  await page.keyboard.press("ControlOrMeta+g")
  await picker.locator("[data-time-jump=end]").click()
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({
      kind: "fixed",
      t0: FILE.t1 - span / 2,
      t1: FILE.t1 + span / 2,
    })

  // Esc drops what was typed and closes the popover; nothing moves.
  const before = await viewportWindow(page)
  await page.keyboard.press("ControlOrMeta+g")
  await input.fill("03:40:00")
  await input.press("Escape")
  await expect(picker).toHaveCount(0)
  expect(await viewportWindow(page)).toEqual(before)
})

test("a time outside the loaded data says so and leaves the window alone", async ({
  page,
}) => {
  await openManual(page, "en")
  const before = { kind: "fixed", ...FILE }
  const picker = page.locator("[data-time-picker]")
  const input = picker.locator("[data-time-input]")
  const submit = picker.locator("[data-time-submit]")
  const error = picker.locator("[data-time-error]")
  const span = FILE.t1 - FILE.t0
  await page.keyboard.press("ControlOrMeta+g")
  await expect(input).toBeFocused()
  // Before the file starts (03:38) and after it ends (03:44).
  for (const text of ["03:30:00", "03:47:00"]) {
    await input.fill(text)
    await expect(submit).toBeDisabled()
    await input.press("Enter")
    await expect(error).toContainText("Outside loaded data range")
    await expect(error).toHaveClass(/text-warn/)
    await expect(input).toHaveAttribute("aria-invalid", "true")
    await expect(picker).toBeVisible()
    expect(await viewportWindow(page)).toEqual(before)
  }
  // Snapping takes the nearest edge, which can be applied.
  await error.getByRole("button", { name: "Snap to edge" }).click()
  await expect(error).toHaveCount(0)
  await expect(input).toHaveValue("2026-11-10 03:44:00")
  await expect(submit).toBeEnabled()
  await submit.click()
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({
      kind: "fixed",
      t0: FILE.t1 - span / 2,
      t1: FILE.t1 + span / 2,
    })
})

test("an entry the time field cannot read shows an inline error tied to the field and commits nothing", async ({
  page,
}) => {
  await openManual(page, "en")
  const before = { kind: "fixed", ...FILE }
  const picker = page.locator("[data-time-picker]")
  const input = picker.locator("[data-time-input]")
  const error = picker.locator("[data-time-error]")
  await page.keyboard.press("ControlOrMeta+g")
  await expect(input).toBeFocused()
  await expect(input).toHaveAttribute("aria-invalid", "false")
  // 12 h and US dates are not read: 24 h ISO only.
  for (const text of ["yesterday", "3:43 PM", "11/10/2026 03:43"]) {
    await input.fill(text)
    await input.press("Enter")
    await expect(error).toHaveText(
      "Unrecognised time. Try 2026-11-10 03:43, 03:43:20, -10m or now."
    )
    await expect(error).toHaveAttribute("role", "alert")
    await expect(input).toHaveAttribute("aria-invalid", "true")
    const describedBy = (await input.getAttribute("aria-describedby")) ?? ""
    expect(describedBy.split(" ")).toContain(await error.getAttribute("id"))
    await expect(input).toHaveValue(text)
    await expect(picker).toBeVisible()
    expect(await viewportWindow(page)).toEqual(before)
  }
  // Typing again clears it; a readable time goes.
  await input.fill("03:43")
  await expect(error).toHaveCount(0)
  await expect(input).toHaveAttribute("aria-invalid", "false")
  await input.press("Enter")
  await expect(picker).toHaveCount(0)
  const span = FILE.t1 - FILE.t0
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({ kind: "fixed", t0: AT - span / 2, t1: AT + span / 2 })
})

test("⌘G in the live window: a time leaves live follow and shows that time; now goes back to live", async ({
  page,
}) => {
  // The live window had no time field (79ac7c9); phase 7a gives it the
  // same 跳到時間 ⌘G as the manual window. A time moves the waves to a
  // fixed window of the live span, as the helicorder's click does.
  await openShell(page)
  const picker = page.locator("[data-time-picker]")
  const input = picker.locator("[data-time-input]")
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({ kind: "live", span_s: 600 })
  await expect(page.locator("[data-wave-toolbar] [data-live]")).toBeVisible()

  await page.locator("[data-row='TW.NACB..BHZ']").click()
  await page.keyboard.press("ControlOrMeta+g")
  await expect(picker).toBeVisible()
  await expect(input).toBeFocused()
  // No loaded data in the live window: no start / middle / end.
  await expect(picker.locator("[data-time-jump]")).toHaveCount(0)
  const target = Math.floor(FIXTURE_NOW) - 1800
  await input.fill(zoneText(target))
  await input.press("Enter")
  await expect(picker).toHaveCount(0)
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({ kind: "fixed", t0: target - 300, t1: target + 300 })
  await expect(page.locator("[data-wave-toolbar] [data-go-live]")).toBeVisible()

  // `-10m` is back from the engine's clock, and a time after now is refused.
  await page.keyboard.press("ControlOrMeta+g")
  await input.fill(zoneText(Math.floor(FIXTURE_NOW) + 3600))
  await input.press("Enter")
  await expect(picker.locator("[data-time-error]")).toHaveText(
    "Cannot select a future time"
  )
  expect(await viewportWindow(page)).toEqual({
    kind: "fixed",
    t0: target - 300,
    t1: target + 300,
  })
  await input.fill("-10m")
  await input.press("Enter")
  await expect(picker).toHaveCount(0)
  // 10 min before the clock, which runs on from FIXTURE_NOW: the window's
  // middle, a 600 s window ending 5 min ago.
  await expect
    .poll(async () => {
      const shown = await viewportWindow(page)
      return shown?.kind === "fixed" ? shown.t0 : 0
    })
    .toBeGreaterThan(target)
  const ago = await viewportWindow(page)
  expect(ago?.kind === "fixed" ? ago.t1 - ago.t0 : 0).toBeCloseTo(600, 6)
  expect(ago?.kind === "fixed" ? ago.t0 : 0).toBeGreaterThanOrEqual(
    FIXTURE_NOW - 900
  )
  expect(ago?.kind === "fixed" ? ago.t0 : 0).toBeLessThan(FIXTURE_NOW - 840)

  // `now` follows now again, like 回到即時.
  await page.keyboard.press("ControlOrMeta+g")
  await input.fill("now")
  await input.press("Enter")
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({ kind: "live", span_s: 600 })
  await expect(page.locator("[data-wave-toolbar] [data-live]")).toBeVisible()

  // The top bar's button opens the same field.
  await page.locator("header [data-time-field]").click()
  await expect(input).toBeFocused()
  await page.keyboard.press("Escape")
  await expect(picker).toHaveCount(0)
  expect(await viewportWindow(page)).toEqual({ kind: "live", span_s: 600 })
})

test("⌘Z and ⇧⌘Z send undo and redo; ⌘S saves the event", async ({ page }) => {
  // Event edits, and so undo/redo and ⌘N, are the manual window's (79ac7c9).
  await openManual(page)
  const start = (await commands(page)).length
  await pushEvent(page, {
    revision: 2,
    dirty: true,
    picks: [pick("TW.NACB..BHZ", "P", AT)],
  })
  await expect(page.locator("[data-event-state=dirty]")).toBeVisible()
  await page.keyboard.press("ControlOrMeta+z")
  await page.keyboard.press("ControlOrMeta+Shift+z")
  await expect.poll(() => sentSince(page, start)).toEqual(["undo", "redo"])

  await page.keyboard.press("ControlOrMeta+s")
  await expect
    .poll(() => sentSince(page, start))
    .toEqual(["undo", "redo", "save_event"])
  await expect(page.locator("[data-event-state=saved]")).toContainText("已儲存")

  // While a job runs the event is locked: undo and save send nothing. A new
  // event cancels the job (the engine's rule), so ⌘N still sends.
  await pushEvent(page, {
    revision: 5,
    dirty: true,
    pending: "autopick",
    progress: { stage: "picking", done: 1, total: 8, rows: [] },
    picks: [pick("TW.NACB..BHZ", "P", AT)],
  })
  await page.keyboard.press("ControlOrMeta+z")
  await page.keyboard.press("ControlOrMeta+s")
  await page.waitForTimeout(200)
  expect(await sentSince(page, start)).toEqual(["undo", "redo", "save_event"])
  await page.keyboard.press("ControlOrMeta+n")
  await expect
    .poll(() => sentSince(page, start))
    .toEqual(["undo", "redo", "save_event", "new_event"])
  await expect(modal(page, "confirm")).toHaveCount(0)
})

test("⌘N adds a new event at once, also when the current one is dirty", async ({
  page,
}) => {
  await openManual(page)
  // Counted from here: unfolding the event lists asks for the saved events
  // once (their 已儲存 section).
  await unfoldLists(page)
  await expect.poll(() => sentSince(page, 0)).toContain("list_saved_events")
  const start = (await commands(page)).length
  const list = page.locator("[data-event-panel] [data-event-row]")
  await pushEvent(page, {
    revision: 1,
    picks: [pick("TW.NACB..BHZ", "P", AT)],
    path: "20261110T034354Z_event.json",
  })
  await page.keyboard.press("ControlOrMeta+n")
  await expect.poll(() => sentSince(page, start)).toEqual(["new_event"])
  await expect(modal(page, "confirm")).toHaveCount(0)
  await expect(page.locator("[data-event-state=empty]")).toHaveText("空白")
  await showEventList(page)
  await expect(list).toHaveCount(2)

  // Opening never discards, so unsaved edits do not ask: the edited event
  // stays in the workspace.
  await pushEvent(page, {
    revision: 7,
    dirty: true,
    picks: [pick("TW.NACB..BHZ", "P", AT)],
  })
  await expect(page.locator("[data-event-state=dirty]")).toBeVisible()
  await page.keyboard.press("ControlOrMeta+n")
  await expect
    .poll(() => sentSince(page, start))
    .toEqual(["new_event", "new_event"])
  await expect(page.locator("[data-confirm]")).toHaveCount(0)
  await expect(page.locator("[data-event-state=empty]")).toBeVisible()
  await showEventList(page)
  await expect(list).toHaveCount(2)
  await expect(list.nth(0)).toHaveAttribute("data-dirty", "true")
  await expect(list.nth(0)).toHaveAttribute("data-current", "false")
  expect(await sentSince(page, start)).not.toContain("save_event")
})

test("removing a dirty event asks first: 取消 keeps it, 捨棄 removes it, 儲存後繼續 saves it first", async ({
  page,
}) => {
  // The event list (清單) and its row menus are the manual window's.
  await openManual(page)
  const confirm = modal(page, "confirm")
  const list = page.locator("[data-event-panel] [data-event-row]")
  const t = AT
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
  await showEventList(page)
  await expect(list).toHaveCount(3)
  await expect(list.nth(1)).toHaveAttribute("data-dirty", "true")
  // Counted from here: unfolding the event lists asks for the saved events
  // once (their 已儲存 section).
  const start = (await commands(page)).length

  // A clean event goes at once.
  await removeVia("e3", "remove-all")
  await expect
    .poll(removes)
    .toEqual([{ type: "remove_event", id: "e3", keep_picks: false }])
  await expect(confirm).toHaveCount(0)
  await expect(list).toHaveCount(2)
  // The row menu does not select the row it belongs to.
  await page.waitForTimeout(150)
  expect(await sentSince(page, start)).toEqual(["remove_event"])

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
  expect(await sentSince(page, start)).not.toContain("save_event")

  // 儲存後繼續 selects that event and saves it, then removes it once it is
  // no longer dirty, and goes back to the current event (the page sends the
  // remove as soon as the save is in, so it may come before the way back).
  await pushEvent(page, workspace(9))
  await expect(list).toHaveCount(3)
  const before = (await commands(page)).length
  // Without the automatic locate (see sentSince).
  const sentAfter = async () =>
    (await commands(page)).slice(before).filter((cmd) => cmd.type !== "locate")
  await removeVia("e2", "remove-all")
  await expect(confirm).toBeVisible()
  await save.click()
  await expect(confirm).toHaveCount(0)
  await expect.poll(async () => (await sentAfter()).length).toBe(4)
  const sent = await sentAfter()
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
  await showEventList(page)
  await expect(list).toHaveCount(2)
  await expect(
    page.locator("[data-event-panel] [data-event-row=e1]")
  ).toHaveAttribute("data-current", "true")
})

test("清空工作區 asks first when any event is dirty, and clears at once otherwise", async ({
  page,
}) => {
  await openManual(page)
  const start = (await commands(page)).length
  const confirm = modal(page, "confirm")
  const list = page.locator("[data-event-panel] [data-event-row]")
  // The event list's ⋯ menu.
  const clearVia = async () => {
    await page.locator("[data-event-panel] [data-events-menu]").click()
    await page
      .locator("[data-events-menu-popup] [data-menu=clear-workspace]")
      .click()
  }
  const clears = async () =>
    (await commands(page)).filter((cmd) => cmd.type === "clear_workspace")
  const t = AT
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
  await showEventList(page)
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
  // One empty event is left, so 清單 goes.
  await expect(page.locator("[data-event-state=empty]")).toHaveText("空白")
  await expect(
    page.locator("[data-event-panel] [data-review-event-list]")
  ).toHaveCount(0)
  await expect(list).toHaveCount(0)
  expect(await sentSince(page, start)).not.toContain("save_event")

  // Nothing unsaved: no dialog. The event's own ⋯ menu clears it too.
  await page.locator("[data-event-panel] [data-event-menu]").click()
  await page
    .locator("[data-event-menu-popup] [data-menu=clear-workspace]")
    .click()
  await expect.poll(clears).toHaveLength(2)
  await expect(page.locator("[data-confirm]")).toHaveCount(0)
})

test("? opens Settings on its shortcuts tab, one modal at a time", async ({
  page,
}) => {
  // The shortcut sheet is Settings' 快捷鍵 tab and the ⌨ button is gone
  // (79ac7c9).
  await openShell(page)
  const overlays = page.locator("[data-overlay=modal]")
  const settings = modal(page, "settings")
  const pane = settings.locator("[data-settings-pane]")
  await page.keyboard.press("?")
  await expect(settings).toBeVisible()
  await expect(pane).toHaveAttribute("data-settings-pane", "shortcuts")
  await page.keyboard.press("ControlOrMeta+,")
  await expect(overlays).toHaveCount(1)
  await expect(pane).toHaveAttribute("data-settings-pane", "shortcuts")
  await page.keyboard.press("Escape")
  await expect(overlays).toHaveCount(0)

  await page.keyboard.press("?")
  await expect(pane).toHaveAttribute("data-settings-pane", "shortcuts")
  await settings.getByRole("button", { name: "Close", exact: true }).click()
  await expect(overlays).toHaveCount(0)
})

test("⌘, and ⚙ open Settings on 一般, one modal at a time", async ({
  page,
}) => {
  await openShell(page)
  const overlays = page.locator("[data-overlay=modal]")
  const settings = modal(page, "settings")
  const pane = settings.locator("[data-settings-pane]")
  await page.keyboard.press("ControlOrMeta+,")
  await expect(settings).toBeVisible()
  await expect(pane).toHaveAttribute("data-settings-pane", "general")
  await page.keyboard.press("?")
  await expect(overlays).toHaveCount(1)
  await expect(pane).toHaveAttribute("data-settings-pane", "general")
  await page.keyboard.press("Escape")
  await expect(overlays).toHaveCount(0)

  await page.locator("[data-open=settings]").click()
  await expect(settings).toBeVisible()
  await expect(overlays).toHaveCount(1)
  await expect(pane).toHaveAttribute("data-settings-pane", "general")
  await settings.locator("[data-settings-tab=shortcuts]").click()
  await expect(pane).toHaveAttribute("data-settings-pane", "shortcuts")
})

// UI redesign phase 5: the channel details dialog is the store's one modal
// (`workspace.modal`), like Settings, so neither opens over the other.
test("channel details cannot open over Settings, nor Settings over channel details", async ({
  page,
}) => {
  await openWave(page, { query: "&span=10" })
  const settings = modal(page, "settings")
  const details = page.locator("[data-channel-details-modal]")
  const dialogs = page.locator("[data-slot=dialog]")
  const menu = page.locator("[data-row-menu]")
  const nslc = await page.locator("[data-row]").nth(1).getAttribute("data-row")
  const row = page.locator(`[data-row='${nslc}']`)
  const box = await row.boundingBox()
  if (!box) {
    throw new Error("missing row")
  }
  const rightClickRow = () =>
    page.mouse.click(box.x + box.width * 0.6, box.y + box.height / 2, {
      button: "right",
    })

  // Settings open: the row menu that opens channel details is out of reach.
  await page.keyboard.press("?")
  await expect(settings).toBeVisible()
  await rightClickRow()
  await page.waitForTimeout(200)
  await expect(menu).toHaveCount(0)
  await expect(details).toHaveCount(0)
  await expect(settings).toBeVisible()
  await expect(dialogs).toHaveCount(1)
  await page.keyboard.press("Escape")
  await expect(dialogs).toHaveCount(0)

  // Settings closed, the same gesture opens channel details.
  await rightClickRow()
  await expect(menu).toBeVisible()
  await menu.locator("[data-menu=channel-details]").click()
  await expect(details).toBeVisible()
  await expect(details).toContainText(nslc ?? "")

  // Channel details open: neither its keys nor ⚙ open Settings over it,
  // also when the click reaches the button behind the backdrop.
  await page.keyboard.press("ControlOrMeta+,")
  await page.keyboard.press("?")
  await page
    .locator("[data-open=settings]")
    .evaluate((node: HTMLElement) => node.click())
  await page.waitForTimeout(200)
  await expect(settings).toHaveCount(0)
  await expect(details).toBeVisible()
  await expect(dialogs).toHaveCount(1)
  await page.keyboard.press("Escape")
  await expect(dialogs).toHaveCount(0)

  // Nothing is left behind: Settings opens again.
  await page.keyboard.press("?")
  await expect(settings).toBeVisible()
  await expect(dialogs).toHaveCount(1)
})

// docs/STATE.md P18: the overrides are the engine's `keybindings` section.
// A recorded key is one set{keybindings}; a change made in another window
// (or an earlier session) applies at once, without a storage event.
test("a recorded shortcut is stored in the engine, and one from another window applies at once", async ({
  page,
}) => {
  await keepStoreAcrossReloads(page)
  await openShell(page)
  const overlays = page.locator("[data-overlay=modal]")
  const settings = modal(page, "settings")
  const pane = settings.locator("[data-settings-pane]")
  await page.keyboard.press("?")
  await expect(pane).toHaveAttribute("data-settings-pane", "shortcuts")
  const record = settings.locator("[data-record-shortcut='global.shortcuts']")
  await record.click()
  await expect(record).toHaveAttribute("aria-pressed", "true")
  await page.keyboard.press("k")
  await expect(record).toHaveAttribute("aria-pressed", "false")
  await expect(record.locator("kbd")).toHaveText(["K"])
  expect(await settingsSent(page, "keybindings")).toEqual([
    { overrides: { "global.shortcuts": { key: "k" } } },
  ])
  await page.keyboard.press("Escape")
  await expect(overlays).toHaveCount(0)
  await page.keyboard.press("?")
  await expect(overlays).toHaveCount(0)
  await page.keyboard.press("k")
  await expect(pane).toHaveAttribute("data-settings-pane", "shortcuts")
  await page.keyboard.press("Escape")
  await expect(overlays).toHaveCount(0)

  // Another window rebinds it.
  await storeSettings(page, {
    type: "set",
    section: "keybindings",
    patch: { overrides: { "global.shortcuts": { key: "j" } } },
  })
  await page.keyboard.press("k")
  await expect(overlays).toHaveCount(0)
  await page.keyboard.press("j")
  await expect(pane).toHaveAttribute("data-settings-pane", "shortcuts")
  await expect(record.locator("kbd")).toHaveText(["J"])

  // The next session starts with it.
  await page.reload()
  await waitReady(page)
  await page.keyboard.press("j")
  await expect(pane).toHaveAttribute("data-settings-pane", "shortcuts")

  // Reset all clears the section; ? works again.
  await settings.locator("[data-reset-all-shortcuts]").click()
  await expect(record.locator("kbd")).toHaveText(["?"])
  expect((await storedSettings(page)).keybindings).toEqual({ overrides: {} })
  await page.keyboard.press("Escape")
  await expect(overlays).toHaveCount(0)
  await page.keyboard.press("?")
  await expect(pane).toHaveAttribute("data-settings-pane", "shortcuts")
})

test("keys do nothing while typing in a field", async ({ page }) => {
  await openShell(page)
  await showLeftTab(page, "channels")
  // The 定位 tab's saved section asks for the saved events once on mount.
  const start = (await commands(page)).length
  const search = page.locator("[data-channel-search]")
  await search.click()
  await page.keyboard.press("?")
  await expect(search).toHaveValue("?")
  await page.keyboard.press("ControlOrMeta+s")
  await page.keyboard.press("ControlOrMeta+n")
  await page.keyboard.press("ControlOrMeta+z")
  await page.waitForTimeout(200)
  await expect(page.locator("[data-overlay=modal]")).toHaveCount(0)
  expect(await sentSince(page, start)).toEqual([])
  await page.keyboard.press("Escape")
  await expect(search).not.toBeFocused()
  await page.keyboard.press("?")
  await expect(modal(page, "settings")).toBeVisible()
})

test("Esc closes the modal, then disarms P/S, then clears the row selection", async ({
  page,
}) => {
  // P/S are armed in the manual window only (79ac7c9).
  await openManual(page)
  const row = page.locator("[data-row='TW.NACB..BHZ']")
  const armed = page.locator("[data-pick-tool=P]")
  const settings = modal(page, "settings")
  await row.click()
  await expect(row).toHaveAttribute("data-selected", "true")
  await armed.click()
  await expect(armed).toHaveAttribute("aria-pressed", "true")
  await page.keyboard.press("?")
  await expect(settings).toBeVisible()

  await page.keyboard.press("Escape")
  await expect(settings).toHaveCount(0)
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

test("panels collapse to strips, a strip icon opens its tab, and the column edges resize them", async ({
  page,
}) => {
  // No top pane any more (65dd7b0): the splitters are the side columns'
  // inner edges (data-left-splitter, data-right-splitter).
  await openShell(page)
  const plot = page.locator("[data-plot]").first()
  const left = page.locator("[data-left-panel]")
  const right = page.locator("[data-event-panel]")
  const width = async (box: Locator) =>
    Math.round((await box.boundingBox())?.width ?? 0)
  const before = await plot.boundingBox()
  expect(before).toBeTruthy()
  expect(await width(left)).toBe(320)
  expect(await width(right)).toBe(340)

  await left.locator("[data-panel-toggle]").click()
  await expect(left).toHaveAttribute("data-panel-collapsed", "true")
  expect(await width(left)).toBe(28)
  await right.locator("[data-event-toggle]").click()
  await expect(right).toHaveAttribute("data-panel-collapsed", "true")
  expect(await width(right)).toBe(28)
  await expect
    .poll(async () => (await plot.boundingBox())?.width ?? 0)
    .toBeGreaterThan((before?.width ?? 0) + 500)

  // A strip icon opens the panel on that tab. The 事件 column's strip icon
  // opens it on the group it showed, and moves no other panel.
  await left.locator("[data-tab=channels]").click()
  await expect(left).toHaveAttribute("data-panel-collapsed", "false")
  await expect(leftTab(page, "channels")).toHaveAttribute(
    "aria-selected",
    "true"
  )
  await right.locator("[data-events-rail]").click()
  await expect(right).toHaveAttribute("data-panel-collapsed", "false")
  await expect(right.locator("[data-event-group=auto]")).toHaveAttribute(
    "aria-pressed",
    "true"
  )
  await expect(leftTab(page, "channels")).toHaveAttribute(
    "aria-selected",
    "true"
  )

  // Dragging an inner edge resizes the column; a double-click resets it.
  const drag = async (splitter: Locator, dx: number) => {
    const bar = await splitter.boundingBox()
    if (!bar) {
      throw new Error("missing splitter")
    }
    const x = bar.x + bar.width / 2
    const y = bar.y + bar.height / 2
    await page.mouse.move(x, y)
    await page.mouse.down()
    await page.mouse.move(x + dx / 2, y, { steps: 4 })
    await page.mouse.move(x + dx, y, { steps: 4 })
    await page.mouse.up()
  }
  const leftEdge = page.locator("[data-left-splitter]")
  await drag(leftEdge, 120)
  await expect.poll(() => width(left)).toBe(440)
  await leftEdge.dblclick()
  await expect.poll(() => width(left)).toBe(320)

  const rightEdge = page.locator("[data-right-splitter]")
  await drag(rightEdge, -100)
  await expect.poll(() => width(right)).toBe(440)
  await rightEdge.dblclick()
  await expect.poll(() => width(right)).toBe(340)
})

/** Hides or shows the page the way minimising the window does. */
async function setPageHidden(page: Page, hidden: boolean) {
  await page.evaluate((value) => {
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      get: () => (value ? "hidden" : "visible"),
    })
    Object.defineProperty(document, "hidden", {
      configurable: true,
      get: () => value,
    })
    document.dispatchEvent(new Event("visibilitychange"))
  }, hidden)
}

test("the status-bar clock turns over on the engine's second, pauses while hidden and catches up when shown", async ({
  page,
}) => {
  await openShell(page)
  const utcText = (epoch: number) =>
    `UTC ${new Date(Math.floor(epoch) * 1000).toISOString().slice(11, 19)}`
  // The engine's clock reads 19:48:00.9 UTC as the stats arrive.
  const start = 1_794_253_680 + 0.9
  const seen = await page.evaluate(async (now) => {
    const engine = window.__QN_ENGINE as MockEngine
    engine.pushEvent({
      type: "stats",
      packets_per_s: 42,
      median_latency_s: 1.2,
      now,
      ntp: { synced: true, offset_s: 0.002, server: "time.exptech.com.tw" },
      latency: [],
    })
    const t0 = performance.now()
    ;(window as unknown as { __qnClockT0: number }).__qnClockT0 = t0
    const node = document.querySelector("[data-clock=utc]")
    const changes: { at: number; text: string }[] = []
    let last = ""
    while (performance.now() - t0 < 2300) {
      const text = node?.textContent ?? ""
      if (text !== last) {
        changes.push({ at: performance.now() - t0, text })
        last = text
      }
      await new Promise((resolve) => requestAnimationFrame(resolve))
    }
    return changes
  }, start)
  // Each second shows from the moment the engine's clock reaches it.
  const at = (text: string) =>
    seen.find((change) => change.text === text)?.at ?? Number.NaN
  for (const [offset, due] of [
    [1, 100],
    [2, 1100],
    [3, 2100],
  ] as const) {
    const when = at(utcText(start + offset))
    expect(when, utcText(start + offset)).toBeGreaterThanOrEqual(due - 20)
    expect(when, utcText(start + offset)).toBeLessThanOrEqual(due + 120)
  }

  // Hidden, the clock stands still; shown, it reads the engine's time at once.
  await setPageHidden(page, true)
  const utc = page.locator("[data-clock=utc]")
  const frozen = await utc.textContent()
  await page.waitForTimeout(1500)
  expect(await utc.textContent()).toBe(frozen)
  await setPageHidden(page, false)
  const elapsed = await page.evaluate(
    () =>
      (performance.now() -
        (window as unknown as { __qnClockT0: number }).__qnClockT0) /
      1000
  )
  await expect.poll(() => utc.textContent(), { timeout: 300 }).not.toBe(frozen)
  const shown = (await utc.textContent()) ?? ""
  expect([utcText(start + elapsed), utcText(start + elapsed + 0.3)]).toContain(
    shown
  )
})

test("the wave pane is the active pane and shows the accent bar", async ({
  page,
}) => {
  // The top pane (helicorder | map) is gone (65dd7b0): the helicorder has
  // its own window and the map is in the left panel, so the wave pane is
  // the main window's only pane.
  await openShell(page)
  const wave = page.locator("[data-pane=wave]")
  await page.locator("[data-wave-toolbar]").hover()
  await expect(wave).toHaveAttribute("data-active", "true")
  await expect(wave.locator("[data-active-bar]")).toHaveCount(1)
  await expect(page.locator("[data-pane]")).toHaveCount(1)
  await expect(page.locator("[data-active-bar]")).toHaveCount(1)
})

test("the workspace persists across a reload in the engine's store", async ({
  page,
}) => {
  // docs/STATE.md P18: the main window saves its layout with
  // set{workspace}, 1 s after the last change, and loads it from the store.
  await keepStoreAcrossReloads(page)
  await openShell(page)
  await pushStations(page, STATIONS)
  await showLeftTab(page, "channels")
  // A new channel goes next to its station's rows.
  const rows = [
    ...DEFAULT_ROWS.slice(0, 2),
    "TW.NACB..BHN",
    ...DEFAULT_ROWS.slice(2),
  ]
  await page.locator("[data-channel='TW.NACB..BHN']").click()
  await expect.poll(() => viewportRows(page)).toEqual(rows)
  await page.locator("[data-zoom=out]").click()
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({
      kind: "live",
      span_s: 1200,
    })
  // F toggles the wave filter on: the last filter (band-pass 1–10 Hz).
  await page.locator("[data-wave-toolbar]").hover()
  await page.keyboard.press("f")
  await expect.poll(() => viewportFilter(page)).toEqual(BANDPASS)
  await page.locator("[data-event-panel] [data-event-toggle]").click()
  await expect(page.locator("[data-event-panel]")).toHaveAttribute(
    "data-panel-collapsed",
    "true"
  )
  // A fixed window is not kept: only the live span is.
  await page.locator("[data-pan=back]").click()
  await expect
    .poll(async () => (await viewportWindow(page))?.kind)
    .toBe("fixed")

  await expect
    .poll(() => storedLayout(page))
    .toMatchObject({
      live_span_s: 1200,
      left: { tab: "channels", collapsed: false },
      event_panel: { collapsed: true },
      filter: BANDPASS,
    })
  const stored = await storedLayout(page)
  const kept = (stored?.rows ?? []) as { nslc: string }[]
  expect(kept.map((row) => row.nslc)).toEqual(rows)
  expect(stored).not.toHaveProperty("liveSpan")
  expect(stored).not.toHaveProperty("top")

  await page.reload()
  await waitReady(page)
  await expect(leftTab(page, "channels")).toHaveAttribute(
    "aria-selected",
    "true"
  )
  await expect(page.locator("[data-panel=channels]")).toBeVisible()
  await expect(page.locator("[data-event-panel]")).toHaveAttribute(
    "data-panel-collapsed",
    "true"
  )
  // The page starts live on the startup span from Settings (10 min by
  // default, c31e017), not on the last live span.
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({
      kind: "live",
      span_s: 600,
    })
  await expect.poll(() => viewportRows(page)).toEqual(rows)
  await expect.poll(() => viewportFilter(page)).toEqual(BANDPASS)
})

/** Drags a column's inner edge by `dx` px. */
async function dragEdge(page: Page, splitter: Locator, dx: number) {
  const bar = await splitter.boundingBox()
  if (!bar) {
    throw new Error("missing splitter")
  }
  const x = bar.x + bar.width / 2
  const y = bar.y + bar.height / 2
  await page.mouse.move(x, y)
  await page.mouse.down()
  await page.mouse.move(x + dx / 2, y, { steps: 4 })
  await page.mouse.move(x + dx, y, { steps: 4 })
  await page.mouse.up()
}

// UI redesign phase 5: the side column widths are part of the main window's
// layout (`left_width_px`, `right_width_px`, docs/SETTINGS_FORMAT.md 4.12),
// saved like the rest of it and drawn again after a reload.
test("the side column widths persist across a reload in the engine's store", async ({
  page,
}) => {
  await keepStoreAcrossReloads(page)
  await openShell(page)
  const left = page.locator("[data-left-panel]")
  const right = page.locator("[data-event-panel]")
  const width = async (box: Locator) =>
    Math.round((await box.boundingBox())?.width ?? 0)
  expect(await width(left)).toBe(320)
  expect(await width(right)).toBe(340)

  await dragEdge(page, page.locator("[data-left-splitter]"), 120)
  await dragEdge(page, page.locator("[data-right-splitter]"), -100)
  await expect.poll(() => width(left)).toBe(440)
  await expect.poll(() => width(right)).toBe(440)
  await expect
    .poll(() => storedLayout(page))
    .toMatchObject({ left_width_px: 440, right_width_px: 440 })

  await page.reload()
  await waitReady(page)
  await expect.poll(() => width(left)).toBe(440)
  await expect.poll(() => width(right)).toBe(440)

  // Folded and unfolded, a column keeps its width.
  await left.locator("[data-panel-toggle]").click()
  await expect(left).toHaveAttribute("data-panel-collapsed", "true")
  await left.locator("[data-panel-toggle]").click()
  await expect(left).toHaveAttribute("data-panel-collapsed", "false")
  expect(await width(left)).toBe(440)

  // A double-click resets a column to its default, which is kept as well.
  await page.locator("[data-right-splitter]").dblclick()
  await expect.poll(() => width(right)).toBe(340)
  await expect
    .poll(() => storedLayout(page))
    .toMatchObject({ left_width_px: 440, right_width_px: 340 })
  await page.reload()
  await waitReady(page)
  await expect.poll(() => width(left)).toBe(440)
  await expect.poll(() => width(right)).toBe(340)
})

test("a broken workspace value falls back to defaults, field by field", async ({
  page,
}) => {
  // As another build or a hand-edited store might leave it.
  await openShell(page, {
    store: {
      config: [
        {
          type: "set",
          section: "workspace",
          base_revision: 0,
          patch: {
            left: "nonsense",
            rows: "nonsense",
            event_panel: 7,
            live_span_s: "long",
          },
        },
      ],
    },
  })
  await expect(leftTab(page, "map")).toHaveAttribute("aria-selected", "true")
  await expect(page.locator("[data-event-panel]")).toHaveAttribute(
    "data-panel-collapsed",
    "false"
  )
  await expect.poll(() => viewportRows(page)).toEqual(DEFAULT_ROWS)
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({
      kind: "live",
      span_s: 600,
    })
})

test("one broken workspace field does not reset the others", async ({
  page,
}) => {
  await openShell(page, {
    store: {
      config: [
        {
          type: "set",
          section: "workspace",
          base_revision: 0,
          patch: {
            left: { tab: "channels", collapsed: false },
            top: "nonsense",
            rows: [{ nslc: "not-a-channel", kind: "wave" }],
            live_span_s: "long",
            event_panel: { collapsed: true, open: { picks: false } },
          },
        },
      ],
    },
  })
  await expect(leftTab(page, "channels")).toHaveAttribute(
    "aria-selected",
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
      span_s: 600,
    })
})
