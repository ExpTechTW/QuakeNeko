import { expect, test, type Page } from "@playwright/test"

import type { EventCommand } from "../src/engine/client.ts"
import {
  BHZ,
  buildFrame,
  closeToolbarMenu,
  eventItem,
  eventView,
  fixedWindow,
  openWave,
  origin,
  pick,
  pickId,
  PLOT,
  plotBox,
  pushEvent,
  pushFrame,
  rowMidY,
  selectedRows,
  sent,
  shownWindow,
  timeAt,
  toolbarControl,
  xAt,
  type FrameRow,
} from "./helpers-wave.ts"
import { storedSettings } from "./helpers-prefs.ts"

// docs/DESIGN.md, "Wave pane" and "Workspace": one-shot P/S, the pick keys on
// the hovered or selected pick, selecting and dragging a pick, how the
// workspace's picks (current event, other events, unassociated) and the
// current event's arrivals are drawn, and the pick menu. Picks are edited in
// the manual window (79ac7c9), so most tests open it.

const SPAN = 120
const WINDOW = { t0: 0, t1: SPAN }
const NACB = { net: "TW", sta: "NACB", loc: "", cha: "BHZ" }

/** What an engine frame may still carry per row: picks without ids. */
const FRAME_PICKS = [
  { phase: "P", time: 30, polarity: "up", weight: 2 },
  { phase: "S", time: 60, polarity: "unknown", weight: 0 },
]

/**
 * Three components of NACB, then SSLB with arrivals. The NACB rows carry
 * frame picks: the page ignores them and draws markers from the event view.
 */
function stationRows(): FrameRow[] {
  return [
    { label: "TW.KMNB..BHZ" },
    {
      label: "TW.NACB..BHZ",
      picks: FRAME_PICKS,
      arrivals: [{ phase: "P", time: 30.5 }],
    },
    { label: "TW.NACB..BHN", picks: FRAME_PICKS },
    { label: "TW.NACB..BHE", picks: FRAME_PICKS },
    {
      label: "TW.SSLB..BHZ",
      arrivals: [
        { phase: "P", time: 40 },
        { phase: "S", time: 75 },
      ],
    },
  ]
}

/** The pick edits the keys and the pick menu send. */
const EDITS: EventCommand["type"][] = [
  "move_pick",
  "set_phase",
  "set_polarity",
  "set_weight",
  "delete_pick",
  "associate_pick",
  "unassociate_pick",
]

/**
 * The fixed 0–120 s window with `rows`. Picks are edited in the manual
 * window only; `manual = false` opens the live window, which draws them too.
 */
async function openPicks(
  page: Page,
  rows: (string | FrameRow)[],
  locale = "en",
  manual = true
) {
  await openWave(page, {
    locale,
    query: `&fixed&span=${SPAN}`,
    manual: manual ? WINDOW : undefined,
  })
  await pushFrame(page, buildFrame({ t0: 0, t1: SPAN, rows }))
  await expect
    .poll(async () => shownWindow(page))
    .toEqual({ kind: "fixed", ...WINDOW })
  await expect(page.locator("[data-row]")).toHaveCount(rows.length)
}

async function lastSent(page: Page, type: EventCommand["type"]) {
  const all = await sent(page, type)
  return all.at(-1)
}

/** The marker of pick `id` on its `nth` row (top to bottom). */
function marker(page: Page, id: string, nth = 0) {
  return page.locator(`[data-pick-id="${id}"]`).nth(nth)
}

/** Each pick mark with the row it sits in, top to bottom. */
async function marks(page: Page) {
  const rows = await page
    .locator("[data-row]")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getBoundingClientRect().top)
    )
  const picks = await page.locator("[data-pick]").evaluateAll((nodes) =>
    nodes.map((node) => ({
      phase: node.getAttribute("data-pick"),
      ink: node.getAttribute("data-ink"),
      owner: node.getAttribute("data-owner"),
      highlighted: node.getAttribute("data-highlighted"),
      top: node.getBoundingClientRect().top,
      left: node.getBoundingClientRect().left,
      label: node.querySelector("[data-pick-label]")?.textContent ?? "",
    }))
  )
  return picks
    .map((item) => ({
      ...item,
      row: rows.findIndex((top) => Math.abs(top - item.top) < 2),
    }))
    .sort(
      (a, b) =>
        a.row - b.row ||
        a.left - b.left ||
        (a.phase ?? "").localeCompare(b.phase ?? "")
    )
}

/** The dark theme's --phase-p (blue) and --phase-s (purple). */
const P_INK = "rgb(56, 189, 248)"
const S_INK = "rgb(192, 132, 252)"
/** The dark theme's --phase-p-pred (teal) and --phase-s-pred (pink). */
const PRED_P_INK = "rgb(45, 212, 191)"
const PRED_S_INK = "rgb(244, 114, 182)"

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

test("P and S arm one placement; the next click places it, Esc disarms", async ({
  page,
}) => {
  await openPicks(page, BHZ)
  const plot = await plotBox(page)
  const p = page.locator("[data-pick-tool=P]")
  const s = page.locator("[data-pick-tool=S]")
  await expect(p).toHaveAttribute(
    "title",
    "The next click on a row places this phase (Esc cancels) (P)"
  )
  await expect(p).toHaveCSS("color", P_INK)
  await expect(s).toHaveCSS("color", S_INK)
  await expect(p).toHaveAttribute("aria-pressed", "false")

  await p.click()
  await expect(p).toHaveAttribute("aria-pressed", "true")
  const x = Math.round(xAt(plot, WINDOW, 40))
  const y = await rowMidY(page, 3)
  await page.mouse.move(x, y)
  await expect(page.locator(PLOT)).toHaveAttribute("data-pointer", "armed")
  await expect(page.locator(PLOT)).toHaveCSS("cursor", "crosshair")
  const letter = page.locator("[data-armed-cursor=P]")
  await expect(letter).toHaveText("P")
  const near = await letter.boundingBox()
  expect(Math.abs((near?.x ?? 0) - (x + 8))).toBeLessThanOrEqual(2)

  await page.mouse.click(x, y)
  await expect.poll(() => sent(page, "place_pick")).toHaveLength(1)
  const placed = await lastSent(page, "place_pick")
  if (placed?.type !== "place_pick") {
    throw new Error("no place_pick")
  }
  expect(placed.nslc).toEqual({ net: "TW", sta: "TPUB", loc: "", cha: "BHZ" })
  expect(placed.phase).toBe("P")
  expect(Math.abs(placed.time - timeAt(plot, WINDOW, x))).toBeLessThanOrEqual(
    SPAN / plot.width
  )
  // One shot: the tool is off again, and the click did not select the row.
  await expect(p).toHaveAttribute("aria-pressed", "false")
  await expect(page.locator(PLOT)).not.toHaveAttribute("data-pointer", "armed")
  await expect(letter).toHaveCount(0)
  expect(await selectedRows(page)).toEqual([])
  await page.mouse.click(x, y)
  await expect.poll(() => selectedRows(page)).toEqual(["TW.TPUB..BHZ"])
  expect(await sent(page, "place_pick")).toHaveLength(1)

  // Esc disarms first and leaves the selection; the next Esc clears it.
  await s.click()
  await expect(s).toHaveAttribute("aria-pressed", "true")
  await page.keyboard.press("Escape")
  await expect(s).toHaveAttribute("aria-pressed", "false")
  expect(await selectedRows(page)).toEqual(["TW.TPUB..BHZ"])
  await page.keyboard.press("Escape")
  expect(await selectedRows(page)).toEqual([])

  await p.click()
  await s.click()
  await expect(s).toHaveAttribute("aria-pressed", "true")
  await expect(p).toHaveAttribute("aria-pressed", "false")
  await page.mouse.move(x, y)
  await expect(page.locator("[data-armed-cursor=S]")).toHaveText("S")
  await s.click()
  await expect(s).toHaveAttribute("aria-pressed", "false")
  expect(await sent(page, "place_pick")).toHaveLength(1)
  expect(await shownWindow(page)).toEqual({ kind: "fixed", ...WINDOW })
})

// Picks are edited in the manual window only (79ac7c9 splits the live and
// manual windows), so there is no live window to freeze any more.
test("P and S keys place at the pointer; the window stays put", async ({
  page,
}) => {
  await openPicks(page, BHZ)
  const plot = await plotBox(page)
  const x = Math.round(plot.x + plot.width * 0.7)
  await page.mouse.move(x, await rowMidY(page, 1))
  await page.keyboard.press("p")
  await expect.poll(() => sent(page, "place_pick")).toHaveLength(1)
  const frozen = await fixedWindow(page)
  expect(frozen).toEqual({ kind: "fixed", ...WINDOW })
  const first = await lastSent(page, "place_pick")
  if (first?.type !== "place_pick") {
    throw new Error("no place_pick")
  }
  expect(first.nslc).toEqual(NACB)
  expect(first.phase).toBe("P")
  expect(Math.abs(first.time - timeAt(plot, frozen, x))).toBeLessThan(3)

  const x2 = Math.round(plot.x + plot.width * 0.4)
  await page.mouse.move(x2, await rowMidY(page, 2))
  await page.keyboard.press("s")
  await expect.poll(() => sent(page, "place_pick")).toHaveLength(2)
  const second = await lastSent(page, "place_pick")
  if (second?.type !== "place_pick") {
    throw new Error("no place_pick")
  }
  expect(second.nslc).toEqual({ net: "TW", sta: "SSLB", loc: "", cha: "BHZ" })
  expect(second.phase).toBe("S")
  expect(Math.abs(second.time - timeAt(plot, frozen, x2))).toBeLessThanOrEqual(
    SPAN / plot.width
  )
  // Placing on a fixed window leaves it alone.
  expect(await fixedWindow(page)).toEqual(frozen)

  // Without a pointer on the rows the keys place nothing.
  await page.mouse.move(5, 5)
  await page.keyboard.press("p")
  await page.keyboard.press("s")
  await page.waitForTimeout(200)
  expect(await sent(page, "place_pick")).toHaveLength(2)
})

test("the pick within 8 px is hovered, and C D N, 0–4, U A, X Delete act on it", async ({
  page,
}) => {
  await openPicks(page, BHZ)
  await pushEvent(
    page,
    eventView({
      picks: [
        pick("TW.NACB..BHZ", "P", 30, { polarity: "up", weight: 2 }),
        pick("TW.NACB..BHZ", "S", 60),
      ],
    })
  )
  const P = pickId("TW.NACB..BHZ", "P", 30)
  const S = pickId("TW.NACB..BHZ", "S", 60)
  const plot = await plotBox(page)
  const y = await rowMidY(page, 1)
  const px = xAt(plot, WINDOW, 30)
  const hovered = page.locator("[data-pick][data-highlighted='true']")
  await expect(page.locator("[data-pick]")).toHaveCount(2)

  // 11 px off and nothing selected: no pick to act on, the keys send nothing.
  await page.mouse.move(px + 11, y)
  await expect(page.locator(PLOT)).toHaveAttribute("data-pointer", "idle")
  await expect(hovered).toHaveCount(0)
  for (const key of ["c", "2", "u", "a", "x"]) {
    await page.keyboard.press(key)
  }
  await page.waitForTimeout(150)
  expect(await sent(page, ...EDITS)).toEqual([])

  await page.mouse.move(px + 6, y)
  await expect(hovered).toHaveCount(1)
  await expect(hovered).toHaveAttribute("data-pick", "P")
  await expect(hovered).toHaveAttribute("data-pick-id", P)
  // Hovering is not selecting.
  await expect(hovered).toHaveAttribute("data-selected", "false")
  await expect(page.locator(PLOT)).toHaveAttribute("data-pointer", "pick")
  await expect(page.locator(PLOT)).toHaveCSS("cursor", "ew-resize")
  const line = hovered.locator("[data-pick-line]")
  expect((await line.boundingBox())?.width).toBeCloseTo(3, 0)

  const expected: EventCommand[] = []
  const press = async (key: string, command: EventCommand) => {
    await page.keyboard.press(key)
    expected.push(command)
    await expect.poll(() => sent(page, ...EDITS)).toEqual(expected)
  }
  await press("c", { type: "set_polarity", id: P, polarity: "Up" })
  await press("d", { type: "set_polarity", id: P, polarity: "Down" })
  // The engine answered: the marker shows the new polarity.
  await expect(hovered.locator("[data-pick-label]")).toHaveText("P▼2")
  await press("n", { type: "set_polarity", id: P, polarity: "Unknown" })
  for (const weight of [0, 1, 2, 3, 4]) {
    await press(String(weight), { type: "set_weight", id: P, weight })
  }
  await expect(hovered.locator("[data-pick-label]")).toHaveText("P4")
  // U takes the pick out of the event, A brings it back.
  await press("u", { type: "unassociate_pick", id: P })
  await expect(hovered).toHaveAttribute("data-owner", "unassociated")
  await expect(hovered.locator("[data-pick-label]")).toHaveText("P?")
  await press("a", { type: "associate_pick", id: P })
  await expect(hovered).toHaveAttribute("data-owner", "current")
  await page.keyboard.press("5")
  await page.waitForTimeout(150)
  expect(await sent(page, "set_weight")).toHaveLength(5)
  await press("x", { type: "delete_pick", id: P })
  await expect(marker(page, P)).toHaveCount(0)
  await expect(page.locator("[data-pick]")).toHaveCount(1)

  const sx = xAt(plot, WINDOW, 60) - 5
  await page.mouse.move(sx, y)
  await expect(hovered).toHaveAttribute("data-pick", "S")
  await press("d", { type: "set_polarity", id: S, polarity: "Down" })
  await page.mouse.move(5, 5)
  await expect(hovered).toHaveCount(0)
  await page.keyboard.press("x")
  await page.waitForTimeout(150)
  expect(await sent(page, "delete_pick")).toHaveLength(1)
  await page.mouse.move(sx, y)
  await expect(hovered).toHaveAttribute("data-pick", "S")
  await press("Delete", { type: "delete_pick", id: S })
  await expect(page.locator("[data-pick]")).toHaveCount(0)
})

test("dragging a pick moves it; a click selects it, and the keys act on the selected pick", async ({
  page,
}) => {
  await openPicks(page, BHZ)
  await pushEvent(
    page,
    eventView({
      picks: [pick("TW.NACB..BHZ", "P", 30), pick("TW.NACB..BHZ", "S", 60)],
    })
  )
  const P = pickId("TW.NACB..BHZ", "P", 30)
  const S = pickId("TW.NACB..BHZ", "S", 60)
  const plot = await plotBox(page)
  const y = await rowMidY(page, 1)
  const px = Math.round(xAt(plot, WINDOW, 30))
  const mark = page.locator("[data-pick=P]")
  await page.mouse.move(px, y)
  await expect(page.locator(PLOT)).toHaveCSS("cursor", "ew-resize")
  await page.mouse.down()
  await page.mouse.move(px + 40, y, { steps: 8 })
  await expect
    .poll(async () => (await mark.boundingBox())?.x ?? 0)
    .toBeGreaterThan(px + 35)
  await expect(page.locator("[data-box]")).toHaveCount(0)
  await page.mouse.up()
  await expect.poll(() => sent(page, "move_pick")).toHaveLength(1)
  const moved = await lastSent(page, "move_pick")
  if (moved?.type !== "move_pick") {
    throw new Error("no move_pick")
  }
  expect(moved).toEqual({ type: "move_pick", id: P, time: moved.time })
  expect(
    Math.abs(moved.time - timeAt(plot, WINDOW, px + 40))
  ).toBeLessThanOrEqual(SPAN / plot.width)
  expect(await shownWindow(page)).toEqual({ kind: "fixed", ...WINDOW })
  // A drag keeps the pick selected and leaves the row selection alone.
  expect(await selectedRows(page)).toEqual([])
  await expect(mark).toHaveAttribute("data-selected", "true")
  // The engine moved it: the mark stays where it was dropped.
  await page.waitForTimeout(150)
  expect((await mark.boundingBox())?.x ?? 0).toBeGreaterThan(px + 35)
  await expect(mark).toHaveAttribute("data-pick-id", P)

  // Esc clears the selected pick.
  await page.keyboard.press("Escape")
  await expect(mark).toHaveAttribute("data-selected", "false")

  // A press without a move selects the pick and its row.
  const dropped = Math.round(xAt(plot, WINDOW, moved.time))
  await page.mouse.click(dropped, y)
  expect(await selectedRows(page)).toEqual(["TW.NACB..BHZ"])
  await expect(mark).toHaveAttribute("data-selected", "true")
  await expect(page.locator("[data-pick][data-selected='true']")).toHaveCount(1)
  expect(await sent(page, "move_pick")).toHaveLength(1)

  // With the pointer away the keys act on the selected pick; a hovered pick
  // comes first.
  await page.mouse.move(5, 5)
  await page.keyboard.press("c")
  await expect
    .poll(() => sent(page, "set_polarity"))
    .toEqual([{ type: "set_polarity", id: P, polarity: "Up" }])
  await page.mouse.move(xAt(plot, WINDOW, 60) + 3, y)
  await expect(
    page.locator("[data-pick=S][data-highlighted='true']")
  ).toHaveCount(1)
  await page.keyboard.press("d")
  await expect
    .poll(() => sent(page, "set_polarity"))
    .toEqual([
      { type: "set_polarity", id: P, polarity: "Up" },
      { type: "set_polarity", id: S, polarity: "Down" },
    ])
  await expect(mark).toHaveAttribute("data-selected", "true")

  // A plain click away from a pick clears it: the keys have nothing to act on.
  await page.mouse.click(xAt(plot, WINDOW, 90), y)
  await expect(page.locator("[data-pick][data-selected='true']")).toHaveCount(0)
  expect(await selectedRows(page)).toEqual(["TW.NACB..BHZ"])
  await page.mouse.move(5, 5)
  await page.keyboard.press("x")
  await page.waitForTimeout(150)
  expect(await sent(page, "delete_pick")).toEqual([])
})

test("a pick shows on every row of its station: filled where it was made, outlined elsewhere", async ({
  page,
}) => {
  await openPicks(page, stationRows())
  // Frame picks have no ids: without an event view nothing is drawn.
  await page.waitForTimeout(150)
  await expect(page.locator("[data-pick]")).toHaveCount(0)
  await pushEvent(
    page,
    eventView({
      picks: [
        pick("TW.NACB..BHN", "P", 30, { polarity: "up", weight: 2 }),
        pick("TW.NACB..BHZ", "S", 60),
      ],
    })
  )
  await expect
    .poll(async () =>
      (await marks(page)).map(
        (item) => `${item.row}${item.phase}:${item.ink}:${item.label}`
      )
    )
    .toEqual([
      "1P:outlined:P▲2",
      "1S:filled:S",
      "2P:filled:P▲2",
      "2S:outlined:S",
      "3P:outlined:P▲2",
      "3S:outlined:S",
    ])
  const label = (row: number, phase: string) =>
    page
      .locator(`[data-pick=${phase}]`)
      .nth(row - 1)
      .locator("[data-pick-label]")
  await expect(label(2, "P")).toHaveCSS("background-color", P_INK)
  await expect(label(1, "S")).toHaveCSS("background-color", S_INK)
  await expect(label(1, "P")).toHaveCSS("color", P_INK)
  await expect(label(1, "P")).not.toHaveCSS("background-color", P_INK)
  await expect(label(3, "S")).toHaveCSS("color", S_INK)

  // The hovered pick is the station's pick: every component draws it filled.
  const plot = await plotBox(page)
  await page.mouse.move(xAt(plot, WINDOW, 30) + 4, await rowMidY(page, 3))
  await expect(
    page.locator("[data-pick=P][data-highlighted='true']")
  ).toHaveCount(3)
  await expect(
    page.locator("[data-pick=S][data-highlighted='true']")
  ).toHaveCount(0)
  for (const row of [1, 2, 3]) {
    await expect(label(row, "P")).toHaveCSS("background-color", P_INK)
  }
  // The keys edit the pick itself, whichever row the pointer is on.
  await page.keyboard.press("c")
  await expect
    .poll(() => sent(page, "set_polarity"))
    .toEqual([
      {
        type: "set_polarity",
        id: pickId("TW.NACB..BHN", "P", 30),
        polarity: "Up",
      },
    ])
  // Selected from another component (BHZ, a row of the store), the pick is
  // selected on every row.
  await page.mouse.click(xAt(plot, WINDOW, 30) + 4, await rowMidY(page, 1))
  await expect(page.locator("[data-pick=P][data-selected='true']")).toHaveCount(
    3
  )
  expect(await selectedRows(page)).toEqual(["TW.NACB..BHZ"])
})

test("other events' picks are faded with their number, unassociated ones dashed grey, and the current event's win the pointer", async ({
  page,
}) => {
  // The live window: it draws the workspace's picks and keeps the display
  // choice (the manual window does not store its workspace).
  await openPicks(page, stationRows(), "en", false)
  const own = pick("TW.NACB..BHZ", "P", 30)
  const theirs = pick("TW.NACB..BHZ", "P", 50, {
    event_id: "e2",
    source: "Automatic",
    method: "auto",
    probability: 0.87,
  })
  const loose = pick("TW.SSLB..BHZ", "S", 90, {
    event_id: null,
    source: "Automatic",
    method: "auto",
  })
  // Unassociated, 0.4 s from the current event's P: the P wins the pointer.
  const near = pick("TW.NACB..BHZ", "P", 30.4, { event_id: null })
  await pushEvent(
    page,
    eventView({
      picks: [own],
      other_picks: [theirs, loose, near],
      events: [eventItem("e1", 1), eventItem("e2", 2)],
    })
  )
  await expect
    .poll(async () =>
      (await marks(page)).map(
        (item) => `${item.row}${item.phase}:${item.owner}:${item.label}`
      )
    )
    .toEqual([
      "1P:current:P",
      "1P:unassociated:P?",
      "1P:other:P·2",
      "2P:current:P",
      "2P:unassociated:P?",
      "2P:other:P·2",
      "3P:current:P",
      "3P:unassociated:P?",
      "3P:other:P·2",
      "4S:unassociated:S?",
    ])
  const other = marker(page, theirs.id)
  await expect(other).toHaveAttribute("data-event-number", "2")
  // The fade is on the line and the label, not on the zero-width box.
  for (const part of ["[data-pick-line]", "[data-pick-label]"]) {
    await expect(other.locator(part)).toHaveCSS("opacity", "0.45")
  }
  await expect(other.locator("[data-pick-line]")).toHaveAttribute(
    "data-pick-line",
    "solid"
  )
  await expect(other.locator("[data-pick-line]")).toHaveCSS(
    "background-color",
    P_INK
  )
  const grey = await cssColor(page, "--muted-foreground")
  const unassociated = marker(page, loose.id)
  await expect(unassociated).toHaveCSS("opacity", "1")
  await expect(unassociated).not.toHaveAttribute("data-event-number")
  await expect(unassociated.locator("[data-pick-line]")).toHaveAttribute(
    "data-pick-line",
    "dashed"
  )
  await expect(unassociated.locator("[data-pick-line]")).toHaveCSS(
    "border-left-style",
    "dashed"
  )
  await expect(unassociated.locator("[data-pick-line]")).toHaveCSS(
    "border-left-color",
    grey
  )
  await expect(marker(page, own.id)).toHaveCSS("opacity", "1")

  const plot = await plotBox(page)
  const y = await rowMidY(page, 1)
  const tip = page.locator("[data-pick-tip]")
  // Right on the unassociated pick: the current event's P is within 8 px.
  await page.mouse.move(xAt(plot, WINDOW, 30.4), y)
  await expect(
    page.locator("[data-pick][data-highlighted='true']")
  ).toHaveCount(3)
  await expect(marker(page, own.id)).toHaveAttribute("data-highlighted", "true")
  await expect(marker(page, near.id)).toHaveAttribute(
    "data-highlighted",
    "false"
  )
  await expect(tip).toHaveCount(0)

  // Other picks say whose they are and where they came from.
  await page.mouse.move(xAt(plot, WINDOW, 50) + 3, y)
  await expect(other).toHaveAttribute("data-highlighted", "true")
  await expect(tip).toHaveAttribute("data-pick-tip", theirs.id)
  await expect(tip).toHaveText("Event #2 · AI Picker · probability 0.87")
  await page.mouse.move(xAt(plot, WINDOW, 90) - 3, await rowMidY(page, 4))
  await expect(unassociated).toHaveAttribute("data-highlighted", "true")
  await expect(tip).toHaveText("Unassociated · AI Picker · probability —")

  // Picks: Show current event hides every other pick, and is remembered.
  // Off live the toolbar line has no room for it at 1280 px: it waits in ⋯
  // (toolbarControl opens it; an entry closes the menu again).
  let display = await toolbarControl(page, "[data-pick-display]")
  await expect(display).toHaveAttribute("data-pick-display", "all")
  await expect(display).toHaveAttribute(
    "title",
    "Picks: the current event's only, or all"
  )
  await display.click()
  await expect(page.locator("[data-pick-display-menu]")).toContainText("Show")
  await expect(page.locator("[data-pick-display-item]")).toHaveText([
    "Current event",
    "✓All",
  ])
  await page.locator("[data-pick-display-item=current]").click()
  display = await toolbarControl(page, "[data-pick-display]")
  await expect(display).toHaveAttribute("data-pick-display", "current")
  await closeToolbarMenu(page)
  await expect(page.locator("[data-pick]")).toHaveCount(3)
  await expect(page.locator("[data-pick][data-owner=current]")).toHaveCount(3)
  // The keys reach no hidden pick.
  await page.mouse.move(xAt(plot, WINDOW, 50) + 3, y)
  await page.keyboard.press("a")
  await page.waitForTimeout(150)
  expect(await sent(page, ...EDITS)).toEqual([])
  // The engine keeps the choice for every window (docs/STATE.md P12).
  await expect
    .poll(async () => (await storedSettings(page)).display.pick_display)
    .toBe("current")
  display = await toolbarControl(page, "[data-pick-display]")
  await display.click()
  await page.locator("[data-pick-display-item=all]").click()
  await expect(page.locator("[data-pick]")).toHaveCount(10)
})

test("arrivals are dashed in their phase's hue at 60% (dark), labelled ~P / ~S even next to a pick, and fade to 30% when stale", async ({
  page,
}) => {
  await openPicks(page, stationRows())
  await pushEvent(
    page,
    eventView({ origin: origin(), picks: [pick("TW.NACB..BHZ", "P", 30)] })
  )
  const arrivals = page.locator("[data-arrival]")
  await expect(arrivals).toHaveCount(3)
  const sslbP = page.locator("[data-arrival=P]").nth(1)
  // Theoretical, not picked: dashed, 60% in the dark theme, in the
  // theoretical colours (--phase-p-pred teal, --phase-s-pred pink), not the
  // picks' blue and purple.
  await expect(sslbP).toHaveCSS("border-left-style", "dashed")
  await expect(sslbP).toHaveCSS("border-left-color", PRED_P_INK)
  await expect(sslbP.locator("span")).toHaveCSS("color", PRED_P_INK)
  await expect(page.locator("[data-arrival=S]")).toHaveCSS(
    "border-left-style",
    "dashed"
  )
  await expect(page.locator("[data-arrival=S]")).toHaveCSS(
    "border-left-color",
    PRED_S_INK
  )
  await expect(sslbP).toHaveText("~P")
  await expect(sslbP).toHaveAttribute("data-stale", "false")
  await expect(sslbP).toHaveCSS("opacity", "0.6")
  await expect(page.locator("[data-arrival=S]")).toHaveCSS("opacity", "0.6")
  // 0.5 s from the P pick on NACB: the label stays too, at the line's foot
  // (the pick's is at its head); a phase mark is never colour alone.
  await expect(page.locator("[data-arrival=P]").first()).toHaveText("~P")

  await pushEvent(
    page,
    eventView({
      origin: origin(),
      origin_stale: true,
      picks: [pick("TW.NACB..BHZ", "P", 31)],
    })
  )
  for (const item of await arrivals.all()) {
    await expect(item).toHaveAttribute("data-stale", "true")
    await expect(item).toHaveCSS("opacity", "0.3")
    await expect(item).toHaveCSS("border-left-style", "dashed")
  }
})

// docs/UI_REDESIGN.md section 4 and section 2 decision 7: S is purple in
// both themes, red is the danger token only, and a theoretical arrival has
// its own colour (teal P, pink S), at 60% in the dark theme and 70% in the
// light one (3:1 on the plot, ARRIVAL_OPACITY).
for (const theme of ["dark", "light"] as const) {
  const ink =
    theme === "dark"
      ? {
          s: "#c084fc",
          sRgb: S_INK,
          pRgb: P_INK,
          predS: PRED_S_INK,
          predP: PRED_P_INK,
          arrival: "0.6",
        }
      : {
          s: "#7c3aed",
          sRgb: "rgb(124, 58, 237)",
          pRgb: "rgb(3, 105, 161)",
          predS: "rgb(190, 24, 93)",
          predP: "rgb(14, 113, 106)",
          arrival: "0.7",
        }
  test(`--phase-s is purple in the ${theme} theme and draws the S tool, an S pick and a theoretical S`, async ({
    page,
  }) => {
    await openWave(page, {
      theme,
      query: `&fixed&span=${SPAN}`,
      manual: WINDOW,
    })
    await pushFrame(page, buildFrame({ t0: 0, t1: SPAN, rows: stationRows() }))
    await expect(page.locator("[data-row]")).toHaveCount(5)
    await expect(page.locator("html")).toHaveClass(new RegExp(`\\b${theme}\\b`))
    const raw = await page.evaluate(() =>
      getComputedStyle(document.documentElement)
        .getPropertyValue("--phase-s")
        .trim()
    )
    expect(raw).toBe(ink.s)
    expect(await cssColor(page, "--phase-s")).toBe(ink.sRgb)
    expect(await cssColor(page, "--phase-s-pred")).toBe(ink.predS)
    expect(await cssColor(page, "--phase-p-pred")).toBe(ink.predP)
    expect(await cssColor(page, "--danger")).not.toBe(ink.sRgb)
    await expect(page.locator("[data-pick-tool=S]")).toHaveCSS(
      "color",
      ink.sRgb
    )
    await expect(page.locator("[data-pick-tool=P]")).toHaveCSS(
      "color",
      ink.pRgb
    )

    await pushEvent(
      page,
      eventView({ origin: origin(), picks: [pick("TW.NACB..BHZ", "S", 60)] })
    )
    await expect(
      page.locator("[data-pick=S][data-ink=filled] [data-pick-label]")
    ).toHaveCSS("background-color", ink.sRgb)
    const theoretical = page.locator("[data-arrival=S]")
    await expect(theoretical).toHaveCSS("border-left-style", "dashed")
    await expect(theoretical).toHaveCSS("border-left-color", ink.predS)
    await expect(theoretical).toHaveCSS("opacity", ink.arrival)
  })
}

test("the pick menu sets phase, polarity and weight, and deletes by pick id", async ({
  page,
}) => {
  await openPicks(page, stationRows())
  await pushEvent(
    page,
    eventView({
      picks: [
        pick("TW.NACB..BHN", "P", 30, { polarity: "up", weight: 2 }),
        pick("TW.NACB..BHZ", "S", 60),
      ],
    })
  )
  const ID = pickId("TW.NACB..BHN", "P", 30)
  const S = pickId("TW.NACB..BHZ", "S", 60)
  const plot = await plotBox(page)
  const at = { x: xAt(plot, WINDOW, 30) + 3, y: await rowMidY(page, 1) }
  const menu = page.locator("[data-pick-menu]")

  await page.mouse.click(at.x, at.y, { button: "right" })
  await expect(menu).toBeVisible()
  await expect(page.locator("[data-row-menu]")).toHaveCount(0)
  await expect(menu.locator(":scope > div").first()).toHaveText("P▲2NACB BHN")
  // The current event's pick: no owner line, nothing to add, no event to switch to.
  await expect(menu.locator("[data-pick-owner]")).toHaveCount(0)
  await expect(menu.locator("[data-menu]")).toHaveText([
    "PhaseP",
    "Polarity",
    "Weight2",
    "Add to current eventA",
    "Remove from eventU",
    "Delete pick",
  ])
  await expect(menu.locator("[data-menu=associate]")).toHaveAttribute(
    "data-disabled",
    ""
  )
  await expect(menu.locator("[data-menu=unassociate]")).not.toHaveAttribute(
    "data-disabled"
  )
  await expect(menu.locator("[data-menu=switch-event]")).toHaveCount(0)
  // The pick stays highlighted while its menu is open.
  await page.mouse.move(5, 5)
  await expect(
    page.locator("[data-pick=P][data-highlighted='true']")
  ).toHaveCount(3)

  await menu.locator("[data-menu=polarity]").hover()
  const polarity = page.locator("[role=menuitemradio][data-polarity]")
  await expect(polarity).toHaveCount(3)
  await expect(polarity).toHaveText(["✓Up▲", "Down▼", "Unknown"])
  await expect(
    page.locator("[role=menuitemradio][data-polarity=Up]")
  ).toHaveAttribute("aria-checked", "true")
  await page.locator("[role=menuitemradio][data-polarity=Down]").click()
  await expect(menu).toHaveCount(0)
  await expect(
    page.locator("[data-pick][data-highlighted='true']")
  ).toHaveCount(0)
  await expect
    .poll(() => sent(page, "set_polarity"))
    .toEqual([{ type: "set_polarity", id: ID, polarity: "Down" }])
  await expect(marker(page, ID).locator("[data-pick-label]")).toHaveText("P▼2")

  await page.mouse.click(at.x, at.y, { button: "right" })
  await menu.locator("[data-menu=weight]").hover()
  const weights = page.locator("[role=menuitemradio][data-weight]")
  await expect(weights).toHaveCount(5)
  await expect(
    page.locator("[role=menuitemradio][data-weight='2']")
  ).toHaveAttribute("aria-checked", "true")
  await page.locator("[role=menuitemradio][data-weight='4']").click()
  await expect
    .poll(() => sent(page, "set_weight"))
    .toEqual([{ type: "set_weight", id: ID, weight: 4 }])

  // S at a station where the event has an S: that S becomes unassociated.
  await page.mouse.click(at.x, at.y, { button: "right" })
  await menu.locator("[data-menu=phase]").hover()
  const phases = page.locator("[role=menuitemradio][data-phase]")
  await expect(phases).toHaveText(["✓P", "S"])
  await page.locator("[role=menuitemradio][data-phase=S]").click()
  await expect
    .poll(() => sent(page, "set_phase"))
    .toEqual([{ type: "set_phase", id: ID, phase: "S" }])
  await expect(marker(page, ID)).toHaveAttribute("data-pick", "S")
  await expect(marker(page, S)).toHaveAttribute("data-owner", "unassociated")

  // The id stays with the pick whatever its phase.
  await page.mouse.click(at.x, at.y, { button: "right" })
  await expect(menu.locator(":scope > div").first()).toHaveText("S▼4NACB BHN")
  await menu.locator("[data-menu=delete-pick]").click()
  await expect
    .poll(() => sent(page, "delete_pick"))
    .toEqual([{ type: "delete_pick", id: ID }])
  await expect(marker(page, ID)).toHaveCount(0)

  // Away from a pick, the same click opens the row menu.
  await page.mouse.click(xAt(plot, WINDOW, 90), at.y, { button: "right" })
  await expect(page.locator("[data-row-menu]")).toBeVisible()
  await expect(menu).toHaveCount(0)
})

test("the pick menu of another event's or an unassociated pick adds it, removes it, or switches events", async ({
  page,
}) => {
  await openPicks(page, stationRows())
  const own = pick("TW.NACB..BHZ", "P", 30)
  const theirsP = pick("TW.NACB..BHZ", "P", 50, { event_id: "e2" })
  const theirsS = pick("TW.NACB..BHZ", "S", 70, { event_id: "e2" })
  const loose = pick("TW.SSLB..BHZ", "S", 90, { event_id: null })
  await pushEvent(
    page,
    eventView({
      picks: [own],
      other_picks: [theirsP, theirsS, loose],
      events: [eventItem("e1", 1), eventItem("e2", 2)],
    })
  )
  const plot = await plotBox(page)
  const y = await rowMidY(page, 1)
  const menu = page.locator("[data-pick-menu]")

  // Unassociated: nothing to remove it from, no event to switch to.
  await page.mouse.click(xAt(plot, WINDOW, 90) + 2, await rowMidY(page, 4), {
    button: "right",
  })
  await expect(menu.locator("[data-pick-owner]")).toHaveText("Unassociated")
  await expect(menu.locator(":scope > div").first()).toHaveText(
    "S?SSLB BHZUnassociated"
  )
  await expect(menu.locator("[data-menu=unassociate]")).toHaveAttribute(
    "data-disabled",
    ""
  )
  await expect(menu.locator("[data-menu=associate]")).not.toHaveAttribute(
    "data-disabled"
  )
  await expect(menu.locator("[data-menu=switch-event]")).toHaveCount(0)
  await page.keyboard.press("Escape")
  await expect(menu).toHaveCount(0)

  // Event #2's P into the current event: the current event's P there is let go.
  await page.mouse.click(xAt(plot, WINDOW, 50) + 2, y, { button: "right" })
  await expect(menu.locator("[data-pick-owner]")).toHaveText("Event #2")
  await expect(menu.locator("[data-menu]")).toHaveText([
    "PhaseP",
    "Polarity",
    "Weight0",
    "Add to current eventA",
    "Remove from eventU",
    "Switch to event #2",
    "Delete pick",
  ])
  await menu.locator("[data-menu=associate]").click()
  await expect
    .poll(() => sent(page, ...EDITS))
    .toEqual([{ type: "associate_pick", id: theirsP.id }])
  await expect(marker(page, theirsP.id)).toHaveAttribute(
    "data-owner",
    "current"
  )
  await expect(marker(page, own.id)).toHaveAttribute(
    "data-owner",
    "unassociated"
  )

  // Out of event #2 and back to it by switching.
  await page.mouse.click(xAt(plot, WINDOW, 70) + 2, y, { button: "right" })
  await expect(menu.locator("[data-pick-owner]")).toHaveText("Event #2")
  await menu.locator("[data-menu=switch-event]").click()
  await expect
    .poll(() => sent(page, "select_event"))
    .toEqual([{ type: "select_event", id: "e2" }])
  await expect(marker(page, theirsS.id)).toHaveAttribute(
    "data-owner",
    "current"
  )
  await expect(marker(page, theirsP.id)).toHaveAttribute("data-owner", "other")
  await expect(
    marker(page, theirsP.id).locator("[data-pick-label]")
  ).toHaveText("P·1")

  await page.mouse.click(xAt(plot, WINDOW, 70) + 2, y, { button: "right" })
  await expect(menu.locator("[data-pick-owner]")).toHaveCount(0)
  await menu.locator("[data-menu=unassociate]").click()
  await expect
    .poll(async () => (await sent(page, ...EDITS)).at(-1))
    .toEqual({ type: "unassociate_pick", id: theirsS.id })
  await expect(marker(page, theirsS.id)).toHaveAttribute(
    "data-owner",
    "unassociated"
  )
})

test("the pick and row menus read as docs/DESIGN.md says in zh-TW", async ({
  page,
}) => {
  await openPicks(page, stationRows(), "zh-TW")
  await pushEvent(
    page,
    eventView({
      picks: [pick("TW.NACB..BHZ", "P", 30, { polarity: "up", weight: 2 })],
      other_picks: [
        pick("TW.NACB..BHZ", "S", 60, { event_id: "e2" }),
        pick("TW.NACB..BHZ", "S", 90, { event_id: null }),
      ],
      events: [eventItem("e1", 1), eventItem("e2", 2)],
    })
  )
  const plot = await plotBox(page)
  const y = await rowMidY(page, 1)
  await page.mouse.click(xAt(plot, WINDOW, 30) + 2, y, { button: "right" })
  const menu = page.locator("[data-pick-menu]")
  await expect(menu.locator(":scope > div").first()).toHaveText("P▲2NACB BHZ")
  await expect(menu.locator("[data-menu]")).toHaveText([
    "震相P",
    "極性",
    "權重2",
    "加入目前事件A",
    "移出事件U",
    "刪除挑選",
  ])
  await menu.locator("[data-menu=polarity]").hover()
  await expect(page.locator("[role=menuitemradio][data-polarity]")).toHaveText([
    "✓上▲",
    "下▼",
    "不明",
  ])
  await page.keyboard.press("Escape")
  await page.keyboard.press("Escape")
  await expect(menu).toHaveCount(0)

  await page.mouse.click(xAt(plot, WINDOW, 60) + 2, y, { button: "right" })
  await expect(menu.locator("[data-pick-owner]")).toHaveText("事件 #2")
  await expect(menu.locator("[data-menu=switch-event]")).toHaveText(
    "切換到事件 #2"
  )
  await page.keyboard.press("Escape")
  await expect(menu).toHaveCount(0)
  await page.mouse.click(xAt(plot, WINDOW, 90) + 2, y, { button: "right" })
  await expect(menu.locator("[data-pick-owner]")).toHaveText("未關聯")
  await page.keyboard.press("Escape")
  await expect(menu).toHaveCount(0)

  await page.mouse.click(xAt(plot, WINDOW, 105), y, { button: "right" })
  const rowMenu = page.locator("[data-row-menu]")
  await expect(rowMenu.locator("[data-menu]")).toHaveText([
    "頻道詳情…",
    "頻道設定…",
    "檢視",
    "套用此檢視至全部頻道",
    "在此標 P",
    "在此標 S",
    "上移",
    "下移",
    "進階地動與震度分析（新視窗）",
    "在連續記錄圖顯示",
    "在地圖上顯示",
    "移除此列",
  ])
  await rowMenu.locator("[data-menu=view]").hover()
  await expect(page.locator("[role=menuitemradio][data-kind]")).toHaveText([
    "✓波形W",
    "頻譜S",
    "頻譜圖G",
    "質點運動O",
  ])
})
