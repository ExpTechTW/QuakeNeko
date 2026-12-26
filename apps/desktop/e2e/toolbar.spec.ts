import { expect, test, type Page } from "@playwright/test"

import { accentColor, assertShellLayout, THEMES } from "./helpers-shell.ts"
import { settingsSent } from "./helpers-prefs.ts"
import {
  BHZ,
  buildFrame,
  kinds,
  openToolbarMenu,
  openWave,
  PLOT,
  plotBox,
  pushFrame,
  rowMidY,
  sent,
  shownWindow,
  toolbarMoved,
  viewportSpec,
} from "./helpers-wave.ts"

/**
 * The wave toolbar is one line in both windows (docs/DESIGN.md, "Wave pane"):
 * what does not fit moves into `⋯` from the least essential end, where each
 * moved control is a menu entry with the same action, state, accessible name
 * and selector. Keys work wherever their control is. 自動挑選, the review
 * desk's primary action, is always on the line, solid accent.
 */

const SPAN = 120
const WINDOW = { t0: 0, t1: SPAN }

/** `TOOLBAR_PRIORITY` in src/wave/toolbarFit.ts. */
const PRIORITY = [
  "live",
  "picks",
  "filter",
  "view",
  "spectro",
  "pickDisplay",
  "sort",
  "rowHeight",
  "channels",
  "legend",
]

/** The monitor wall, or the review desk with a file over `WINDOW`. */
async function open(
  page: Page,
  options: { width: number; theme?: "dark" | "light"; manual?: boolean }
) {
  const manual = options.manual ?? false
  await openWave(page, {
    width: options.width,
    height: options.width >= 1920 ? 1080 : 800,
    theme: options.theme ?? "dark",
    query: manual ? `&fixed&span=${SPAN}` : "",
    manual: manual ? WINDOW : undefined,
  })
  if (manual) {
    await pushFrame(page, buildFrame({ t0: 0, t1: SPAN, rows: BHZ }))
    await expect
      .poll(() => shownWindow(page))
      .toEqual({ kind: "fixed", ...WINDOW })
  }
}

/**
 * The toolbar is one 30 px line: every control on it shares one centre line
 * and ends inside the line, which hides nothing past its end.
 */
async function expectOneLine(page: Page) {
  const box = await page.locator("[data-wave-toolbar]").boundingBox()
  expect(box?.height).toBe(30)
  const layout = await page.evaluate(() => {
    const line = document.querySelector<HTMLElement>("[data-toolbar-line]")
    if (!line) {
      return null
    }
    const edge = line.getBoundingClientRect()
    const controls = [...line.querySelectorAll<HTMLElement>("[data-ui]")]
      .map((node) => node.getBoundingClientRect())
      .filter((rect) => rect.width > 0)
    return {
      hidden: line.scrollWidth - line.clientWidth,
      mids: controls.map((rect) => rect.top + rect.height / 2),
      outside: controls.filter(
        (rect) => rect.left < edge.left - 0.5 || rect.right > edge.right + 0.5
      ).length,
    }
  })
  expect(layout).not.toBeNull()
  expect(layout?.hidden).toBe(0)
  expect(layout?.outside).toBe(0)
  const mids = layout?.mids ?? []
  expect(mids.length).toBeGreaterThan(5)
  expect(Math.max(...mids) - Math.min(...mids)).toBeLessThanOrEqual(1)
}

/** The groups in `⋯` are the least essential ones of those offered. */
function expectSuffix(moved: string[], offered: string[]) {
  const order = PRIORITY.filter((id) => offered.includes(id))
  expect(moved).toEqual(order.slice(order.length - moved.length))
}

const LIVE_GROUPS = [
  "live",
  "filter",
  "view",
  "pickDisplay",
  "sort",
  "rowHeight",
  "channels",
  "legend",
]
const DESK_GROUPS = [
  "live",
  "picks",
  "filter",
  "view",
  "pickDisplay",
  "sort",
  "rowHeight",
  "channels",
  "legend",
]

for (const width of [900, 1280, 1920]) {
  for (const manual of [false, true]) {
    for (const theme of THEMES) {
      test(`the toolbar is one line at ${width} px (${manual ? "review desk" : "monitor wall"}, ${theme})`, async ({
        page,
      }) => {
        await open(page, { width, theme, manual })
        await expectOneLine(page)
        const moved = await toolbarMoved(page)
        const offered = manual ? DESK_GROUPS : LIVE_GROUPS
        expectSuffix(moved, offered)
        // Time and ⋯ always stay on the line.
        for (const selector of [
          "[data-pan=back]",
          "[data-pan=forward]",
          "[data-zoom=out]",
          "[data-span]",
          "[data-zoom=in]",
          "[data-history-back]",
          "[data-toolbar-part=more]",
        ]) {
          await expect(
            page.locator(`[data-toolbar-line] ${selector}`)
          ).toBeVisible()
        }
        if (width === 900) {
          // Between both open panels the pane is 240 px wide: only time and
          // ⋯ fit.
          expect(moved).toEqual(offered)
        } else if (width === 1280) {
          expect(moved).not.toContain("filter")
          expect(moved).not.toContain(manual ? "picks" : "view")
        } else {
          expect(moved).not.toContain("view")
          expect(moved).not.toContain("picks")
        }
        if (manual) {
          // 自動挑選 is on the line at every width, solid accent, right
          // after P S when they are there; never in ⋯, even with P S in it.
          const auto = page.locator(
            "[data-toolbar-line] [data-toolbar-part=autopick] [data-action=autopick]"
          )
          await expect(auto).toBeVisible()
          await expect(auto).toBeEnabled()
          expect(
            await auto.evaluate(
              (node) => getComputedStyle(node).backgroundColor
            )
          ).toBe(await accentColor(page))
          await expect(auto).toHaveAccessibleName("Auto-pick")
          const part = page.locator("[data-toolbar-part=autopick]")
          if (width === 900) {
            // Its label does not fit beside time and ⋯: its icon alone.
            expect(moved).toContain("picks")
            await expect(part).toHaveAttribute("data-icon-only", "")
            await expect(auto).toHaveText("")
          } else {
            await expect(part).not.toHaveAttribute("data-icon-only", "")
            await expect(auto).toHaveText("Auto-pick")
            const s = await page
              .locator("[data-toolbar-line] [data-pick-tool=S]")
              .boundingBox()
            const a = await auto.boundingBox()
            expect((s?.x ?? 0) + (s?.width ?? 0)).toBeLessThanOrEqual(a?.x ?? 0)
          }
          if (moved.length > 0) {
            const menu = await openToolbarMenu(page)
            await expect(menu.locator("[data-action=autopick]")).toHaveCount(0)
            await page.keyboard.press("Escape")
            await expect(page.locator("[data-toolbar-menu]")).toHaveCount(0)
          }
        }
        const more = page.locator("[data-toolbar-more]")
        if (moved.length === 0) {
          // Everything fits: nothing to open, so ⋯ is hidden and keeps its
          // room on the line.
          await expect(more).toBeHidden()
          await expect(more).toBeDisabled()
          expect(
            (await page.locator("[data-toolbar-part=more]").boundingBox())
              ?.width ?? 0
          ).toBeGreaterThan(20)
        } else {
          await expect(more).toBeEnabled()
          await expect(more).toHaveAccessibleName("More tools")
        }
        await assertShellLayout(page)
      })
    }
  }
}

test("at 900 px the monitor wall's moved controls work from ⋯, in reading order", async ({
  page,
}) => {
  await open(page, { width: 900 })
  const filter = async () => (await viewportSpec(page))?.display.filter
  let menu = await openToolbarMenu(page)
  await expect(menu).toHaveAttribute("role", "menu")
  await expect(menu).toHaveAccessibleName("More tools")
  // The entries read in the line's order.
  const order = [
    "[data-live]",
    "[data-view-kind=wave]",
    "[data-filter-trigger]",
    "[data-pick-display]",
    "[data-sort]",
    "[data-row-height-trigger]",
    "[data-channel-presets=toolbar]",
  ]
  const tops: number[] = []
  for (const selector of order) {
    const box = await menu.locator(selector).boundingBox()
    tops.push(box?.y ?? -1)
  }
  for (let i = 1; i < tops.length; i += 1) {
    expect(tops[i], `${order[i]} after ${order[i - 1]}`).toBeGreaterThan(
      tops[i - 1] ?? 0
    )
  }
  // The live state, as on the line.
  await expect(menu.locator("[data-live]")).toHaveText("Live")
  await expect(menu.locator("[data-live]")).toHaveAttribute(
    "aria-disabled",
    "true"
  )

  // View: radio entries named as the toolbar's buttons.
  const view = (name: string) =>
    menu.getByRole("menuitemradio", { name, exact: true })
  await expect(view("Wave")).toHaveAttribute("aria-checked", "true")
  await expect(view("Spectra")).toHaveAttribute("data-view-kind", "spectra")
  await expect(view("Spectra")).toHaveAttribute("aria-checked", "false")
  await view("Spectra").click()
  await expect(page.locator("[data-toolbar-menu]")).toHaveCount(0)
  await expect.poll(() => kinds(page)).toEqual(Array(8).fill("spectra"))
  menu = await openToolbarMenu(page)
  await expect(view("Spectra")).toHaveAttribute("aria-checked", "true")
  await expect(view("Wave")).toHaveAttribute("aria-checked", "false")
  await view("Wave").click()
  await expect.poll(() => kinds(page)).toEqual(Array(8).fill("wave"))

  // Filter: a submenu with the toolbar menu's items and selectors.
  menu = await openToolbarMenu(page)
  const trigger = menu.locator("[data-filter-trigger]")
  await expect(trigger).toContainText("No filter")
  await trigger.click()
  const filterMenu = page.locator("[data-filter-menu]")
  await expect(filterMenu).toHaveAttribute("role", "menu")
  await expect(filterMenu).toHaveAccessibleName("Filter (F toggles)")
  await expect(
    filterMenu.locator("[role=menuitemradio][aria-checked=true]")
  ).toHaveAttribute("data-filter", "No filter")
  await filterMenu.locator('[data-filter="Band-pass 2–8 Hz"]').click()
  await expect(page.locator("[data-toolbar-menu]")).toHaveCount(0)
  await expect.poll(filter).toEqual({ kind: "bandpass", low_hz: 2, high_hz: 8 })
  menu = await openToolbarMenu(page)
  await expect(menu.locator("[data-filter-trigger]")).toContainText(
    "Band-pass 2–8 Hz"
  )
  // The custom form applies from the submenu too, and closes the menu.
  await menu.locator("[data-filter-trigger]").click()
  await filterMenu.locator("[data-filter-custom]").click()
  await filterMenu.locator("[data-filter-low]").fill("0.7")
  await filterMenu.locator("[data-filter-high]").fill("9")
  await filterMenu.locator("[data-filter-high]").press("Enter")
  await expect(page.locator("[data-toolbar-menu]")).toHaveCount(0)
  await expect
    .poll(filter)
    .toEqual({ kind: "bandpass", low_hz: 0.7, high_hz: 9 })

  // Row height: a submenu with the steps, 自動 and the presets.
  menu = await openToolbarMenu(page)
  await menu.locator("[data-row-height-trigger]").click()
  const rows = page.locator("[data-row-height-menu]")
  await rows.locator("[data-row-height-preset='96']").click()
  await expect(page.locator("[data-toolbar-menu]")).toHaveCount(0)
  await expect
    .poll(() => settingsSent(page, "display"))
    .toEqual([{ row_height_px: 96 }])
  menu = await openToolbarMenu(page)
  await expect(menu.locator("[data-row-height-trigger]")).toContainText("96px")
  await menu.locator("[data-row-height-trigger]").click()
  // A step leaves the menu open for the next one.
  await rows.locator("[data-row-height-inc]").click()
  await expect(rows).toBeVisible()
  await expect
    .poll(() => settingsSent(page, "display"))
    .toEqual([{ row_height_px: 96 }, { row_height_px: 112 }])
  await expect(
    rows.locator("[role=menuitemradio][aria-checked=true]")
  ).toHaveCount(0)
  await rows.locator("[data-row-height-auto]").click()
  await expect(page.locator("[data-toolbar-menu]")).toHaveCount(0)
  expect((await settingsSent(page, "display")).at(-1)).toEqual({
    row_height_px: null,
  })

  // Back to live from ⋯ once the window left now.
  await page.locator("[data-pan=back]").click()
  await expect.poll(async () => (await shownWindow(page))?.kind).toBe("fixed")
  menu = await openToolbarMenu(page)
  await menu.locator("[data-go-live]").click()
  await expect.poll(async () => (await shownWindow(page))?.kind).toBe("live")
})

test("at 900 px the review desk's P and S work from ⋯, 自動挑選 from the line", async ({
  page,
}) => {
  await open(page, { width: 900, manual: true })
  let menu = await openToolbarMenu(page)
  const tool = (phase: "P" | "S") =>
    menu.getByRole("menuitemradio", { name: phase, exact: true })
  await expect(tool("P")).toHaveAttribute("data-pick-tool", "P")
  await expect(tool("P")).toHaveAttribute("aria-checked", "false")
  await expect(tool("P")).toHaveAttribute(
    "title",
    "The next click on a row places this phase (Esc cancels) (P)"
  )
  // 自動挑選 is not in ⋯: it stays on the line, as its icon alone.
  await expect(menu.locator("[data-action=autopick]")).toHaveCount(0)
  await expect(menu.locator("[data-fit-mseed]")).toHaveText("Full span")

  // P arms one placement; the next click on a row places it.
  await tool("P").click()
  await expect(page.locator("[data-toolbar-menu]")).toHaveCount(0)
  const plot = await plotBox(page)
  const x = Math.round(plot.x + plot.width * 0.4)
  const y = await rowMidY(page, 2)
  await page.mouse.move(x, y)
  await expect(page.locator(PLOT)).toHaveAttribute("data-pointer", "armed")
  await page.mouse.click(x, y)
  await expect.poll(() => sent(page, "place_pick")).toHaveLength(1)
  const placed = (await sent(page, "place_pick")).at(-1)
  expect(placed?.type === "place_pick" && placed.phase).toBe("P")
  // One shot: unchecked again.
  menu = await openToolbarMenu(page)
  await expect(tool("P")).toHaveAttribute("aria-checked", "false")

  // S shows checked while armed; Esc disarms.
  await tool("S").click()
  menu = await openToolbarMenu(page)
  await expect(tool("S")).toHaveAttribute("aria-checked", "true")
  await page.keyboard.press("Escape")
  await expect(page.locator("[data-toolbar-menu]")).toHaveCount(0)
  await page.keyboard.press("Escape")
  menu = await openToolbarMenu(page)
  await expect(tool("S")).toHaveAttribute("aria-checked", "false")

  // 自動挑選 runs from the line, through the confirmation: the event has a
  // manual pick now.
  await page.keyboard.press("Escape")
  await expect(page.locator("[data-toolbar-menu]")).toHaveCount(0)
  await page.locator("[data-toolbar-line] [data-action=autopick]").click()
  await expect(
    page.getByRole("dialog", { name: "Clear Manual Picks" })
  ).toBeVisible()
  expect(await sent(page, "auto_pick")).toEqual([])
  await page.getByRole("button", { name: "Clear & Auto-pick" }).click()
  await expect.poll(() => sent(page, "auto_pick")).toHaveLength(1)
})

test("keys still work for controls in ⋯", async ({ page }) => {
  await open(page, { width: 900 })
  expect(await toolbarMoved(page)).toContain("view")
  const filter = async () => (await viewportSpec(page))?.display.filter
  await page.locator(PLOT).hover()
  await page.keyboard.press(".")
  await expect.poll(() => kinds(page)).toEqual(Array(8).fill("spectra"))
  await page.keyboard.press("w")
  await expect.poll(() => kinds(page)).toEqual(Array(8).fill("wave"))
  // F toggles between none and the last filter; ⋯'s entry follows.
  const before = await filter()
  await page.keyboard.press("f")
  await expect.poll(filter).not.toEqual(before)
  const menu = await openToolbarMenu(page)
  await expect(menu.locator("[data-filter-trigger]")).not.toContainText(
    "No filter"
  )
  await page.keyboard.press("Escape")
  await page.locator(PLOT).hover()
  await page.keyboard.press("f")
  await expect.poll(filter).toEqual(before)
  // End returns to live, as 回到即時 in ⋯ would.
  await page.locator("[data-pan=back]").click()
  await expect.poll(async () => (await shownWindow(page))?.kind).toBe("fixed")
  await page.locator(PLOT).hover()
  await page.keyboard.press("End")
  await expect.poll(async () => (await shownWindow(page))?.kind).toBe("live")

  // The review desk: P at the pointer places a pick, its tool in ⋯.
  await open(page, { width: 900, manual: true })
  expect(await toolbarMoved(page)).toContain("picks")
  const plot = await plotBox(page)
  await page.mouse.move(
    Math.round(plot.x + plot.width * 0.6),
    await rowMidY(page, 1)
  )
  await page.keyboard.press("p")
  await expect.poll(() => sent(page, "place_pick")).toHaveLength(1)
})

test("⋯ opens the spectrogram's and the channels' popovers at itself", async ({
  page,
}) => {
  await open(page, { width: 1280 })
  await page.locator(PLOT).hover()
  await page.keyboard.press("g")
  await expect.poll(() => kinds(page)).toEqual(Array(8).fill("spectrogram"))
  // The dB control comes with spectrogram rows; at 1280 px it waits in ⋯.
  await expect.poll(() => toolbarMoved(page)).toContain("spectro")
  await expectOneLine(page)
  let menu = await openToolbarMenu(page)
  await menu.locator("[data-spectro-db-trigger]").click()
  const spectro = page.locator("[data-spectro-db-menu]")
  await expect(spectro).toBeVisible()
  await expect(page.locator("[data-toolbar-menu]")).toHaveCount(0)
  const more = await page.locator("[data-toolbar-more]").boundingBox()
  const pop = await spectro.boundingBox()
  // Under ⋯, its end aligned with ⋯'s.
  expect(pop && more && pop.y).toBeGreaterThanOrEqual(
    (more?.y ?? 0) + (more?.height ?? 0)
  )
  await page.keyboard.press("Escape")
  await expect(spectro).toHaveCount(0)
  await expect(page.locator("[data-toolbar-more]")).toBeFocused()

  menu = await openToolbarMenu(page)
  await menu.locator("[data-channel-presets=toolbar]").click()
  const channels = page.locator("[data-channel-presets-menu]")
  await expect(channels).toBeVisible()
  await channels.locator("[data-channel-preset=clear]").click()
  await expect(page.locator("[data-row]")).toHaveCount(0)
  await page.keyboard.press("Escape")
  await expect(channels).toHaveCount(0)
})
