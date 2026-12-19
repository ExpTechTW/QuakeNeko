import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import type { Density, Station } from "../src/engine/client.ts"
import {
  event as eventView,
  eventItem,
  LIVE_T0,
  origin as locatedOrigin,
  pick as eventPick,
  pushEvent as pushEventView,
  READY,
} from "./helpers-event.ts"
import {
  assertShellLayout,
  FIXTURE_NOW,
  openShell,
  origin,
  pick,
  pushCatalog,
  pushEvent,
  pushProblem,
  pushSaved,
  pushStations,
  SHOTS,
  showEventDetails,
  leftTab,
  showEventGroup,
  SIZES,
  THEMES,
} from "./helpers-shell.ts"
import { seedStore, storeSettings } from "./helpers-prefs.ts"
import { assertWaveLayout, openWave } from "./helpers-wave.ts"

// Density modes (docs/UI_REDESIGN.md section 5): `display.density` is
// `data-density` on the root of every window, and CSS variables size the
// type, the controls, the toolbar and tab bars, list rows, the wave label
// column and the wave row minimum. Every density fits at both sizes and in
// both themes: nothing overlaps or spills, and the wave toolbar is one line.

const shots = `${SHOTS}/shots-density`

/** docs/UI_REDESIGN.md section 5, CSS px. */
const SIZES_OF: Record<
  Density,
  {
    font: number
    control: number
    toolbar: number
    listRow: number
    labelCol: number
    rowMin: number
  }
> = {
  compact: {
    font: 12,
    control: 22,
    toolbar: 30,
    listRow: 24,
    labelCol: 112,
    rowMin: 48,
  },
  standard: {
    font: 13,
    control: 26,
    toolbar: 32,
    listRow: 26,
    labelCol: 136,
    rowMin: 64,
  },
  spacious: {
    font: 15,
    control: 32,
    toolbar: 38,
    listRow: 32,
    labelCol: 168,
    rowMin: 80,
  },
}

const DENSITIES = Object.keys(SIZES_OF) as Density[]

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
    ],
  },
  {
    id: { net: "TW", sta: "KMNB" },
    name: "Kinmen",
    lat: 24.46,
    lon: 118.39,
    channels: [{ loc: "", cha: "BHZ" }],
  },
  {
    id: { net: "TW", sta: "LONG" },
    name: "Central Weather Administration seismographic station with an unusually long official name",
    lat: 23.1,
    lon: 121.2,
    channels: [
      { loc: "10", cha: "HNZ" },
      { loc: "10", cha: "HNN" },
      { loc: "10", cha: "HNE" },
    ],
  },
]

const LONG_PLACE =
  "124 km ESE of Hualien City, Taiwan, where the Philippine Sea plate meets the Ryukyu trench"

/** The settings the store holds before the first page load. */
function withDensity(density: Density) {
  return {
    config: [
      {
        type: "set" as const,
        section: "display" as const,
        patch: { density },
      },
    ],
  }
}

/** What every panel can show at once, so the layout check sees it all. */
async function fill(page: Page) {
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
    ],
    fetched_at: FIXTURE_NOW - 60,
    message: null,
  })
  await pushSaved(page, "/Users/someone/Documents/QuakeNeko/events", [
    {
      path: "20261110T033800Z_us7000long.json",
      name: LONG_PLACE,
      time: FIXTURE_NOW - 3600,
      magnitude: 5.4,
      mag_type: "ML",
      n_picks: 14,
      located: true,
    },
  ])
  await pushEvent(page, {
    revision: 4,
    dirty: true,
    picks: [
      pick("TW.NACB..BHZ", "P", FIXTURE_NOW - 3590, { weight: 1 }),
      pick("TW.NACB..BHZ", "S", FIXTURE_NOW - 3586),
      pick("TW.KMNB..BHZ", "P", FIXTURE_NOW - 3570),
    ],
    origin: origin(),
    magnitudes: [{ mag_type: "ML", value: 5.4, uncertainty: 0.2, n_used: 3 }],
  })
  await pushProblem(page, "seedlink: reconnecting")
}

/** The root's custom property `name`, in px. */
async function rootPx(page: Page, name: string): Promise<number> {
  return page.evaluate(
    (prop) =>
      parseFloat(
        getComputedStyle(document.documentElement).getPropertyValue(prop)
      ),
    name
  )
}

/**
 * The wave toolbar is one line `--toolbar-h` tall: every control on it
 * shares one centre line and ends inside it, which hides nothing.
 */
async function expectToolbarOneLine(page: Page, height: number) {
  const box = await page.locator("[data-wave-toolbar]").boundingBox()
  expect(box?.height).toBe(height)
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

for (const density of DENSITIES) {
  for (const theme of THEMES) {
    for (const size of SIZES) {
      test(`${density} fits ${size.width} ${theme}`, async ({ page }) => {
        mkdirSync(shots, { recursive: true })
        const want = SIZES_OF[density]
        await openShell(page, {
          ...size,
          theme,
          store: withDensity(density),
        })
        const html = page.locator("html")
        await expect(html).toHaveAttribute("data-density", density)
        expect(await rootPx(page, "--ui-font")).toBe(want.font)
        expect(await rootPx(page, "--row-min")).toBe(want.rowMin)

        // Sizes from the variables.
        await expect
          .poll(async () =>
            Math.round(
              (await page.locator("[data-row-column]").boundingBox())?.width ??
                0
            )
          )
          .toBe(want.labelCol)
        await expectToolbarOneLine(page, want.toolbar)
        for (const bar of [
          "[data-left-panel] [data-tab-bar]",
          "[data-event-panel] [data-tab-bar]",
        ]) {
          expect((await page.locator(bar).boundingBox())?.height, bar).toBe(
            want.toolbar
          )
        }
        expect(
          (await page.locator("[data-panel-toggle]").boundingBox())?.height
        ).toBe(want.control)
        // Rows share the pane but never get shorter than the row minimum.
        const rowPx = await page
          .locator("[data-row='TW.NACB..BHZ']")
          .evaluate((node) => node.getBoundingClientRect().height)
        expect(rowPx).toBeGreaterThanOrEqual(want.rowMin - 0.5)
        expect(
          await page
            .locator("body")
            .evaluate((node) => getComputedStyle(node).fontSize)
        ).toBe(`${want.font}px`)

        await fill(page)
        // The live column's title is whole or out of sight, never a letter.
        const title = await page
          .locator("[data-event-panel] [data-tab-bar] h2")
          .evaluate((node) => {
            const box = node.getBoundingClientRect()
            const room = node.parentElement?.getBoundingClientRect()
            return {
              cut: node.scrollWidth > node.clientWidth + 1,
              inside:
                !!room &&
                box.right <= room.right + 1 &&
                box.bottom <= room.bottom + 1,
              below: !!room && box.top >= room.bottom - 1,
            }
          })
        expect(title.cut).toBe(false)
        expect(title.inside || title.below).toBe(true)
        const name = `${density}-${size.width}-${theme}`
        // The map's station codes are map content, left to assertShellLayout;
        // the wave check runs once the map tab is hidden.
        await assertShellLayout(page)
        await page.screenshot({ path: `${shots}/${name}-map.png` })

        await leftTab(page, "channels").click()
        await expect(leftTab(page, "channels")).toHaveAttribute(
          "aria-selected",
          "true"
        )
        await expect(page.locator("[data-panel=channels]")).toBeVisible()
        // A station with a wave row starts open; the other opens on a click.
        const nacb = page.locator("[data-station='TW.NACB']")
        await expect(
          nacb.locator("[data-channel='TW.NACB..BHN']")
        ).toBeVisible()
        const nacbRow = nacb.locator("[data-station-row]")
        expect((await nacbRow.boundingBox())?.height).toBe(want.listRow)
        const long = page.locator("[data-station='TW.LONG']")
        await long.locator("[data-station-row]").click()
        await expect(
          long.locator("[data-channel='TW.LONG.10.HNN']")
        ).toBeVisible()
        expect(
          (await long.locator("[data-instrument]").first().boundingBox())
            ?.height
        ).toBe(want.listRow)
        await assertShellLayout(page)
        await assertWaveLayout(page)

        await showEventGroup(page, "catalog")
        await expect(page.locator("[data-catalog]")).toHaveCount(1)
        await assertShellLayout(page)
        await showEventGroup(page, "saved")
        await expect(page.locator("[data-saved]")).toHaveCount(1)
        await assertShellLayout(page)
        await showEventDetails(page)
        await assertShellLayout(page)
        await assertWaveLayout(page)
        await page.screenshot({ path: `${shots}/${name}-details.png` })
      })
    }
  }
}

test("the review desk's wave toolbar is one line at every density", async ({
  page,
}) => {
  await openWave(page, {
    width: 1280,
    height: 800,
    query: "&fixed&span=120",
    manual: { t0: 0, t1: 120 },
  })
  for (const density of DENSITIES) {
    // Set in any window: the store sends every window the new view.
    await storeSettings(page, {
      type: "set",
      section: "display",
      patch: { density },
    })
    await expect(page.locator("html")).toHaveAttribute("data-density", density)
    await expectToolbarOneLine(page, SIZES_OF[density].toolbar)
    await expect
      .poll(async () =>
        Math.round(
          (await page.locator("[data-row-column]").boundingBox())?.width ?? 0
        )
      )
      .toBe(SIZES_OF[density].labelCol)
    // The whole desk, the unfolded review inspector included.
    await expect(page.locator("[data-review-inspector]")).toBeVisible()
    await assertShellLayout(page)
    await expectInspectorFits(page, SIZES_OF[density], { picks: false })
  }
  // And with the inspector folded to its rail.
  const panel = page.locator("[data-event-panel]")
  await panel.locator("[data-event-toggle]").click()
  await expect(panel).toHaveAttribute("data-panel-collapsed", "true")
  for (const density of DENSITIES) {
    await storeSettings(page, {
      type: "set",
      section: "display",
      patch: { density },
    })
    await expect(page.locator("html")).toHaveAttribute("data-density", density)
    await expectToolbarOneLine(page, SIZES_OF[density].toolbar)
    await assertShellLayout(page)
  }
})

/**
 * The review inspector's own fit at one density: its header is one toolbar
 * tall and holds its controls whole (收合事件面板 included); each section
 * header and the 挑選 toolbar are one control with 3 px above and below; the
 * toolbar's summary, method menu and undo/redo sit side by side inside it,
 * below 3 挑選's header; a pick row (`picks`: the event has some) is one
 * list row.
 */
async function expectInspectorFits(
  page: Page,
  want: (typeof SIZES_OF)[Density],
  { picks = true }: { picks?: boolean } = {}
) {
  const fit = await page
    .locator("[data-review-inspector]")
    .evaluate((inspector) => {
      const rect = (node: Element | null | undefined) =>
        node ? node.getBoundingClientRect() : null
      const within = (inner: DOMRect, outer: DOMRect) =>
        inner.left >= outer.left - 0.5 &&
        inner.right <= outer.right + 0.5 &&
        inner.top >= outer.top - 0.5 &&
        inner.bottom <= outer.bottom + 0.5
      const shown = (node: Element) => node.getBoundingClientRect().width > 0
      const header = inspector.querySelector("[data-inspector-header]")
      const headerBox = rect(header)
      const headerControls = [
        ...(header?.querySelectorAll("[data-ui]") ?? []),
      ].filter(shown)
      const toolbar = inspector.querySelector("[data-picks-toolbar]")
      const toolbarBox = rect(toolbar)
      const parts = [...(toolbar?.children ?? [])].filter(shown)
      const toolbarControls = [
        ...(toolbar?.querySelectorAll("[data-ui]") ?? []),
      ].filter(shown)
      const picksHeader = rect(
        inspector.querySelector(
          "[data-review-section=picks] [data-review-toggle]"
        )
      )
      const toggles = [
        ...inspector.querySelectorAll("[data-review-toggle]"),
      ].map((node) => node.getBoundingClientRect().height)
      if (!header || !headerBox || !toolbar || !toolbarBox || !picksHeader) {
        return null
      }
      const [summary, controls] = parts.map((node) =>
        node.getBoundingClientRect()
      )
      return {
        header: headerBox.height,
        headerOutside: headerControls
          .filter((node) => !within(node.getBoundingClientRect(), headerBox))
          .map((node) => node.getAttribute("aria-label") ?? node.textContent),
        fold: rect(header.querySelector("[data-event-toggle]"))?.height,
        menu: rect(header.querySelector("[data-event-menu]"))?.height,
        toolbar: toolbarBox.height,
        toolbarOutside: toolbarControls.filter(
          (node) => !within(node.getBoundingClientRect(), toolbarBox)
        ).length,
        undo: rect(toolbar.querySelector("[data-action=undo]"))?.height,
        sideBySide:
          !!summary && !!controls && summary.right <= controls.left + 0.5,
        belowHeader: toolbarBox.top >= picksHeader.bottom - 0.5,
        toggles,
        row: rect(inspector.querySelector("[data-pick-row]"))?.height,
        // A pick's time and residual read whole (no ellipsis).
        clipped: [
          ...inspector.querySelectorAll("[data-pick-row] [data-col]"),
        ]
          .filter((cell) => cell.scrollWidth > cell.clientWidth)
          .map((cell) => cell.textContent),
      }
    })
  expect(fit).not.toBeNull()
  expect(fit?.header).toBe(want.toolbar)
  expect(fit?.headerOutside).toEqual([])
  expect(fit?.fold).toBe(want.control)
  expect(fit?.menu).toBe(want.control)
  expect(fit?.toolbar).toBe(want.control + 6)
  expect(fit?.toolbarOutside).toBe(0)
  expect(fit?.undo).toBe(want.control)
  expect(fit?.sideBySide).toBe(true)
  expect(fit?.belowHeader).toBe(true)
  // 1 摘要 … 4 定位 and the event lists.
  expect(fit?.toggles).toEqual(Array(5).fill(want.control + 6))
  expect(fit?.row).toBe(picks ? want.listRow : undefined)
  expect(fit?.clipped).toEqual([])
}

/** A located event after a pick edit: every part of the inspector shows. */
const INSPECTOR_EVENT = eventView({
  picks: [
    eventPick("TW.NACB..BHZ", "P", LIVE_T0 + 12.345, { polarity: "up" }),
    eventPick("TW.NACB..BHN", "S", LIVE_T0 + 19.5, {
      weight: 2,
      source: "Automatic",
    }),
    eventPick("TW.YULB..BHZ", "P", LIVE_T0 + 14.2, { weight: 1 }),
    eventPick("IU.TATO.00.BHZ", "P", LIVE_T0 + 16.75, { source: "Automatic" }),
  ],
  prerequisites: READY,
  origin: locatedOrigin({
    arrivals: [
      {
        nslc: "TW.NACB..BHZ",
        phase: "P",
        distance_km: 24,
        azimuth: 10,
        residual: 0.21,
        weight: 1,
        used: true,
      },
      {
        nslc: "TW.NACB..BHN",
        phase: "S",
        distance_km: 24,
        azimuth: 10,
        residual: -0.18,
        weight: 1,
        used: true,
      },
      // The widest residual the 挑選 table shows (−12.34).
      {
        nslc: "TW.YULB..BHZ",
        phase: "P",
        distance_km: 61,
        azimuth: 200,
        residual: -12.34,
        weight: 1,
        used: true,
      },
    ],
  }),
  magnitudes: [{ mag_type: "ML", value: 4.52, uncertainty: 0.18, n_used: 7 }],
  dirty: true,
  origin_stale: true,
  magnitudes_stale: true,
  events: [eventItem("e2", 2, { n_picks: 2, n_stations: 1 })],
  message: {
    key: "event.auto_result",
    args: { events: "2", associated: "4", unassociated: "3" },
  },
})

// The review inspector (src/panes/EventPane.tsx) unfolded, its four
// sections open, at every density, size and theme: its header, section
// headers and 挑選 toolbar follow the density's control height, so nothing
// in it is cut or overlaps (e2e/inspector.spec.ts judges it at compact).
for (const density of DENSITIES) {
  for (const theme of THEMES) {
    for (const size of SIZES) {
      test(`the review inspector fits ${density} ${size.width} ${theme}`, async ({
        page,
      }) => {
        mkdirSync(shots, { recursive: true })
        const want = SIZES_OF[density]
        await seedStore(page, withDensity(density))
        await openWave(page, {
          ...size,
          theme,
          query: "&fixed&span=120",
          manual: { t0: 0, t1: 120 },
        })
        await expect(page.locator("html")).toHaveAttribute(
          "data-density",
          density
        )
        await pushEventView(page, INSPECTOR_EVENT)
        const panel = page.locator("[data-event-panel]")
        await expect(panel.locator("[data-review-inspector]")).toBeVisible()
        // Every section open.
        expect(
          await panel
            .locator("[data-review-section]")
            .evaluateAll((nodes) =>
              Object.fromEntries(
                nodes.map((node) => [
                  node.getAttribute("data-review-section") ?? "",
                  node.getAttribute("data-open"),
                ])
              )
            )
        ).toEqual({
          summary: "true",
          picks: "true",
          locate: "true",
          magnitude: "true",
        })
        await expect(
          panel.locator("[data-review-section=picks] [data-pick-row]")
        ).toHaveCount(4)
        await expect(
          panel.locator("[data-review-section=locate] [data-stale=origin]")
        ).toBeVisible()
        await expect(
          panel.locator("[data-review-section=summary] [data-origin-hero]")
        ).toBeVisible()
        await expect(
          panel.locator(
            "[data-review-section=magnitude] [data-magnitudes] [data-magnitude]"
          )
        ).toHaveCount(1)
        // One column at every size: the four sections share one left edge.
        expect(
          new Set(
            await panel
              .locator("[data-review-section]")
              .evaluateAll((nodes) =>
                nodes.map((node) => node.getBoundingClientRect().left)
              )
          ).size
        ).toBe(1)
        await expectInspectorFits(page, want)
        const name = `inspector-${density}-${size.width}-${theme}`
        await page.screenshot({ path: `${shots}/${name}.png` })
        await assertShellLayout(page)

        // With the event lists unfolded at the foot of the column.
        const lists = panel.locator("[data-review-events]")
        await lists.locator("[data-review-toggle]").click()
        await expect(lists).toHaveAttribute("data-open", "true")
        await expect(
          lists.locator("[data-review-event-list] [data-event-row]")
        ).toHaveCount(2)
        await expectInspectorFits(page, want)
        await page.screenshot({ path: `${shots}/${name}-lists.png` })
        await assertShellLayout(page)
      })
    }
  }
}

/**
 * Before the page loads: a boot cache (src/state/config.ts, `qn.boot.v1`)
 * holding `density`, and a record of every `data-density` the root takes,
 * in order, and of the one it has in the first frame that draws the page
 * (an animation frame callback runs just before the browser paints).
 */
async function watchDensity(page: Page, density: Density) {
  await page.addInitScript((cached) => {
    localStorage.setItem(
      "qn.boot.v1",
      JSON.stringify({
        revision: 1,
        general: { locale: "en", timezone: "taipei", theme: "dark" },
        display: { density: cached },
      })
    )
    const probe = window as unknown as {
      __qnDensities: string[]
      __qnFirstDraw: string | null | undefined
    }
    probe.__qnDensities = []
    probe.__qnFirstDraw = undefined
    // The root element may not be there yet when this runs.
    const setAttribute = Element.prototype.setAttribute
    Element.prototype.setAttribute = function (name: string, value: string) {
      if (this === document.documentElement && name === "data-density") {
        probe.__qnDensities.push(value)
      }
      setAttribute.call(this, name, value)
    }
    const frame = () => {
      if (document.getElementById("root")?.firstElementChild) {
        probe.__qnFirstDraw =
          document.documentElement.getAttribute("data-density")
      } else {
        requestAnimationFrame(frame)
      }
    }
    requestAnimationFrame(frame)
  }, density)
}

/** What `watchDensity` saw: the values in order, repeats folded. */
async function densitiesSeen(page: Page) {
  return page.evaluate(() => {
    const probe = window as unknown as {
      __qnDensities: string[]
      __qnFirstDraw: string | null | undefined
    }
    return {
      order: probe.__qnDensities.filter(
        (value, index, all) => index === 0 || all[index - 1] !== value
      ),
      firstDraw: probe.__qnFirstDraw ?? null,
    }
  })
}

// The density is cached beside the theme: a window opened on standard or
// spacious lays out its first frame in it, before the engine's view comes,
// and never shows compact first.
test("the cached density is on the root before the engine's view arrives", async ({
  page,
}) => {
  // The store holds compact (its default), the cache spacious: whatever the
  // root shows before compact can only come from the cache, before the
  // engine's view replaced it.
  await watchDensity(page, "spacious")
  await openShell(page)
  await expect(page.locator("html")).toHaveAttribute("data-density", "compact")
  expect((await densitiesSeen(page)).order).toEqual(["spacious", "compact"])
  // The engine's view wins and is cached for the next start.
  expect(
    await page.evaluate(
      () =>
        (
          JSON.parse(localStorage.getItem("qn.boot.v1") ?? "{}") as {
            display?: { density?: string }
          }
        ).display?.density
    )
  ).toBe("compact")
})

// With the store on spacious too, as after any earlier session: the first
// frame that draws the page is already spacious (the attribute is set in a
// layout effect, before that paint), and the root is never compact.
test("a window on spacious never draws a compact frame", async ({ page }) => {
  await watchDensity(page, "spacious")
  await openShell(page, { store: withDensity("spacious") })
  await expect(page.locator("html")).toHaveAttribute("data-density", "spacious")
  expect(await densitiesSeen(page)).toEqual({
    order: ["spacious"],
    firstDraw: "spacious",
  })
  expect(
    (await page.locator("[data-wave-toolbar]").boundingBox())?.height
  ).toBe(SIZES_OF.spacious.toolbar)
})

// Phase 9a put the channel state's reason on the label's second line. At
// compact the label column is 112 px: the reason comes first and is never
// cut short by the rate; the line's tooltip says the rest.
for (const locale of ["en", "ja"] as const) {
  test(`a row's reason reads whole at compact (${locale})`, async ({
    page,
  }) => {
    await openWave(page, { locale })
    await expect(page.locator("html")).toHaveAttribute(
      "data-density",
      "compact"
    )
    expect(
      Math.round(
        (await page.locator("[data-row-column]").boundingBox())?.width ?? 0
      )
    ).toBe(112)
    // No station metadata: every row lacks coordinates.
    const row = page.locator("[data-row='TW.NACB..BHZ']")
    const reason = row.locator("[data-row-reason]")
    await expect(reason).toBeVisible()
    await expect(reason).toHaveAttribute("data-row-reason", "no_location")
    await expect(reason).toHaveText(locale === "en" ? "no coords" : "座標なし")
    const fit = await row.evaluate((label) => {
      const line = label.querySelector<HTMLElement>("[data-row-line2]")
      const reasonEl = label.querySelector<HTMLElement>("[data-row-reason]")
      const text = reasonEl?.querySelector<HTMLElement>("span:last-child")
      if (!line || !reasonEl || !text) {
        return null
      }
      const box = line.getBoundingClientRect()
      const own = reasonEl.getBoundingClientRect()
      return {
        cut: text.scrollWidth - text.clientWidth,
        inside:
          own.left >= box.left - 0.5 &&
          own.right <= box.right + 0.5 &&
          own.top >= box.top - 0.5 &&
          own.bottom <= box.bottom + 0.5,
        title: line.title,
      }
    })
    expect(fit).not.toBeNull()
    expect(fit?.cut).toBe(0)
    expect(fit?.inside).toBe(true)
    // The tooltip has the reason and the rate the line may not show.
    expect(fit?.title).toContain(locale === "en" ? "no coords" : "座標なし")
    expect(fit?.title).toMatch(/±\d+(\.\d)?k counts · 20 Hz/)
    await assertWaveLayout(page)
  })
}
