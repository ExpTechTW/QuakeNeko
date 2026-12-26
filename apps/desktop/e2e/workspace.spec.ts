import { mkdirSync } from "node:fs"

import { expect, test, type Locator, type Page } from "@playwright/test"

import type {
  AutoEventItem,
  CatalogItem,
  EventCommand,
  EventView,
  MockEngine,
  MonitorPickItem,
  SavedEvent,
} from "../src/engine/client.ts"
import {
  buildFrame,
  eventItem,
  eventView,
  openWave,
  origin,
  pick,
  PLOT,
  plotBox,
  pushEvent,
  pushFrame,
  pushNotice,
  pushStations,
  rowMidY,
  running,
  sent,
  shownWindow,
  xAt,
  type FrameRow,
} from "./helpers-wave.ts"
import { stationList } from "./helpers-event.ts"
import { showEventGroup } from "./helpers-shell.ts"
import { settingsSent, storedSettings, storeSettings } from "./helpers-prefs.ts"

// docs/DESIGN.md, "Workspace": many picks per channel, many events, and
// automatic association, end to end against `MockEngine`. The wave markers
// come from the event view (current event, other events, unassociated); the
// event panel lists the events and the unassociated picks; opening never
// discards; a running job refuses edits and says why.
//
// Picks are edited in the manual window (79ac7c9), so the workspace opens
// there. Its event panel is the right column's 事件 tab (3f67185), with the
// sub-tabs 概覽 · 挑選 · 到時 · 清單: 清單 (the event list) shows once there
// are two events or unassociated picks, and 挑選 carries the unassociated
// picks under its table. The catalogue and saved events moved from the left
// panel to the right column's 定位 tab; 自動 shows there in the live window.
//
// Screenshots: set QN_WORKSPACE_SHOTS to a directory to write wave-rows.png,
// event-panel.png and pick-menu.png (1280×800, dark, zh-TW). Without it the
// tests run and only the screenshot calls are skipped.

const SHOTS = process.env.QN_WORKSPACE_SHOTS ?? ""

const SPAN = 120
const WINDOW = { t0: 0, t1: SPAN }
const Z = "TW.NACB..BHZ"
const N = "TW.NACB..BHN"
const E = "TW.NACB..BHE"
const KMNB = "TW.KMNB..BHZ"
const SSLB = "TW.SSLB..BHZ"
const BUSY = "工作進行中"
/** The dark theme's --phase-p. */
const P_INK = "rgb(56, 189, 248)"

/**
 * KMNB, the three NACB components, SSLB. The NACB arrivals: a P 0.5 s after
 * the current event's P (its label goes), and one 0.5 s after event #2's P on
 * BHN (another event's pick does not take its label).
 */
const ROWS: FrameRow[] = [
  { label: KMNB },
  { label: Z, arrivals: [{ phase: "P", time: 30.5 }] },
  { label: N, arrivals: [{ phase: "P", time: 50.5 }] },
  { label: E },
  { label: SSLB },
]

/** Every command a running job refuses. */
const LOCKED: EventCommand["type"][] = [
  "select_event",
  "remove_event",
  "place_pick",
  "move_pick",
  "set_phase",
  "set_uncertainty",
  "set_polarity",
  "set_weight",
  "delete_pick",
  "associate_pick",
  "unassociate_pick",
]

/** The pick edits the keys and the pick menu send. */
const EDITS: EventCommand["type"][] = LOCKED.filter(
  (type) => type !== "select_event" && type !== "remove_event"
)

// ------------------------------------------------------------------ setup

/**
 * The manual window in zh-TW on a fixed 0–120 s window with `rows` drawn;
 * `manual = false` opens the live window, which draws the picks too.
 */
async function openWorkspace(
  page: Page,
  rows: FrameRow[] = ROWS,
  manual = true
) {
  await openWave(page, {
    locale: "zh-TW",
    query: `&fixed&span=${SPAN}`,
    manual: manual
      ? { ...WINDOW, channels: rows.map((row) => row.label) }
      : undefined,
  })
  await pushFrame(page, buildFrame({ t0: 0, t1: SPAN, rows }))
  await expect
    .poll(() => shownWindow(page))
    .toEqual({ kind: "fixed", ...WINDOW })
  await expect(page.locator("[data-row]")).toHaveCount(rows.length)
}

/** Writes a screenshot only when QN_WORKSPACE_SHOTS names a directory. */
async function shot(page: Page, name: string) {
  if (SHOTS === "") {
    return
  }
  mkdirSync(SHOTS, { recursive: true })
  await page.screenshot({ path: `${SHOTS}/${name}` })
}

/** The marker of pick `id` on its `nth` row of the station (top to bottom). */
function marker(page: Page, id: string, nth = 0): Locator {
  return page.locator(`[data-pick-id="${id}"]`).nth(nth)
}

/** Each marker with the wave row it sits in, top to bottom, left to right. */
async function marks(page: Page) {
  const rows = await page
    .locator("[data-row]")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getBoundingClientRect().top)
    )
  const picks = await page.locator("[data-pick]").evaluateAll((nodes) =>
    nodes.map((node) => ({
      id: node.getAttribute("data-pick-id") ?? "",
      phase: node.getAttribute("data-pick") ?? "",
      owner: node.getAttribute("data-owner") ?? "",
      ink: node.getAttribute("data-ink") ?? "",
      line:
        node
          .querySelector("[data-pick-line]")
          ?.getAttribute("data-pick-line") ?? "",
      label: node.querySelector("[data-pick-label]")?.textContent ?? "",
      top: node.getBoundingClientRect().top,
      left: node.getBoundingClientRect().left,
    }))
  )
  return picks
    .map((item) => ({
      ...item,
      row: rows.findIndex((top) => Math.abs(top - item.top) < 2),
    }))
    .sort((a, b) => a.row - b.row || a.left - b.left)
}

async function cssColor(page: Page, token: string): Promise<string> {
  return page.evaluate((name) => {
    const probe = document.createElement("span")
    probe.style.color = `var(${name})`
    document.body.append(probe)
    const color = getComputedStyle(probe).color
    probe.remove()
    return color
  }, token)
}

/** The colour of one screen pixel, read back from a screenshot. */
async function screenPixel(page: Page, x: number, y: number) {
  const png = await page.screenshot({
    clip: { x: Math.floor(x), y: Math.floor(y), width: 1, height: 1 },
  })
  return page.evaluate(async (encoded) => {
    const image = new Image()
    image.src = `data:image/png;base64,${encoded}`
    await image.decode()
    const canvas = document.createElement("canvas")
    canvas.width = image.width
    canvas.height = image.height
    const context = canvas.getContext("2d")
    context?.drawImage(image, 0, 0)
    return Array.from(context?.getImageData(0, 0, 1, 1).data ?? []).slice(0, 3)
  }, png.toString("base64"))
}

/** Page x of `time` on the fixed 0–120 s window. */
async function xOf(page: Page, time: number): Promise<number> {
  return xAt(await plotBox(page), WINDOW, time)
}

/** Seconds per CSS pixel of the plot on the fixed window. */
async function secondsPerPx(page: Page): Promise<number> {
  return SPAN / (await plotBox(page)).width
}

/** Lets a stray command arrive before checking that none did. */
async function settle(page: Page) {
  await page.waitForTimeout(200)
}

/**
 * Unfolds the review inspector's event lists (本次偵測, 目錄, 已儲存, and
 * 清單 with two events or unassociated picks); they stay as the user left
 * them.
 */
async function showLists(page: Page) {
  const lists = page.locator("[data-event-panel] [data-review-events]")
  await expect(lists).toBeVisible()
  if ((await lists.getAttribute("data-open")) !== "true") {
    await lists.locator("[data-review-toggle]").click()
  }
  await expect(lists).toHaveAttribute("data-open", "true")
}

/** Unfolds the event lists' 目錄 or 已儲存 section (each starts folded). */
async function openSection(page: Page, name: "catalog" | "saved") {
  const section = page.locator(`[data-section=${name}]`)
  await expect(section).toBeVisible()
  if ((await section.getAttribute("data-open")) !== "true") {
    await section.locator("button[aria-expanded]").first().click()
  }
  await expect(section).toHaveAttribute("data-open", "true")
}

/** The event list (清單), in the event lists under the inspector's sections. */
async function showEventList(page: Page) {
  await showLists(page)
  await expect(
    page.locator("[data-event-panel] [data-review-event-list]")
  ).toBeVisible()
}

/** 3 挑選: the picks table with the unassociated picks under it. */
async function showPicks(page: Page) {
  const part = page.locator("[data-event-panel] [data-review-section=picks]")
  await expect(part).toBeVisible()
  if ((await part.getAttribute("data-open")) !== "true") {
    await part.locator("[data-review-toggle]").click()
  }
  await expect(part).toHaveAttribute("data-open", "true")
}

function eventRow(page: Page, id: string): Locator {
  return page.locator(`[data-event-panel] [data-event-row=${id}]`)
}

function eventRows(page: Page): Locator {
  return page.locator("[data-event-panel] [data-event-list] [data-event-row]")
}

async function eventRowIds(page: Page): Promise<string[]> {
  return eventRows(page).evaluateAll((nodes) =>
    nodes.map((node) => node.getAttribute("data-event-row") ?? "")
  )
}

async function chipsOf(page: Page, id: string): Promise<string[]> {
  return eventRow(page, id)
    .locator("[data-event-chip]")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getAttribute("data-event-chip") ?? "")
    )
}

function confirmModal(page: Page): Locator {
  return page.locator("[data-modal=confirm]")
}

/** Opens a row's ⋯ menu (it shows on hover) and returns its popup. */
async function rowMenu(page: Page, id: string, force = false) {
  const row = eventRow(page, id)
  await row.hover({ force })
  await row.locator("[data-event-row-menu]").click({ force })
  const popup = page.locator("[data-event-row-popup]")
  await expect(popup).toBeVisible()
  return popup
}

async function clearWorkspace(page: Page) {
  await page.locator("[data-event-panel] [data-events-menu]").click()
  await page
    .locator("[data-events-menu-popup] [data-menu=clear-workspace]")
    .click()
}

async function pickRowIds(page: Page): Promise<string[]> {
  return page
    .locator("[data-event-panel] [data-pick-row]")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getAttribute("data-pick-row") ?? "")
    )
}

async function unassociatedRowIds(page: Page): Promise<string[]> {
  return page
    .locator("[data-unassociated-row]")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getAttribute("data-unassociated-row") ?? "")
    )
}

async function pushLeftLists(
  page: Page,
  lists: {
    catalog: CatalogItem[]
    saved: SavedEvent[]
    auto: AutoEventItem[]
  }
) {
  await pushNotice(page, {
    type: "catalog",
    catalog: {
      state: "ready",
      items: lists.catalog,
      fetched_at: lists.catalog[0]?.time ?? null,
      message: null,
    },
  })
  await pushNotice(page, {
    type: "saved_events",
    dir: "/mock/QuakeNeko/events",
    items: lists.saved,
  })
  await pushNotice(page, { type: "auto_events", items: lists.auto })
}

const QUAKE: CatalogItem = {
  id: "cwa-1",
  time: 40,
  lat: 23.9,
  lon: 121.6,
  depth_km: 12,
  magnitude: 4.1,
  mag_type: "ML",
  place: "花蓮縣近海",
}

const SAVED_PATH = "19700101T000035Z_event.json"

const SAVED: SavedEvent = {
  path: SAVED_PATH,
  name: "19700101T000035Z_event",
  time: 35,
  magnitude: 3.2,
  mag_type: "ML",
  n_picks: 1,
  located: true,
}

const AUTO: AutoEventItem = {
  id: "qn-a",
  status: "open",
  revision: 2,
  created_at: 60,
  updated_at: 80,
  origin: {
    time: 45,
    lat: 23.8,
    lon: 121.5,
    depth_km: 9,
    rms: 0.2,
    quality: "B",
  },
  magnitude: { value: 3.6, type: "ML" },
  picks: 9,
  stations: 6,
  place: null,
  path: "/mock/QuakeNeko/events/auto/qn-a.xml",
}

// ------------------------------------------------------------------ waves

test("several P picks on one station: owners, labels, solid or dashed, 45% for other events, filled on their own channel, tooltips", async ({
  page,
}) => {
  await openWorkspace(page)
  const own = pick(Z, "P", 30)
  const theirs = pick(Z, "P", 50, {
    event_id: "e2",
    source: "Automatic",
    method: "auto",
    probability: 0.87,
  })
  const looseP = pick(N, "P", 70, {
    event_id: null,
    source: "Automatic",
    method: "auto",
    probability: 0.42,
  })
  const looseS = pick(E, "S", 90, {
    event_id: null,
    source: "Automatic",
    method: "auto",
  })
  await pushEvent(
    page,
    eventView({
      picks: [own],
      other_picks: [theirs, looseP, looseS],
      events: [
        eventItem("e1", 1),
        eventItem("e2", 2, { time: 50, n_picks: 1, n_stations: 1 }),
      ],
    })
  )

  // A pick shows on every row of its station, filled on the channel it was
  // made on. KMNB and SSLB have none.
  await expect
    .poll(async () =>
      (await marks(page)).map(
        (item) =>
          `${item.row}:${item.phase}:${item.owner}:${item.ink}:${item.line}:${item.label}`
      )
    )
    .toEqual([
      "1:P:current:filled:solid:P",
      "1:P:other:filled:solid:P·2",
      "1:P:unassociated:outlined:dashed:P?",
      "1:S:unassociated:outlined:dashed:S?",
      "2:P:current:outlined:solid:P",
      "2:P:other:outlined:solid:P·2",
      "2:P:unassociated:filled:dashed:P?",
      "2:S:unassociated:outlined:dashed:S?",
      "3:P:current:outlined:solid:P",
      "3:P:other:outlined:solid:P·2",
      "3:P:unassociated:outlined:dashed:P?",
      "3:S:unassociated:filled:dashed:S?",
    ])
  expect((await marks(page)).map((item) => item.id).slice(0, 4)).toEqual([
    own.id,
    theirs.id,
    looseP.id,
    looseS.id,
  ])

  // Numbers: the current event's #1, event #2's, none when unassociated.
  await expect(marker(page, own.id)).toHaveAttribute("data-event-number", "1")
  await expect(marker(page, theirs.id)).toHaveAttribute(
    "data-event-number",
    "2"
  )
  await expect(marker(page, looseP.id)).not.toHaveAttribute("data-event-number")

  // Another event's pick: its phase colour, solid, at 45%.
  // The fade sits on the line and the label, not on the zero-width box.
  const other = marker(page, theirs.id)
  for (const part of ["[data-pick-line]", "[data-pick-label]"]) {
    await expect(other.locator(part)).toHaveCSS("opacity", "0.45")
  }
  await expect(other.locator("[data-pick-line]")).toHaveCSS(
    "background-color",
    P_INK
  )
  await expect(marker(page, own.id)).toHaveCSS("opacity", "1")
  await expect(marker(page, own.id).locator("[data-pick-line]")).toHaveCSS(
    "background-color",
    P_INK
  )
  await expect(marker(page, own.id).locator("[data-pick-label]")).toHaveCSS(
    "background-color",
    P_INK
  )
  // Outlined on the station's other rows.
  await expect(
    marker(page, own.id, 1).locator("[data-pick-label]")
  ).not.toHaveCSS("background-color", P_INK)
  await expect(marker(page, own.id, 1).locator("[data-pick-label]")).toHaveCSS(
    "color",
    P_INK
  )

  // Unassociated: grey and dashed, fully opaque; filled grey on BHN only.
  const grey = await cssColor(page, "--muted-foreground")
  for (const loose of [looseP, looseS]) {
    const line = marker(page, loose.id).locator("[data-pick-line]")
    await expect(marker(page, loose.id)).toHaveCSS("opacity", "1")
    await expect(line).toHaveCSS("border-left-style", "dashed")
    await expect(line).toHaveCSS("border-left-color", grey)
  }
  await expect(
    marker(page, looseP.id, 1).locator("[data-pick-label]")
  ).toHaveCSS("background-color", grey)
  await expect(
    marker(page, looseP.id, 0).locator("[data-pick-label]")
  ).toHaveCSS("color", grey)
  await expect(
    marker(page, looseP.id, 0).locator("[data-pick-label]")
  ).not.toHaveCSS("background-color", grey)

  // Theoretical arrivals are the current event's, and each keeps its label:
  // the one next to its P as well as the one next to event #2's P.
  const arrivals = page.locator("[data-arrival]")
  await expect(arrivals).toHaveCount(2)
  await expect(arrivals.nth(0)).toHaveText("~P")
  await expect(arrivals.nth(1)).toHaveText("~P")
  await expect(arrivals.nth(0)).not.toHaveAttribute("data-owner")
  await expect(arrivals.nth(0)).toHaveCSS("border-left-style", "dashed")

  // Tooltips: whose pick it is, how it was made, its probability. The
  // current event's picks need none.
  const tip = page.locator("[data-pick-tip]")
  await page.mouse.move((await xOf(page, 30)) + 3, await rowMidY(page, 1))
  await expect(marker(page, own.id)).toHaveAttribute("data-highlighted", "true")
  await expect(tip).toHaveCount(0)
  await page.mouse.move((await xOf(page, 50)) + 3, await rowMidY(page, 1))
  await expect(other).toHaveAttribute("data-highlighted", "true")
  await expect(tip).toHaveAttribute("data-pick-tip", theirs.id)
  await expect(tip).toHaveText("事件 #2 · AI 挑選 · 機率 0.87")
  await page.mouse.move((await xOf(page, 70)) + 3, await rowMidY(page, 2))
  await expect(tip).toHaveAttribute("data-pick-tip", looseP.id)
  await expect(tip).toHaveText("未關聯 · AI 挑選 · 機率 0.42")
  await page.mouse.move((await xOf(page, 90)) - 3, await rowMidY(page, 3))
  await expect(tip).toHaveAttribute("data-pick-tip", looseS.id)
  await expect(tip).toHaveText("未關聯 · AI 挑選 · 機率 —")
  await page.mouse.move(5, 5)
  await expect(tip).toHaveCount(0)
})

// Over the WebGL canvas WebKit composites a marker's zero-width box apart
// and paints its overflowing children at full strength, so a fade on the box
// shows only in the computed style. The pixels must be faded too.
test("other events' markers are faded on screen too, not only in the computed style", async ({
  page,
}) => {
  await openWorkspace(page)
  const own = pick(Z, "P", 30)
  const theirs = pick(Z, "P", 60, { event_id: "e2" })
  await pushEvent(
    page,
    eventView({
      picks: [own],
      other_picks: [theirs],
      events: [eventItem("e1", 1), eventItem("e2", 2)],
    })
  )
  await expect(marker(page, theirs.id).locator("[data-pick-label]")).toHaveCSS(
    "opacity",
    "0.45"
  )
  await page.mouse.move(5, 5)
  // Inside each filled label, clear of its text: x + 5 px, y + 5 px.
  const inside = async (id: string) => {
    const box = await marker(page, id).boundingBox()
    return screenPixel(page, (box?.x ?? 0) + 5, (box?.y ?? 0) + 5)
  }
  const solid = await inside(own.id)
  expect(solid[2]).toBeGreaterThan(230)
  // 45% of rgb(56, 189, 248) over the dark plot has a blue near 130.
  const faded = await inside(theirs.id)
  expect(faded[2]).toBeLessThan(170)
})

// docs/DESIGN.md, "Phase colours": the monitor wall draws the live monitor's
// picks by the review desk's rules. A pick of a monitor event is solid in its
// phase colour, a pick of no event grey and dashed (`S?`); the label is filled
// on the pick's own channel.
test("the monitor wall draws its auto picks as the review desk draws picks: associated solid in the phase colour, unassociated grey dashed", async ({
  page,
}) => {
  await openWorkspace(page, ROWS, false)
  // Workspace picks to compare with: the current event's P on BHZ, an
  // unassociated S on BHN.
  const own = pick(Z, "P", 20)
  const loose = pick(N, "S", 40, { event_id: null })
  await pushEvent(
    page,
    eventView({
      picks: [own],
      other_picks: [loose],
      events: [eventItem("e1", 1)],
    })
  )
  await expect(page.locator("[data-pick]")).toHaveCount(6)
  // The monitor's: a P of event qn-a on BHZ, an S of no event on BHN.
  const linked: MonitorPickItem = {
    id: "m-linked",
    nslc: Z,
    phase: "P",
    time: 60,
    probability: 0.9,
    method: "auto",
    auto_id: "qn-a",
  }
  const lone: MonitorPickItem = {
    ...linked,
    id: "m-lone",
    nslc: N,
    phase: "S",
    time: 80,
    probability: 0.4,
    auto_id: null,
  }
  await pushNotice(page, { type: "monitor_picks", picks: [linked, lone] })
  const auto = (id: string, nth = 0) =>
    page.locator(`[data-auto-pick-id="${id}"]`).nth(nth)
  // One marker per row of the station (BHZ, BHN, BHE); the workspace's
  // selectors do not count them.
  await expect(page.locator("[data-auto-pick-id='m-linked']")).toHaveCount(3)
  await expect(page.locator("[data-auto-pick-id='m-lone']")).toHaveCount(3)
  await expect(page.locator("[data-auto-pick]")).toHaveCount(6)
  await expect(page.locator("[data-pick]")).toHaveCount(6)

  // Associated: solid, the P colour, `P` filled on BHZ and outlined on BHN.
  await expect(auto("m-linked")).toHaveAttribute("data-auto-pick", "P")
  await expect(auto("m-linked")).toHaveAttribute("data-associated", "true")
  await expect(auto("m-linked")).toHaveAttribute("data-owner", "current")
  await expect(auto("m-linked")).toHaveAttribute("data-ink", "filled")
  await expect(auto("m-linked", 1)).toHaveAttribute("data-ink", "outlined")
  const linkedLine = auto("m-linked").locator("[data-pick-line]")
  await expect(linkedLine).toHaveAttribute("data-pick-line", "solid")
  await expect(linkedLine).toHaveCSS("background-color", P_INK)
  await expect(linkedLine).toHaveCSS("opacity", "1")
  const linkedLabel = auto("m-linked").locator("[data-pick-label]")
  await expect(linkedLabel).toHaveText("P")
  await expect(linkedLabel).toHaveCSS("background-color", P_INK)

  // Unassociated: grey, dashed, `S?`, fully opaque, filled on BHN only.
  const grey = await cssColor(page, "--muted-foreground")
  await expect(auto("m-lone")).toHaveAttribute("data-auto-pick", "S")
  await expect(auto("m-lone")).toHaveAttribute("data-associated", "false")
  await expect(auto("m-lone")).toHaveAttribute("data-owner", "unassociated")
  await expect(auto("m-lone")).toHaveAttribute("data-ink", "outlined")
  await expect(auto("m-lone", 1)).toHaveAttribute("data-ink", "filled")
  const loneLine = auto("m-lone").locator("[data-pick-line]")
  await expect(loneLine).toHaveAttribute("data-pick-line", "dashed")
  await expect(loneLine).toHaveCSS("border-left-style", "dashed")
  await expect(loneLine).toHaveCSS("border-left-color", grey)
  await expect(loneLine).toHaveCSS("opacity", "1")
  await expect(auto("m-lone").locator("[data-pick-label]")).toHaveText("S?")

  // Style for style the same as the review desk's markers of the same kind
  // on the same row.
  const looks = (selector: string) =>
    page
      .locator(selector)
      .first()
      .evaluate((node) => {
        const pick = (part: string) => {
          const found = node.querySelector(part)
          return found ? getComputedStyle(found) : null
        }
        const line = pick("[data-pick-line]")
        const label = pick("[data-pick-label]")
        return {
          ink: node.getAttribute("data-ink"),
          owner: node.getAttribute("data-owner"),
          lineKind: node
            .querySelector("[data-pick-line]")
            ?.getAttribute("data-pick-line"),
          lineStyle: line?.borderLeftStyle,
          lineBorder: line?.borderLeftColor,
          lineFill: line?.backgroundColor,
          lineWidth: line?.width,
          lineOpacity: line?.opacity,
          labelFill: label?.backgroundColor,
          labelText: label?.color,
          labelBorder: label?.borderTopColor,
          labelOpacity: label?.opacity,
        }
      })
  expect(await looks("[data-auto-pick-id='m-linked']")).toEqual(
    await looks(`[data-pick-id="${own.id}"]`)
  )
  expect(await looks("[data-auto-pick-id='m-lone']")).toEqual(
    await looks(`[data-pick-id="${loose.id}"]`)
  )
})

test("a click selects the pick within 8 px, the current event's first, else the nearest; A, U, Delete and X act on it; Esc clears it", async ({
  page,
}) => {
  await openWorkspace(page)
  const px = await secondsPerPx(page)
  const own = pick(Z, "P", 30)
  // 3 px from the current event's P.
  const near = pick(Z, "P", 30 + 3 * px, { event_id: null })
  const theirs = pick(Z, "P", 50, { event_id: "e2" })
  // 4 px after event #2's P.
  const loose = pick(Z, "P", 50 + 4 * px, { event_id: null })
  await pushEvent(
    page,
    eventView({
      picks: [own],
      other_picks: [near, theirs, loose],
      events: [eventItem("e1", 1), eventItem("e2", 2)],
    })
  )
  await expect(page.locator("[data-pick]")).toHaveCount(12)
  const y = await rowMidY(page, 1)
  const selected = page.locator("[data-pick][data-selected='true']")
  const selectedIds = () =>
    selected.evaluateAll((nodes) => [
      ...new Set(nodes.map((node) => node.getAttribute("data-pick-id"))),
    ])

  // Right on the unassociated pick: the current event's P, 3 px off, wins.
  await page.mouse.click(await xOf(page, near.time), y)
  await expect.poll(selectedIds).toEqual([own.id])
  await expect(marker(page, own.id)).toHaveAttribute("data-selected", "true")
  await expect(marker(page, near.id)).toHaveAttribute("data-selected", "false")
  // Selected on every row of the station.
  await expect(selected).toHaveCount(3)

  // Esc clears the selection.
  await page.keyboard.press("Escape")
  await expect(selected).toHaveCount(0)

  // No current pick within 8 px: the nearest wins (1 px against 3 px).
  await page.mouse.click(await xOf(page, 50 + 3 * px), y)
  await expect.poll(selectedIds).toEqual([loose.id])

  // A plain click away from every pick clears it.
  await page.mouse.click(await xOf(page, 100), y)
  await expect(selected).toHaveCount(0)

  // 2 px against 6 px: event #2's P.
  await page.mouse.click(await xOf(page, 50 - 2 * px), y)
  await expect.poll(selectedIds).toEqual([theirs.id])
  expect(await sent(page, ...EDITS)).toEqual([])

  // With the pointer away, the keys act on the selected pick.
  await page.mouse.move(5, 5)
  const expected: EventCommand[] = []
  const press = async (key: string, command: EventCommand) => {
    await page.keyboard.press(key)
    expected.push(command)
    await expect.poll(() => sent(page, ...EDITS)).toEqual(expected)
  }
  await press("a", { type: "associate_pick", id: theirs.id })
  // The engine answered: it is the current event's now, and the current
  // event's P at that station was let go.
  await expect(marker(page, theirs.id)).toHaveAttribute("data-owner", "current")
  await expect(marker(page, own.id)).toHaveAttribute(
    "data-owner",
    "unassociated"
  )
  await expect(marker(page, theirs.id)).toHaveAttribute("data-selected", "true")
  await press("u", { type: "unassociate_pick", id: theirs.id })
  await expect(marker(page, theirs.id)).toHaveAttribute(
    "data-owner",
    "unassociated"
  )
  await press("Delete", { type: "delete_pick", id: theirs.id })
  await expect(page.locator(`[data-pick-id="${theirs.id}"]`)).toHaveCount(0)
  await expect(selected).toHaveCount(0)

  // X deletes too.
  await page.mouse.click(await xOf(page, loose.time), y)
  await expect.poll(selectedIds).toEqual([loose.id])
  await page.mouse.move(5, 5)
  await press("x", { type: "delete_pick", id: loose.id })
  await expect(page.locator(`[data-pick-id="${loose.id}"]`)).toHaveCount(0)

  // Nothing selected, nothing hovered: the keys send nothing.
  await page.keyboard.press("a")
  await page.keyboard.press("Delete")
  await settle(page)
  expect(await sent(page, ...EDITS)).toEqual(expected)
})

test("the pick menu: items and disabled states for each owner, set_phase, 切換到事件 #n and 刪除挑選", async ({
  page,
}) => {
  await openWorkspace(page)
  const own = pick(Z, "P", 30, { polarity: "up", weight: 2 })
  const theirs = pick(Z, "P", 60, { event_id: "e2" })
  const loose = pick(Z, "S", 90, { event_id: null })
  await pushEvent(
    page,
    eventView({
      picks: [own],
      other_picks: [theirs, loose],
      events: [
        eventItem("e1", 1),
        eventItem("e2", 2, { time: 60, n_picks: 1, n_stations: 1 }),
        eventItem("e3", 3),
      ],
    })
  )
  const y = await rowMidY(page, 1)
  const menu = page.locator("[data-pick-menu]")
  const open = async (time: number) => {
    await page.mouse.click((await xOf(page, time)) + 2, y, { button: "right" })
    await expect(menu).toBeVisible()
  }
  const close = async () => {
    await page.keyboard.press("Escape")
    await expect(menu).toHaveCount(0)
  }

  // The current event's pick: no owner line, nothing to add, no switch.
  await open(30)
  await expect(menu.locator("[data-pick-owner]")).toHaveCount(0)
  await expect(menu.locator("[data-menu]")).toHaveText([
    "震相P",
    "極性",
    "權重2",
    "加入目前事件A",
    "移出事件U",
    "刪除挑選",
  ])
  await expect(menu.locator("[data-menu=associate]")).toHaveAttribute(
    "data-disabled",
    ""
  )
  for (const item of ["phase", "polarity", "weight", "unassociate"]) {
    await expect(menu.locator(`[data-menu=${item}]`)).not.toHaveAttribute(
      "data-disabled"
    )
  }
  await expect(menu.locator("[data-menu=delete-pick]")).not.toHaveAttribute(
    "data-disabled"
  )
  await expect(menu.locator("[data-busy-reason]")).toHaveCount(0)
  await close()

  // Event #2's pick: add, remove and switch.
  await open(60)
  await expect(menu.locator("[data-pick-owner]")).toHaveText("事件 #2")
  await expect(menu.locator("[data-menu]")).toHaveText([
    "震相P",
    "極性",
    "權重0",
    "加入目前事件A",
    "移出事件U",
    "切換到事件 #2",
    "刪除挑選",
  ])
  for (const item of ["associate", "unassociate", "switch-event"]) {
    await expect(menu.locator(`[data-menu=${item}]`)).not.toHaveAttribute(
      "data-disabled"
    )
  }
  await close()

  // Unassociated: nothing to remove it from, no event to switch to.
  await open(90)
  await expect(menu.locator("[data-pick-owner]")).toHaveText("未關聯")
  await expect(menu.locator("[data-menu]")).toHaveText([
    "震相S",
    "極性",
    "權重0",
    "加入目前事件A",
    "移出事件U",
    "刪除挑選",
  ])
  await expect(menu.locator("[data-menu=unassociate]")).toHaveAttribute(
    "data-disabled",
    ""
  )
  await expect(menu.locator("[data-menu=associate]")).not.toHaveAttribute(
    "data-disabled"
  )
  await expect(menu.locator("[data-menu=switch-event]")).toHaveCount(0)

  // 相 ▸ P sends set_phase with the pick's id.
  await menu.locator("[data-menu=phase]").hover()
  const phases = page.locator("[role=menuitemradio][data-phase]")
  await expect(phases).toHaveText(["P", "✓S"])
  await page.locator("[role=menuitemradio][data-phase=P]").click()
  await expect(menu).toHaveCount(0)
  await expect
    .poll(() => sent(page, ...EDITS))
    .toEqual([{ type: "set_phase", id: loose.id, phase: "P" }])
  await expect(marker(page, loose.id)).toHaveAttribute("data-pick", "P")
  await expect(marker(page, loose.id).locator("[data-pick-label]")).toHaveText(
    "P?"
  )

  // 切換到事件 #2 makes event #2 current: its pick is drawn as the current
  // event's, and the old current event's as #1's.
  await open(60)
  await menu.locator("[data-menu=switch-event]").click()
  await expect(menu).toHaveCount(0)
  await expect
    .poll(() => sent(page, "select_event"))
    .toEqual([{ type: "select_event", id: "e2" }])
  await expect(marker(page, theirs.id)).toHaveAttribute("data-owner", "current")
  await expect(marker(page, theirs.id).locator("[data-pick-label]")).toHaveText(
    "P"
  )
  await expect(marker(page, own.id)).toHaveAttribute("data-owner", "other")
  await expect(marker(page, own.id)).toHaveAttribute("data-event-number", "1")
  await expect(marker(page, own.id).locator("[data-pick-label]")).toHaveText(
    "P·1"
  )
  await showEventList(page)
  await expect(eventRow(page, "e2")).toHaveAttribute("data-current", "true")

  // 刪除挑選.
  await open(90)
  await menu.locator("[data-menu=delete-pick]").click()
  await expect
    .poll(async () => (await sent(page, ...EDITS)).at(-1))
    .toEqual({ type: "delete_pick", id: loose.id })
  await expect(page.locator(`[data-pick-id="${loose.id}"]`)).toHaveCount(0)
  expect(await sent(page, ...EDITS)).toHaveLength(2)
})

test("挑選 ▸ 顯示 目前事件 hides other events' and unassociated picks, and is remembered across a reload", async ({
  page,
}) => {
  // The engine keeps the choice for every window (docs/STATE.md,
  // "Settings sections").
  await openWorkspace(page, ROWS, false)
  const own = pick(Z, "P", 30)
  const theirs = pick(Z, "P", 50, { event_id: "e2" })
  const loose = pick(Z, "S", 90, { event_id: null })
  const view = eventView({
    picks: [own],
    other_picks: [theirs, loose],
    events: [eventItem("e1", 1), eventItem("e2", 2)],
  })
  await pushEvent(page, view)
  await expect(page.locator("[data-pick]")).toHaveCount(9)

  const display = page.locator("[data-pick-display]")
  await expect(display).toHaveAttribute("data-pick-display", "all")
  await expect(display).toHaveText("挑選")
  await expect(display).toHaveAttribute(
    "title",
    "挑選：只顯示目前事件的，或全部"
  )
  await display.click()
  await expect(page.locator("[data-pick-display-menu]")).toContainText("顯示")
  await expect(page.locator("[data-pick-display-item]")).toHaveText([
    "目前事件",
    "✓全部",
  ])
  await page.locator("[data-pick-display-item=current]").click()
  await expect(display).toHaveAttribute("data-pick-display", "current")
  await expect(page.locator("[data-pick]")).toHaveCount(3)
  await expect(page.locator("[data-pick][data-owner=current]")).toHaveCount(3)
  // The arrivals are the current event's: they stay.
  await expect(page.locator("[data-arrival]")).toHaveCount(2)
  const stored = async () => (await storedSettings(page)).display.pick_display
  await expect.poll(stored).toBe("current")
  expect(await settingsSent(page, "display")).toEqual([
    { pick_display: "current" },
  ])

  // A reload starts a fresh mock engine. The app's store outlives the
  // window: the new page draws what the store holds.
  await page.reload()
  await page.waitForFunction(
    () => (window.__QN_ENGINE as MockEngine | undefined)?.["lastFrame"] != null,
    null,
    { timeout: 15_000 }
  )
  await expect(page.locator("[data-row='TW.NACB..BHZ']")).toBeVisible({
    timeout: 15_000,
  })
  await pushFrame(page, buildFrame({ t0: 0, t1: SPAN, rows: ROWS }))
  await expect(page.locator("[data-row]")).toHaveCount(ROWS.length)
  await pushEvent(page, view)
  await expect(display).toHaveAttribute("data-pick-display", "all")
  await storeSettings(page, {
    type: "set",
    section: "display",
    patch: { pick_display: "current" },
  })
  await expect(display).toHaveAttribute("data-pick-display", "current")
  await expect(page.locator("[data-pick][data-owner=current]")).toHaveCount(3)
  await expect(page.locator("[data-pick]")).toHaveCount(3)

  await display.click()
  await expect(page.locator("[data-pick-display-item]")).toHaveText([
    "✓目前事件",
    "全部",
  ])
  await page.locator("[data-pick-display-item=all]").click()
  await expect(page.locator("[data-pick]")).toHaveCount(9)
  await expect.poll(stored).toBe("all")
})

// ------------------------------------------------------------ event panel

test("事件清單: number, time, magnitude, depth, quality, picks and chips per event; the accent on the current row; a click selects", async ({
  page,
}) => {
  await openWorkspace(page)
  await pushEvent(
    page,
    eventView({
      revision: 3,
      dirty: true,
      origin: origin({ time: 28, depth_km: 14.4, quality: "B" }),
      // The engine marks its headline: ML before Mw.
      magnitudes: [
        {
          mag_type: "Mw",
          value: 4.41,
          uncertainty: 0.2,
          n_used: 4,
          preferred: false,
        },
        {
          mag_type: "ML",
          value: 4.62,
          uncertainty: 0.18,
          n_used: 6,
          preferred: true,
        },
      ],
      picks: [pick(Z, "P", 30), pick(N, "S", 38), pick(SSLB, "P", 33)],
      other_picks: [
        pick(Z, "P", 55, { event_id: "e2" }),
        pick(SSLB, "P", 57, { event_id: "e2" }),
        pick(KMNB, "P", 80, { event_id: "e3" }),
        pick(KMNB, "S", 99, { event_id: null }),
      ],
      events: [
        eventItem("e1", 1),
        eventItem("e2", 2, {
          time: 50,
          lat: 23.9,
          lon: 121.5,
          depth_km: 8.2,
          located: true,
          origin_stale: true,
          magnitude: { value: 3.14, type: "ML" },
          quality: "C",
          n_picks: 2,
          n_stations: 2,
          reference: "cwa-113",
          edited: true,
        }),
        eventItem("e3", 3, {
          time: 80,
          n_picks: 1,
          n_stations: 1,
          dirty: true,
          edited: true,
          auto_id: "qn-a",
        }),
      ],
    })
  )
  await showEventList(page)
  await expect.poll(() => eventRowIds(page)).toEqual(["e1", "e2", "e3"])
  const cells = (id: string) =>
    eventRow(page, id).evaluate((row) =>
      ["number", "time", "magnitude", "depth", "quality", "picks"].map(
        (name) =>
          row.querySelector(`[data-event-${name}]`)?.textContent ?? "<none>"
      )
    )
  expect(await cells("e1")).toEqual([
    "#1",
    "08:00:28",
    "ML 4.6",
    "14 km",
    "B",
    "3/2",
  ])
  expect(await cells("e2")).toEqual([
    "#2",
    "08:00:50",
    "ML 3.1",
    "8 km",
    "C",
    "2/2",
  ])
  expect(await cells("e3")).toEqual(["#3", "08:01:20", "—", "—", "—", "1/1"])
  // ML is the one shown, with its value in full on hover.
  await expect(
    eventRow(page, "e1").locator("[data-event-magnitude]")
  ).toHaveAttribute("title", "ML 4.62")
  await expect(
    eventRow(page, "e1").locator("[data-event-picks]")
  ).toHaveAttribute("title", "3 筆挑選 · 2 站")

  // Flags and chips.
  for (const [id, number, current, dirty] of [
    ["e1", "1", "true", "true"],
    ["e2", "2", "false", "false"],
    ["e3", "3", "false", "true"],
  ] as const) {
    await expect(eventRow(page, id)).toHaveAttribute("data-number", number)
    await expect(eventRow(page, id)).toHaveAttribute("data-current", current)
    await expect(eventRow(page, id)).toHaveAttribute("data-dirty", dirty)
  }
  expect(await chipsOf(page, "e1")).toEqual(["dirty"])
  expect(await chipsOf(page, "e2")).toEqual(["stale", "catalog"])
  expect(await chipsOf(page, "e3")).toEqual(["unlocated", "dirty", "auto"])
  await expect(eventRow(page, "e1").locator("[data-event-chip]")).toHaveText([
    "未儲存",
  ])
  await expect(eventRow(page, "e2").locator("[data-event-chip]")).toHaveText([
    "過期",
    "目錄",
  ])
  await expect(eventRow(page, "e3").locator("[data-event-chip]")).toHaveText([
    "未定位",
    "未儲存",
    "自動",
  ])
  // The dirty chip carries the accent dot.
  await expect(
    eventRow(page, "e1").locator("[data-event-chip=dirty] > span")
  ).toHaveCount(1)
  // The accent bar marks the current row only.
  await expect(
    page.locator("[data-event-list] [data-event-accent]")
  ).toHaveCount(1)
  await expect(eventRow(page, "e1").locator("[data-event-accent]")).toHaveCount(
    1
  )
  await expect(
    page.locator("[data-event-panel] [data-unassociated-count]")
  ).toHaveAttribute("data-unassociated-count", "1")

  // A click on the current row sends nothing; on another row, select_event.
  await eventRow(page, "e1").click()
  await settle(page)
  expect(await sent(page, "select_event")).toEqual([])
  await eventRow(page, "e2").click()
  await expect
    .poll(() => sent(page, "select_event"))
    .toEqual([{ type: "select_event", id: "e2" }])
  // Opening another event shows its 概覽 or 挑選: back to the list.
  await showEventList(page)
  await expect(eventRow(page, "e2")).toHaveAttribute("data-current", "true")
  await expect(eventRow(page, "e2").locator("[data-event-accent]")).toHaveCount(
    1
  )
  await expect(eventRow(page, "e1")).toHaveAttribute("data-current", "false")
  await expect(eventRow(page, "e1")).toHaveAttribute("data-dirty", "true")
  await expect(eventRow(page, "e1").locator("[data-event-accent]")).toHaveCount(
    0
  )
  // The 挑選 table follows the current event.
  await showPicks(page)
  await expect
    .poll(async () => (await pickRowIds(page)).sort())
    .toEqual([pick(Z, "P", 55).id, pick(SSLB, "P", 57).id].sort())
  await showEventList(page)
  await eventRow(page, "e2").click()
  await settle(page)
  expect(await sent(page, "select_event")).toHaveLength(1)
})

test("removing from 事件清單 keeps or deletes the picks, confirms a dirty event, and 清空工作區 confirms only when something is dirty", async ({
  page,
}) => {
  await openWorkspace(page)
  const p2 = pick(Z, "P", 50, { event_id: "e2" })
  const p3 = pick(SSLB, "P", 60, { event_id: "e3" })
  const p4 = pick(KMNB, "P", 70, { event_id: "e4" })
  await pushEvent(
    page,
    eventView({
      picks: [pick(Z, "P", 30)],
      other_picks: [p2, p3, p4],
      events: [
        eventItem("e1", 1),
        eventItem("e2", 2, {
          time: 50,
          n_picks: 1,
          n_stations: 1,
          dirty: true,
          edited: true,
        }),
        eventItem("e3", 3, { time: 60, n_picks: 1, n_stations: 1 }),
        eventItem("e4", 4, { time: 70, n_picks: 1, n_stations: 1 }),
      ],
    })
  )
  await showEventList(page)
  await expect(eventRows(page)).toHaveCount(4)
  // No unassociated picks: the tray (under 挑選) is hidden.
  const count = page.locator("[data-event-panel] [data-unassociated-count]")
  await expect(count).toHaveCount(0)
  const removes = () => sent(page, "remove_event")

  // ⋯ on a clean row: keep its picks, at once.
  const popup = await rowMenu(page, "e3")
  await expect(
    eventRow(page, "e3").locator("[data-event-row-menu]")
  ).toHaveAttribute("title", "事件選單")
  await expect(popup.locator("[data-menu]")).toHaveText([
    "移除事件（挑選改為未關聯）",
    "移除事件與挑選",
  ])
  await expect(popup.locator("[data-busy-reason]")).toHaveCount(0)
  await popup.locator("[data-menu=remove-keep]").click()
  await expect
    .poll(removes)
    .toEqual([{ type: "remove_event", id: "e3", keep_picks: true }])
  await expect(confirmModal(page)).toHaveCount(0)
  await expect.poll(() => eventRowIds(page)).toEqual(["e1", "e2", "e4"])
  await expect(count).toHaveAttribute("data-unassociated-count", "1")
  await expect(count).toHaveText("未關聯挑選 1 筆")
  await expect(marker(page, p3.id)).toHaveAttribute(
    "data-owner",
    "unassociated"
  )
  // The row menu does not select its row.
  expect(await sent(page, "select_event")).toEqual([])

  // A right-click on a row opens the same menu: delete the picks too.
  await eventRow(page, "e4").click({ button: "right" })
  const context = page.locator("[data-event-row-popup]")
  await expect(context).toBeVisible()
  await expect(context.locator("[data-menu]")).toHaveText([
    "移除事件（挑選改為未關聯）",
    "移除事件與挑選",
  ])
  await context.locator("[data-menu=remove-all]").click()
  await expect
    .poll(async () => (await removes()).at(-1))
    .toEqual({ type: "remove_event", id: "e4", keep_picks: false })
  await expect.poll(() => eventRowIds(page)).toEqual(["e1", "e2"])
  await expect(page.locator(`[data-pick-id="${p4.id}"]`)).toHaveCount(0)
  await expect(count).toHaveAttribute("data-unassociated-count", "1")

  // A dirty event asks first, naming it; 取消 keeps it.
  await (await rowMenu(page, "e2")).locator("[data-menu=remove-keep]").click()
  const confirm = confirmModal(page)
  await expect(confirm).toBeVisible()
  await expect(confirm.locator("[data-confirm-text]")).toHaveText(
    "事件 #2 有未儲存的變更。"
  )
  await expect(confirm.locator("[data-confirm]")).toHaveText([
    "取消",
    "捨棄",
    "儲存後繼續",
  ])
  await confirm.locator("[data-confirm=cancel]").click()
  await expect(confirm).toHaveCount(0)
  await settle(page)
  expect(await removes()).toHaveLength(2)
  expect(await eventRowIds(page)).toEqual(["e1", "e2"])

  // 捨棄 removes it without saving.
  await (await rowMenu(page, "e2")).locator("[data-menu=remove-all]").click()
  await expect(confirm).toBeVisible()
  await confirm.locator("[data-confirm=discard]").click()
  await expect(confirm).toHaveCount(0)
  await expect
    .poll(async () => (await removes()).at(-1))
    .toEqual({ type: "remove_event", id: "e2", keep_picks: false })
  await expect.poll(() => eventRowIds(page)).toEqual(["e1"])
  await expect(page.locator(`[data-pick-id="${p2.id}"]`)).toHaveCount(0)
  expect(await sent(page, "save_event")).toEqual([])

  // 清空工作區 with nothing dirty: at once. One blank event is left, so
  // 清單 goes away.
  const listTab = page.locator("[data-event-panel] [data-review-event-list]")
  await page.locator("[data-event-panel] [data-events-menu]").click()
  await expect(
    page.locator("[data-events-menu-popup] [data-menu=clear-workspace]")
  ).toHaveText("清空工作區")
  await page
    .locator("[data-events-menu-popup] [data-menu=clear-workspace]")
    .click()
  await expect
    .poll(() => sent(page, "clear_workspace"))
    .toEqual([{ type: "clear_workspace" }])
  await expect(confirm).toHaveCount(0)
  await expect(listTab).toHaveCount(0)
  await expect(page.locator("[data-pick]")).toHaveCount(0)
  await expect(count).toHaveCount(0)

  // With a dirty event: confirm; 取消 keeps everything, 捨棄 clears.
  await pushEvent(
    page,
    eventView({
      revision: 20,
      dirty: true,
      picks: [pick(Z, "P", 30)],
      other_picks: [pick(SSLB, "P", 60, { event_id: "e2" })],
      events: [
        eventItem("e1", 1),
        eventItem("e2", 2, { time: 60, n_picks: 1, n_stations: 1 }),
      ],
    })
  )
  await showEventList(page)
  await expect(eventRows(page)).toHaveCount(2)
  await clearWorkspace(page)
  await expect(confirm).toBeVisible()
  await expect(confirm.locator("[data-confirm-text]")).toHaveText(
    "事件 #1 有未儲存的變更。"
  )
  await confirm.locator("[data-confirm=cancel]").click()
  await expect(confirm).toHaveCount(0)
  await settle(page)
  expect(await sent(page, "clear_workspace")).toHaveLength(1)
  await expect(eventRows(page)).toHaveCount(2)
  await clearWorkspace(page)
  await confirm.locator("[data-confirm=discard]").click()
  await expect(confirm).toHaveCount(0)
  await expect.poll(() => sent(page, "clear_workspace")).toHaveLength(2)
  await expect(listTab).toHaveCount(0)
  expect(await sent(page, "save_event")).toEqual([])
})

test("未關聯挑選: the count, unfolding the table, a row selects and centres its pick, 加入目前事件 moves it into 挑選", async ({
  page,
}) => {
  await openWorkspace(page)
  const own = pick(Z, "P", 30)
  const theirs = pick(Z, "P", 50, { event_id: "e2" })
  const u1 = pick(KMNB, "P", 20, {
    event_id: null,
    source: "Automatic",
    method: "auto",
    probability: 0.66,
  })
  const u2 = pick(N, "P", 70, {
    event_id: null,
    source: "Automatic",
    method: "auto",
    probability: 0.42,
  })
  const u3 = pick(SSLB, "S", 90, {
    event_id: null,
    source: "Automatic",
    method: "auto",
  })
  await pushEvent(
    page,
    eventView({
      picks: [own],
      // Out of time order: the table sorts them.
      other_picks: [theirs, u3, u2, u1],
      events: [
        eventItem("e1", 1),
        eventItem("e2", 2, { time: 50, n_picks: 1, n_stations: 1 }),
      ],
    })
  )
  // The 挑選 table shows the current event's picks only.
  await showPicks(page)
  expect(await pickRowIds(page)).toEqual([own.id])

  // The unassociated picks fold out under 挑選, once: the event list (清單)
  // shown beside it has no tray of its own.
  await showEventList(page)
  const toggle = page.locator("[data-event-panel] [data-unassociated-toggle]")
  const table = page.locator("[data-event-panel] [data-unassociated-table]")
  await expect(toggle).toHaveText("未關聯挑選 3 筆")
  await expect(toggle.locator("[data-unassociated-count]")).toHaveAttribute(
    "data-unassociated-count",
    "3"
  )
  await expect(toggle).toHaveAttribute("aria-expanded", "false")
  await expect(table).toHaveCount(0)

  await toggle.click()
  await expect(toggle).toHaveAttribute("aria-expanded", "true")
  await expect(table).toBeVisible()
  await expect
    .poll(() => unassociatedRowIds(page))
    .toEqual([u1.id, u2.id, u3.id])
  const cells = (id: string) =>
    page
      .locator(`[data-unassociated-row="${id}"] td`)
      .evaluateAll((nodes) => nodes.map((node) => node.textContent ?? ""))
  expect(await cells(u1.id)).toEqual([
    "KMNBZ",
    "P",
    "08:00:20.000",
    "AI 挑選",
    "0.66",
    "",
  ])
  expect(await cells(u3.id)).toEqual([
    "SSLBZ",
    "S",
    "08:01:30.000",
    "AI 挑選",
    "—",
    "",
  ])
  await expect(
    page.locator(`[data-unassociated-row="${u2.id}"]`)
  ).toHaveAttribute("title", N)
  for (const id of [u1.id, u2.id, u3.id]) {
    const add = page.locator(`[data-associate="${id}"]`)
    await expect(add).toBeEnabled()
    await expect(add).toHaveAttribute("title", "加入目前事件")
  }

  // A row selects its pick and centres it in a window of the same span.
  await page.locator(`[data-unassociated-row="${u3.id}"]`).click()
  await expect
    .poll(() => shownWindow(page))
    .toEqual({ kind: "fixed", t0: 30, t1: 150 })
  await expect(marker(page, u3.id)).toHaveAttribute("data-selected", "true")
  await expect(
    page.locator(`[data-unassociated-row="${u3.id}"]`)
  ).toHaveAttribute("data-active", "true")
  await expect(
    page.locator(`[data-unassociated-row="${u1.id}"]`)
  ).toHaveAttribute("data-active", "false")
  await expect(
    page.locator("[data-row][data-selected='true']")
  ).toHaveAttribute("data-row", SSLB)
  const plot = await plotBox(page)
  await expect
    .poll(async () => {
      const box = await marker(page, u3.id).boundingBox()
      return Math.abs((box?.x ?? 0) - (plot.x + plot.width / 2))
    })
    .toBeLessThanOrEqual(2)
  expect(await sent(page, ...EDITS)).toEqual([])

  // 加入目前事件 sends associate_pick; the pick moves into 挑選.
  const before = await shownWindow(page)
  await page.locator(`[data-associate="${u1.id}"]`).click()
  await expect
    .poll(() => sent(page, ...EDITS))
    .toEqual([{ type: "associate_pick", id: u1.id }])
  await expect(toggle).toHaveText("未關聯挑選 2 筆")
  await expect.poll(() => unassociatedRowIds(page)).toEqual([u2.id, u3.id])
  // The button does not focus its row.
  expect(await shownWindow(page)).toEqual(before)
  await showPicks(page)
  await expect(
    page.locator(`[data-event-panel] [data-pick-row="${u1.id}"]`)
  ).toBeVisible()
  await expect
    .poll(async () => (await pickRowIds(page)).sort())
    .toEqual([own.id, u1.id].sort())

  // A 挑選 row is active when its pick is selected.
  await page.locator(`[data-pick-row="${own.id}"]`).click()
  await expect(page.locator(`[data-pick-row="${own.id}"]`)).toHaveAttribute(
    "data-active",
    "true"
  )
  await expect(page.locator(`[data-pick-row="${u1.id}"]`)).toHaveAttribute(
    "data-active",
    "false"
  )
  await expect(marker(page, own.id)).toHaveAttribute("data-selected", "true")

  // None left: the tray goes away.
  await pushEvent(
    page,
    eventView({
      revision: 30,
      picks: [own, u1],
      other_picks: [theirs],
      events: [
        eventItem("e1", 1),
        eventItem("e2", 2, { time: 50, n_picks: 1, n_stations: 1 }),
      ],
    })
  )
  await expect(toggle).toHaveCount(0)
  await expect(table).toHaveCount(0)
  await expect(page.locator(`[data-pick-row="${u1.id}"]`)).toBeVisible()
})

// PicksTabView unfolds the unassociated picks when the tray first appears
// over an empty 挑選. The tray first renders (as nothing) with the empty view
// before any pick arrives, so it takes that default when it first shows for
// the current event. Then only the user moves it: picks landing in 挑選 or
// leaving it do not (nothing reorganises itself). Another event starts over.
test("under 挑選 the unassociated picks start folded when the table has picks", async ({
  page,
}) => {
  await openWorkspace(page)
  const own = pick(Z, "P", 30)
  const loose = pick(KMNB, "P", 20, { event_id: null })
  await pushEvent(page, eventView({ picks: [own], other_picks: [loose] }))
  await showPicks(page)
  const toggle = page.locator("[data-event-panel] [data-unassociated-toggle]")
  const rows = page.locator("[data-event-panel] [data-pick-row]")
  await expect(toggle).toHaveText("未關聯挑選 1 筆")
  await expect(toggle).toHaveAttribute("aria-expanded", "false")

  // The user's unfold holds while the event changes.
  await toggle.click()
  await expect(toggle).toHaveAttribute("aria-expanded", "true")
  await pushEvent(
    page,
    eventView({
      revision: 2,
      picks: [own, pick(Z, "S", 40)],
      other_picks: [loose],
    })
  )
  await expect(rows).toHaveCount(2)
  await expect(toggle).toHaveAttribute("aria-expanded", "true")

  // Another current event starts from the default again: folded under its
  // picks. (`own` stays e1's.)
  const theirs = pick(SSLB, "P", 45, { event_id: "e2" })
  const view = (revision: number, current: string, picks: EventView["picks"]) =>
    eventView({
      revision,
      current_id: current,
      picks,
      other_picks: [own, theirs, loose].filter(
        (item) => item.event_id !== current
      ),
      events: [
        eventItem("e1", 1, { n_picks: 1 }),
        eventItem("e2", 2, { n_picks: 1 }),
      ].filter((item) => item.id !== current),
    })
  await pushEvent(page, view(3, "e2", [theirs]))
  await expect(rows).toHaveCount(1)
  await expect(toggle).toHaveAttribute("aria-expanded", "false")
  // It keeps its fold when 挑選 empties.
  await pushEvent(page, view(4, "e2", []))
  await expect(rows).toHaveCount(0)
  await expect(page.locator("[data-picks-empty]")).toBeVisible()
  await expect(toggle).toHaveAttribute("aria-expanded", "false")

  // An event whose 挑選 is empty when the tray appears starts unfolded, and
  // keeps that when its first pick lands.
  await pushEvent(page, view(5, "e3", []))
  await expect(rows).toHaveCount(0)
  await expect(toggle).toHaveAttribute("aria-expanded", "true")
  await pushEvent(page, view(6, "e3", [pick(SSLB, "S", 50)]))
  await expect(rows).toHaveCount(1)
  await expect(toggle).toHaveAttribute("aria-expanded", "true")
})

test("opening from 已儲存, +, and ⌘N send at once while the current event is dirty: nothing is discarded; a 目錄 row asks for its time window", async ({
  page,
}) => {
  await openWorkspace(page)
  const own = pick(Z, "P", 30)
  await pushEvent(page, eventView({ revision: 2, dirty: true, picks: [own] }))
  // The mock's event folder holds the saved event, so it answers open_event.
  await page.evaluate(
    ({ path, view }) => {
      ;(window.__QN_ENGINE as MockEngine).saved.set(path, view)
    },
    {
      path: SAVED_PATH,
      view: eventView({
        revision: 5,
        path: SAVED_PATH,
        picks: [pick(SSLB, "P", 40)],
        origin: origin({ time: 35 }),
      }),
    }
  )
  await pushLeftLists(page, { catalog: [QUAKE], saved: [SAVED], auto: [AUTO] })
  await expect(page.locator("[data-event-state=dirty]")).toBeVisible()
  await showLists(page)
  const opens = () =>
    sent(page, "load_catalog_event", "open_event", "new_event")
  const expected: EventCommand[] = []
  const noDialog = async () => {
    await expect(confirmModal(page)).toHaveCount(0)
    await expect(page.locator("[data-confirm]")).toHaveCount(0)
  }

  // 目錄: the manual window loads waveforms, so a catalogue earthquake opens
  // the 歷史 source's station picker on its time instead of becoming an
  // event. (With the 檔案 source showing, the click does nothing.) Loading
  // the file left the source on 歷史: it changes only when the user picks it.
  await expect(page.locator("[data-manual-source=history]")).toHaveAttribute(
    "aria-selected",
    "true"
  )
  await openSection(page, "catalog")
  await page.locator("[data-catalog=cwa-1]").click()
  await expect(page.locator("[data-history-stations-popover]")).toBeVisible()
  await page.keyboard.press("Escape")
  await expect(page.locator("[data-history-stations-popover]")).toHaveCount(0)
  expect(await opens()).toEqual([])

  // 已儲存: the mock answers with the saved event as a new current event.
  await openSection(page, "saved")
  await page.locator(`[data-saved='${SAVED_PATH}']`).click()
  expected.push({ type: "open_event", path: SAVED_PATH })
  await expect.poll(opens).toEqual(expected)
  await noDialog()
  await showEventList(page)
  await expect(eventRows(page)).toHaveCount(2)
  await expect(eventRow(page, "e1")).toHaveAttribute("data-dirty", "true")
  await expect(
    page.locator("[data-event-list] [data-event-row][data-current=true]")
  ).not.toHaveAttribute("data-event-row", "e1")

  // + and ⌘N add an empty event at once.
  await page.locator("[data-event-panel] [data-action=new-event]").click()
  expected.push({ type: "new_event" })
  await expect.poll(opens).toEqual(expected)
  await noDialog()
  await showEventList(page)
  await expect(eventRows(page)).toHaveCount(3)
  await page.keyboard.press("ControlOrMeta+n")
  expected.push({ type: "new_event" })
  await expect.poll(opens).toEqual(expected)
  await noDialog()
  // The blank event is replaced, not stacked.
  await showEventList(page)
  await expect(eventRows(page)).toHaveCount(3)
  await expect(eventRow(page, "e1")).toHaveAttribute("data-dirty", "true")
  expect(await sent(page, "save_event")).toEqual([])
})

// 自動 lists the auto monitor's events, and 目錄 adds a catalogue earthquake
// as an event, groups of the live window's 事件 column.
test("opening from 目錄 and 自動 sends at once while the current event is dirty", async ({
  page,
}) => {
  await openWave(page, { locale: "zh-TW", query: `&fixed&span=${SPAN}` })
  await pushEvent(
    page,
    eventView({ revision: 2, dirty: true, picks: [pick(Z, "P", 30)] })
  )
  await pushLeftLists(page, { catalog: [QUAKE], saved: [SAVED], auto: [AUTO] })
  const noDialog = async () => {
    await expect(confirmModal(page)).toHaveCount(0)
    await expect(page.locator("[data-confirm]")).toHaveCount(0)
  }

  await showEventGroup(page, "catalog")
  const quake = page.locator("[data-catalog=cwa-1]")
  await expect(quake).toHaveAttribute("data-loaded", "false")
  await quake.click()
  await expect
    .poll(() => sent(page, "load_catalog_event"))
    .toEqual([{ type: "load_catalog_event", id: "cwa-1" }])
  await noDialog()
  await pushEvent(
    page,
    eventView({
      revision: 3,
      current_id: "e2",
      reference: {
        catalog_id: "cwa-1",
        time: 40,
        lat: 23.9,
        lon: 121.6,
        depth_km: 12,
        magnitude: 4.1,
        mag_type: "ML",
        place: "花蓮縣近海",
      },
      events: [eventItem("e1", 1, { dirty: true }), eventItem("e2", 2)],
    })
  )
  await expect(page.locator("[data-catalog=cwa-1]")).toHaveAttribute(
    "data-loaded",
    "true"
  )

  await showEventGroup(page, "auto")
  await page.locator("[data-auto=qn-a]").click()
  await expect
    .poll(() => sent(page, "open_auto_event"))
    .toEqual([{ type: "open_auto_event", id: "qn-a" }])
  await noDialog()
  expect(await sent(page, "save_event")).toEqual([])
})

// The event panel's messages moved from the 挑選 section into one banner above
// the sub-tabs, so they show whichever sub-tab is open (3f67185).
test("the auto-pick result reads in the event panel, with the channels that had no data", async ({
  page,
}) => {
  await openWorkspace(page)
  const base: Partial<EventView> = {
    picks: [pick(Z, "P", 30), pick(SSLB, "P", 33)],
    other_picks: [
      pick(KMNB, "P", 60, { event_id: "e2" }),
      pick(N, "P", 70, { event_id: null }),
      pick(E, "S", 80, { event_id: null }),
      pick(SSLB, "S", 95, { event_id: null }),
    ],
    events: [
      eventItem("e1", 1),
      eventItem("e2", 2, { time: 60, n_picks: 1, n_stations: 1 }),
    ],
    associated: 2,
    rejected: 3,
  }
  await pushEvent(
    page,
    eventView({
      ...base,
      message: {
        key: "event.auto_result",
        args: { events: "2", associated: "9", unassociated: "3" },
      },
    })
  )
  const panel = page.locator("[data-event-panel]")
  const result = panel.locator("[data-event-message='event.auto_result']")
  await expect(result).toHaveText("2 個事件 · 9 筆已關聯 · 3 筆未關聯")
  await showEventList(page)
  await expect(result).toBeVisible()
  await expect(eventRows(page)).toHaveCount(2)
  await expect(
    page.locator("[data-event-panel] [data-unassociated-toggle]")
  ).toHaveText("未關聯挑選 3 筆")

  await pushEvent(
    page,
    eventView({
      ...base,
      revision: 2,
      message: {
        key: "event.auto_result_missing",
        args: {
          events: "2",
          associated: "9",
          unassociated: "3",
          channels: "TW.KMNB..BHN, TW.SSLB..BHE",
        },
      },
    })
  )
  await expect(
    panel.locator("[data-event-message='event.auto_result_missing']")
  ).toHaveText(
    "2 個事件 · 9 筆已關聯 · 3 筆未關聯；這些頻道沒有資料：TW.KMNB..BHN, TW.SSLB..BHE"
  )
  await expect(result).toHaveCount(0)
})

// ------------------------------------------------------- while a job runs

/** A picking job on a workspace of three events and two unassociated picks. */
function busyView(extra: Partial<EventView> = {}): EventView {
  return running("picking", 1, 8, {
    picks: [pick(Z, "P", 30, { polarity: "up", weight: 1 })],
    other_picks: [
      pick(Z, "P", 60, {
        event_id: "e2",
        source: "Automatic",
        method: "auto",
        probability: 0.87,
      }),
      pick(Z, "S", 90, { event_id: null }),
      pick(SSLB, "P", 40, { event_id: null }),
      pick(KMNB, "P", 75, { event_id: "e3" }),
    ],
    events: [
      eventItem("e1", 1),
      eventItem("e2", 2, { time: 60, n_picks: 1, n_stations: 1 }),
      eventItem("e3", 3, { time: 75, n_picks: 1, n_stations: 1 }),
    ],
    ...extra,
  })
}

test("while a job runs the wave pane refuses pick edits and says why: menu, tooltip, keys, drag", async ({
  page,
}) => {
  await openWorkspace(page)
  await pushEvent(page, busyView())
  const own = pick(Z, "P", 30).id
  const theirs = pick(Z, "P", 60).id
  await expect(page.locator(PLOT)).toHaveAttribute("data-locked", "true")
  const y = await rowMidY(page, 1)

  // Hovering any pick says why it cannot be edited.
  const tip = page.locator("[data-pick-tip]")
  await page.mouse.move((await xOf(page, 30)) + 2, y)
  await expect(marker(page, own)).toHaveAttribute("data-highlighted", "true")
  await expect(tip).toHaveAttribute("data-pick-tip", own)
  await expect(tip).toContainText(BUSY)
  await expect(tip.locator("[data-busy-reason]")).toHaveText(BUSY)
  await page.mouse.move((await xOf(page, 60)) + 2, y)
  await expect(tip).toHaveAttribute("data-pick-tip", theirs)
  await expect(tip).toHaveText(`事件 #2 · AI 挑選 · 機率 0.87${BUSY}`)

  // The pick keys on the hovered pick send nothing.
  await page.mouse.move((await xOf(page, 30)) + 2, y)
  const keys = ["a", "u", "Delete", "x", "c", "d", "n", "0", "1", "2", "3", "4"]
  for (const key of keys) {
    await page.keyboard.press(key)
  }
  await settle(page)
  expect(await sent(page, ...LOCKED)).toEqual([])

  // A pick can still be selected; the keys on it send nothing either.
  await page.mouse.click((await xOf(page, 60)) + 2, y)
  await expect(marker(page, theirs)).toHaveAttribute("data-selected", "true")
  await page.mouse.move(5, 5)
  for (const key of keys) {
    await page.keyboard.press(key)
  }
  await settle(page)
  expect(await sent(page, ...LOCKED)).toEqual([])

  // The pick menu: every item disabled, with the reason on top.
  const menu = page.locator("[data-pick-menu]")
  for (const [time, items] of [
    [
      30,
      [
        "phase",
        "polarity",
        "weight",
        "associate",
        "unassociate",
        "delete-pick",
      ],
    ],
    [
      60,
      [
        "phase",
        "polarity",
        "weight",
        "associate",
        "unassociate",
        "switch-event",
        "delete-pick",
      ],
    ],
    [
      90,
      [
        "phase",
        "polarity",
        "weight",
        "associate",
        "unassociate",
        "delete-pick",
      ],
    ],
  ] as const) {
    await page.mouse.click((await xOf(page, time)) + 2, y, { button: "right" })
    await expect(menu).toBeVisible()
    await expect(menu.locator("[data-busy-reason]")).toHaveText(BUSY)
    await expect(menu.locator("[data-menu]")).toHaveCount(items.length)
    for (const item of items) {
      await expect(menu.locator(`[data-menu=${item}]`)).toHaveAttribute(
        "data-disabled",
        ""
      )
    }
    await menu.locator("[data-menu=delete-pick]").click({ force: true })
    await page.keyboard.press("Escape")
    await expect(menu).toHaveCount(0)
  }
  await settle(page)
  expect(await sent(page, ...LOCKED)).toEqual([])

  // Dragging a pick moves nothing, and does not box zoom either.
  const shown = await shownWindow(page)
  const x = Math.round((await xOf(page, 30)) + 1)
  await page.mouse.move(x, y)
  await page.mouse.down()
  await page.mouse.move(x + 40, y, { steps: 8 })
  await page.mouse.up()
  await settle(page)
  expect(await sent(page, "move_pick")).toEqual([])
  expect(await sent(page, ...LOCKED)).toEqual([])
  expect(await shownWindow(page)).toEqual(shown)
})

test("while a job runs the event panel refuses switching, removing and pick edits with a reason, and leaves +, ⌘N, 清空工作區 and the 事件 tab rows enabled", async ({
  page,
}) => {
  await openWorkspace(page)
  await pushEvent(page, busyView())
  await pushLeftLists(page, {
    catalog: [QUAKE],
    saved: [SAVED],
    auto: [AUTO],
  })
  await showEventList(page)
  await expect(eventRows(page)).toHaveCount(3)

  // Rows: a click sends nothing, and the title says why.
  for (const id of ["e2", "e3"]) {
    await expect(eventRow(page, id)).toHaveAttribute("title", BUSY)
    // Not aria-disabled: that would disable its ⋯ button, which still opens.
    await expect(eventRow(page, id)).not.toHaveAttribute("aria-disabled")
  }
  await eventRow(page, "e2").click({ force: true })
  await settle(page)
  expect(await sent(page, "select_event")).toEqual([])
  await expect(eventRow(page, "e1")).toHaveAttribute("data-current", "true")

  // The row menu: its button says why, its items are disabled.
  const popup = await rowMenu(page, "e2")
  await expect(
    eventRow(page, "e2").locator("[data-event-row-menu]")
  ).toHaveAttribute("title", BUSY)
  await expect(popup.locator("[data-busy-reason]")).toHaveText(BUSY)
  for (const item of ["remove-keep", "remove-all"]) {
    await expect(popup.locator(`[data-menu=${item}]`)).toHaveAttribute(
      "data-disabled",
      ""
    )
  }
  await popup.locator("[data-menu=remove-all]").click({ force: true })
  await page.keyboard.press("Escape")
  await expect(popup).toHaveCount(0)
  // The same from a right-click.
  await eventRow(page, "e3").click({ button: "right", force: true })
  const context = page.locator("[data-event-row-popup]")
  await expect(context).toBeVisible()
  await expect(context.locator("[data-busy-reason]")).toHaveText(BUSY)
  await expect(context.locator("[data-menu=remove-keep]")).toHaveAttribute(
    "data-disabled",
    ""
  )
  await expect(context.locator("[data-menu=remove-all]")).toHaveAttribute(
    "data-disabled",
    ""
  )
  await context.locator("[data-menu=remove-keep]").click({ force: true })
  await page.keyboard.press("Escape")
  await expect(context).toHaveCount(0)
  await settle(page)
  expect(await sent(page, "remove_event")).toEqual([])
  await expect(confirmModal(page)).toHaveCount(0)

  // 加入目前事件 in the unassociated table.
  await page.locator("[data-event-panel] [data-unassociated-toggle]").click()
  const adds = page.locator("[data-event-panel] [data-associate]")
  await expect(adds).toHaveCount(2)
  for (const add of await adds.all()) {
    await expect(add).toBeDisabled()
    await expect(add).toHaveAttribute("title", BUSY)
  }

  // The 挑選 table's edit buttons.
  await showPicks(page)
  const row = page.locator(`[data-pick-row="${pick(Z, "P", 30).id}"]`)
  for (const button of [
    "[data-polarity]",
    "[data-weight]",
    "[data-pick-delete]",
  ]) {
    await expect(row.locator(button)).toBeDisabled()
    await expect(row.locator(button)).toHaveAttribute("title", BUSY)
  }
  await settle(page)
  expect(await sent(page, ...LOCKED)).toEqual([])

  // The engine (and the mock) refuse them anyway: nothing changes.
  await page.evaluate(async () => {
    const engine = window.__QN_ENGINE as MockEngine
    await engine.event({ type: "select_event", id: "e2" })
    await engine.event({ type: "remove_event", id: "e3", keep_picks: true })
  })
  await settle(page)
  await showEventList(page)
  await expect(eventRow(page, "e1")).toHaveAttribute("data-current", "true")
  await expect(eventRows(page)).toHaveCount(3)

  // These stay enabled: opening cancels the job. (自動 is the live window's;
  // here a 目錄 row opens the history picker on its time.)
  await showLists(page)
  await openSection(page, "catalog")
  await openSection(page, "saved")
  const quake = page.locator("[data-catalog=cwa-1]")
  await expect(quake).toBeEnabled()
  await expect(quake).not.toHaveAttribute("title", BUSY)
  // The file load left the source on 歷史.
  await expect(page.locator("[data-manual-source=history]")).toHaveAttribute(
    "aria-selected",
    "true"
  )
  await quake.click()
  await expect(page.locator("[data-history-stations-popover]")).toBeVisible()
  await page.keyboard.press("Escape")
  await expect(page.locator("[data-history-stations-popover]")).toHaveCount(0)
  const saved = page.locator(`[data-saved='${SAVED_PATH}']`)
  await expect(saved).toBeEnabled()
  await expect(saved).not.toHaveAttribute("title", BUSY)
  await saved.click()
  await expect
    .poll(() => sent(page, "load_catalog_event", "open_event"))
    .toEqual([{ type: "open_event", path: SAVED_PATH }])

  const newEvent = page.locator("[data-event-panel] [data-action=new-event]")
  await pushEvent(page, busyView({ revision: 40 }))
  await showEventList(page)
  await expect(newEvent).toBeEnabled()
  await expect(newEvent).toHaveAttribute("title", /^新事件/)
  await page.locator("[data-event-panel] [data-events-menu]").click()
  const clear = page.locator(
    "[data-events-menu-popup] [data-menu=clear-workspace]"
  )
  await expect(clear).not.toHaveAttribute("data-disabled")
  await clear.click()
  await expect
    .poll(() => sent(page, "clear_workspace"))
    .toEqual([{ type: "clear_workspace" }])
  await expect(confirmModal(page)).toHaveCount(0)

  await pushEvent(page, busyView({ revision: 41 }))
  await expect(page.locator(PLOT)).toHaveAttribute("data-locked", "true")
  await showEventList(page)
  await newEvent.click()
  await expect.poll(() => sent(page, "new_event")).toHaveLength(1)
  await pushEvent(page, busyView({ revision: 42 }))
  await expect(page.locator(PLOT)).toHaveAttribute("data-locked", "true")
  await page.keyboard.press("ControlOrMeta+n")
  await expect.poll(() => sent(page, "new_event")).toHaveLength(2)
  await expect(confirmModal(page)).toHaveCount(0)
})

// ------------------------------------------------------------ screenshots

/** Columns of a synthetic seismogram: noise, then a P and an S coda per event. */
function quakeColumns(
  seed: number,
  arrivals: { p: number; s: number | null; amp: number }[],
  cols = 400
): number[] {
  let state = seed
  const random = () => {
    state = (state * 1_664_525 + 1_013_904_223) % 4_294_967_296
    return state / 4_294_967_296
  }
  const out: number[] = []
  for (let col = 0; col < cols; col += 1) {
    const t = ((col + 0.5) / cols) * SPAN
    let envelope = 2.2
    for (const item of arrivals) {
      if (t >= item.p) {
        envelope += item.amp * 0.45 * Math.exp(-(t - item.p) / 3.5)
      }
      if (item.s !== null && t >= item.s) {
        envelope += item.amp * Math.exp(-(t - item.s) / 8)
      }
    }
    const half = Math.min(46, envelope * (0.5 + 0.5 * random()))
    const mid = 50 + (random() - 0.5) * Math.min(6, envelope * 0.2)
    out.push(mid - half, mid + half)
  }
  return out
}

test("a busy workspace on the waves and in the event panel (screenshots with QN_WORKSPACE_SHOTS)", async ({
  page,
}) => {
  const YULB = "TW.YULB..BHZ"
  const TPUB = "TW.TPUB..BHZ"
  const rows: FrameRow[] = [
    {
      label: Z,
      samples: quakeColumns(11, [
        { p: 20.4, s: 28.9, amp: 34 },
        { p: 56.2, s: 64.5, amp: 18 },
        { p: 92.3, s: null, amp: 10 },
      ]),
      arrivals: [
        { phase: "P", time: 20.6 },
        { phase: "S", time: 29.3 },
      ],
    },
    {
      label: N,
      samples: quakeColumns(23, [
        { p: 20.4, s: 28.9, amp: 26 },
        { p: 56.2, s: 64.5, amp: 15 },
        { p: 92.3, s: null, amp: 7 },
      ]),
    },
    {
      label: E,
      samples: quakeColumns(37, [
        { p: 20.4, s: 28.9, amp: 28 },
        { p: 56.2, s: 64.5, amp: 16 },
        { p: 92.3, s: null, amp: 8 },
      ]),
    },
    {
      label: SSLB,
      samples: quakeColumns(41, [
        { p: 22.6, s: 32.1, amp: 30 },
        { p: 58.0, s: 67.8, amp: 14 },
        { p: 94.1, s: null, amp: 9 },
      ]),
      arrivals: [
        { phase: "P", time: 22.4 },
        { phase: "S", time: 32.5 },
      ],
    },
    {
      label: YULB,
      samples: quakeColumns(53, [
        { p: 24.0, s: 34.6, amp: 24 },
        { p: 59.4, s: 70.2, amp: 12 },
      ]),
      arrivals: [{ phase: "P", time: 24.3 }],
    },
    {
      label: TPUB,
      samples: quakeColumns(67, [
        { p: 25.8, s: 37.0, amp: 22 },
        { p: 96.5, s: null, amp: 8 },
      ]),
      arrivals: [
        { phase: "P", time: 25.6 },
        { phase: "S", time: 37.4 },
      ],
    },
  ]
  await openWorkspace(page, rows)
  await pushStations(page, stationList())
  const auto = (probability: number) => ({
    source: "Automatic",
    method: "auto",
    probability,
  })
  const second = (nslc: string, phase: "P" | "S", time: number, p: number) =>
    pick(nslc, phase, time, { event_id: "e2", ...auto(p) })
  const third = (nslc: string, time: number, p: number) =>
    pick(nslc, "P", time, { event_id: "e3", ...auto(p) })
  const theirs = second(Z, "P", 56.2, 0.91)
  await pushEvent(
    page,
    eventView({
      revision: 12,
      dirty: true,
      prerequisites: { locate: null, autopick: null, magnitudes: null },
      origin: origin({ time: 14.1, depth_km: 12.3, quality: "B" }),
      magnitudes: [
        { mag_type: "ML", value: 4.62, uncertainty: 0.2, n_used: 6 },
      ],
      picks: [
        pick(Z, "P", 20.4, { polarity: "up", weight: 0 }),
        pick(N, "S", 28.9, { weight: 1 }),
        pick(SSLB, "P", 22.6, { polarity: "down" }),
        pick(SSLB, "S", 32.1, { weight: 1 }),
        pick(YULB, "P", 24.0, { ...auto(0.94) }),
        pick(TPUB, "P", 25.8, { ...auto(0.88) }),
        pick(TPUB, "S", 37.0, { weight: 2 }),
      ],
      other_picks: [
        theirs,
        second(E, "S", 64.5, 0.78),
        second(SSLB, "P", 58.0, 0.86),
        second(YULB, "P", 59.4, 0.72),
        third(Z, 92.3, 0.64),
        third(SSLB, 94.1, 0.58),
        third(TPUB, 96.5, 0.61),
        pick(Z, "P", 76.0, {
          event_id: null,
          source: "Automatic",
          method: "auto",
        }),
        pick(SSLB, "S", 44.5, { event_id: null, ...auto(0.38) }),
        pick(YULB, "P", 104.2, {
          event_id: null,
          source: "Automatic",
          method: "auto",
        }),
      ],
      events: [
        eventItem("e1", 1),
        eventItem("e2", 2, {
          time: 50.1,
          lat: 23.95,
          lon: 121.62,
          depth_km: 8.6,
          located: true,
          magnitude: { value: 3.4, type: "ML" },
          quality: "C",
          n_picks: 4,
          n_stations: 3,
          reference: "cwa-2026111003",
          edited: true,
        }),
        eventItem("e3", 3, {
          time: 88.0,
          lat: 23.4,
          lon: 121.3,
          depth_km: 5.2,
          located: true,
          origin_stale: true,
          magnitude: { value: 2.1, type: "ML" },
          quality: "D",
          n_picks: 3,
          n_stations: 3,
          auto_id: "qn-20261110-0347",
          edited: true,
        }),
        eventItem("e4", 4),
      ],
      message: {
        key: "event.auto_result",
        args: { events: "2", associated: "7", unassociated: "3" },
      },
    })
  )
  await expect(page.locator("[data-pick][data-owner=current]")).toHaveCount(11)
  await expect(page.locator("[data-pick][data-owner=other]")).toHaveCount(13)
  await expect(
    page.locator("[data-pick][data-owner=unassociated]")
  ).toHaveCount(5)
  await showEventList(page)
  await expect(eventRows(page)).toHaveCount(4)
  await page.mouse.move(640, 5)
  await shot(page, "wave-rows.png")

  await page.locator("[data-event-panel] [data-unassociated-toggle]").click()
  await expect(page.locator("[data-unassociated-row]")).toHaveCount(3)
  await expect(
    eventRow(page, "e1").locator("[data-event-chip=dirty]")
  ).toBeVisible()
  await shot(page, "event-panel.png")

  await page.mouse.click((await xOf(page, 56.2)) + 2, await rowMidY(page, 0), {
    button: "right",
  })
  const menu = page.locator("[data-pick-menu]")
  await expect(menu).toBeVisible()
  await expect(menu.locator("[data-pick-owner]")).toHaveText("事件 #2")
  await expect(menu.locator("[data-menu=switch-event]")).toHaveText(
    "切換到事件 #2"
  )
  await shot(page, "pick-menu.png")
  await page.keyboard.press("Escape")
  await expect(menu).toHaveCount(0)
  expect(await sent(page, ...LOCKED)).toEqual([])
})
