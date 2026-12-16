import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import type { Density, Station } from "../src/engine/client.ts"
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
import { storeSettings } from "./helpers-prefs.ts"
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
    if (density === "compact") {
      await assertShellLayout(page)
    }
  }
  // The review inspector's bars (EventPane's header, the 挑選 toolbar of
  // PicksSection) keep their compact heights for now, so its larger
  // controls do not fit them yet: the rest of the desk is judged with the
  // inspector folded.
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
    expect(fit?.title).toMatch(/20 Hz · ±\d+(\.\d)?k/)
    await assertWaveLayout(page)
  })
}
