import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import { assertLayout } from "./overlap.ts"

const shots = `${process.env.QN_SHOTS_DIR ?? "test-results/shots"}/shots-map-ui`
const emptyShots = `${process.env.QN_SHOTS_DIR ?? "test-results/shots"}/shots-waves-empty`

const EARLY = 1_709_164_800

const WAVE_CHANNELS = [
  "TW.KMNB..BHZ",
  "TW.NACB..BHZ",
  "TW.SSLB..BHZ",
  "TW.TPUB..BHZ",
  "TW.TWGB..BHZ",
  "TW.YHNB..BHZ",
  "TW.YULB..BHZ",
  "IU.TATO.00.BHZ",
].join(",")

async function openMap(page: Page) {
  await page.route("https://static.lb.exptech.dev/**", (route) =>
    route.fulfill({
      status: 200,
      body: "",
      contentType: "application/octet-stream",
    })
  )
  await page.route("https://cdn.jsdelivr.net/**", (route) => route.abort())
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto(
    "/harness.html?theme=dark&locale=en&frame=live&fixed=1&readback=1"
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  await page.getByRole("button", { name: "Map", exact: true }).click()
  await expect(page.locator("[data-map] canvas")).toBeVisible()
  await page.waitForFunction(() => window.__QN_MAP?.isStyleLoaded() === true)
}

function pressed(page: Page) {
  return page
    .getByRole("group", { name: "Base map" })
    .locator("[aria-pressed='true']")
}

test("the map view shows a canvas", async ({ page }) => {
  await openMap(page)
  const stage = await page.locator("[data-map]").boundingBox()
  const box = await page.locator("[data-map] canvas").boundingBox()
  expect(box?.width ?? 0).toBeGreaterThan((stage?.width ?? 0) * 0.9)
  expect(box?.height ?? 0).toBeGreaterThan((stage?.height ?? 0) * 0.9)
})

test("the base control keeps exactly one choice pressed", async ({ page }) => {
  await openMap(page)
  const group = page.getByRole("group", { name: "Base map" })
  await expect(pressed(page)).toHaveCount(1)
  await expect(group.getByRole("button", { name: "Standard" })).toHaveAttribute(
    "aria-pressed",
    "true"
  )
  await group.getByRole("button", { name: "Terrain" }).click()
  await expect(pressed(page)).toHaveCount(1)
  await expect(group.getByRole("button", { name: "Terrain" })).toHaveAttribute(
    "aria-pressed",
    "true"
  )
  await group.getByRole("button", { name: "Streets" }).click()
  await expect(pressed(page)).toHaveCount(1)
  await expect(group.getByRole("button", { name: "Streets" })).toHaveAttribute(
    "aria-pressed",
    "true"
  )
  await group.getByRole("button", { name: "Streets" }).click()
  await expect(pressed(page)).toHaveCount(1)
})

test("terrain then streets changes the active style", async ({ page }) => {
  await openMap(page)
  const group = page.getByRole("group", { name: "Base map" })
  const sourceIds = () =>
    page.evaluate(() => {
      const style = window.__QN_MAP?.getStyle()
      if (!style?.sources) {
        return []
      }
      return Object.keys(style.sources)
    })

  await group.getByRole("button", { name: "Terrain" }).click()
  await expect.poll(sourceIds).toContain("terrain")
  await expect.poll(sourceIds).not.toContain("gsi")

  await group.getByRole("button", { name: "Streets" }).click()
  await expect.poll(sourceIds).toContain("gsi")
  await expect.poll(sourceIds).not.toContain("terrain")
})

test("waves stay mounted while the map is hidden", async ({ page }) => {
  await openMap(page)
  await page.evaluate(() => {
    const map = window.__QN_MAP
    if (map) {
      map.getCanvas().dataset.token = "kept"
    }
  })
  await page.getByRole("button", { name: "Waves", exact: true }).click()
  await expect(page.locator("[data-map]")).toBeHidden()
  await expect(page.getByText("NACB BHZ")).toBeVisible()
  await expect(page.locator("[data-row]")).toHaveCount(8)
  await page.getByRole("button", { name: "Map", exact: true }).click()
  await expect(page.locator("[data-map] canvas")).toBeVisible()
  await expect(page.locator("[data-map] canvas")).toHaveAttribute(
    "data-token",
    "kept"
  )
})

test("a station hover shows its code", async ({ page }) => {
  await openMap(page)
  await page.evaluate(() => {
    window.__QN_ENGINE?.pushEvent({
      type: "stations",
      stations: [
        {
          id: { net: "TW", sta: "NACB" },
          name: "NACB",
          lat: 23.7,
          lon: 120.9,
          channels: [],
        },
      ],
    })
  })
  await page.waitForFunction(() => {
    const map = window.__QN_MAP
    if (!map?.isStyleLoaded()) {
      return false
    }
    return map.queryRenderedFeatures({ layers: ["stations"] }).length > 0
  })
  const point = await page.evaluate(() => {
    const map = window.__QN_MAP
    if (!map) {
      return null
    }
    const projected = map.project([120.9, 23.7])
    const hits = map.queryRenderedFeatures([projected.x, projected.y], {
      layers: ["stations"],
    })
    return {
      x: projected.x,
      y: projected.y,
      hits: hits.map((feature) => feature.properties?.code ?? ""),
    }
  })
  expect(point?.hits ?? [], JSON.stringify(point)).toContain("TW.NACB")
  if (!point) {
    return
  }
  await page.locator("[data-map] canvas").hover({
    position: { x: point.x, y: point.y },
  })
  await expect(page.getByRole("tooltip")).toHaveText("TW.NACB")
})

function quake(
  id: string,
  lat: number,
  lon: number,
  magnitude: number | null,
  time: number,
  place: string
) {
  return {
    id,
    time,
    lat,
    lon,
    depth_km: magnitude === null ? null : 10,
    magnitude,
    mag_type: magnitude === null ? null : "mb",
    place,
  }
}

async function publishCatalog(
  page: Page,
  items: ReturnType<typeof quake>[]
) {
  await page.evaluate((body) => {
    window.__QN_ENGINE?.pushEvent({
      type: "catalog",
      catalog: {
        state: "ready",
        items: body,
        fetched_at: body[0]?.time ?? null,
        message: null,
      },
    })
  }, items)
}

test("catalogue earthquakes sit under the stations and the origin", async ({
  page,
}) => {
  await openMap(page)
  await publishCatalog(page, [
    quake("bad", Number.NaN, 121, 4, EARLY, "nowhere"),
    quake("none", 22.4, 122.2, null, EARLY + 86_400, "Taitung, Taiwan"),
    quake("hualien", 24.2, 121.6, 4.2, EARLY, "Hualien, Taiwan"),
  ])
  await expect
    .poll(
      () =>
        page.evaluate(() => {
          const map = window.__QN_MAP
          if (!map?.isStyleLoaded()) {
            return "loading"
          }
          const ids = map.getStyle()?.layers.map((layer) => layer.id) ?? []
          const seen = new Map<
            string,
            { id: string; magnitude: unknown; radius: number; lon: number; lat: number }
          >()
          for (const feature of map.querySourceFeatures("catalog")) {
            const id = feature.properties?.id
            if (typeof id !== "string" || seen.has(id)) {
              continue
            }
            const radius = Number(feature.properties?.radius)
            const coordinates =
              feature.geometry.type === "Point" ? feature.geometry.coordinates : []
            seen.set(id, {
              id,
              magnitude: feature.properties?.magnitude ?? null,
              radius: Math.round(radius * 100) / 100,
              lon: Math.round(Number(coordinates[0]) * 1000) / 1000,
              lat: Math.round(Number(coordinates[1]) * 1000) / 1000,
            })
          }
          const features = [...seen.values()].sort((a, b) =>
            a.id < b.id ? -1 : 1
          )
          return JSON.stringify({ order: ids.slice(-3), features })
        }),
      { timeout: 15_000 }
    )
    .toBe(
      JSON.stringify({
        order: ["catalog", "stations", "origin"],
        features: [
          {
            id: "hualien",
            magnitude: 4.2,
            radius: 7.6,
            lon: 121.6,
            lat: 24.2,
          },
          {
            id: "none",
            magnitude: null,
            radius: 4,
            lon: 122.2,
            lat: 22.4,
          },
        ],
      })
    )
})

test("hovering a catalogue earthquake shows its magnitude, time, and place", async ({
  page,
}) => {
  await openMap(page)
  await publishCatalog(page, [
    quake("hualien", 24.2, 121.6, 4.2, EARLY, "Hualien, Taiwan"),
    quake("taitung", 22.6, 121.1, null, EARLY + 86_400, "Taitung, Taiwan"),
  ])
  const point = await catalogPoint(page, "hualien", 121.6, 24.2)
  await page.locator("[data-map] canvas").hover({
    position: { x: point.x, y: point.y },
  })
  await expect(page.getByRole("tooltip")).toHaveText(
    "M4.2 \u00b7 2024-02-29 08:00:00 \u00b7 Hualien, Taiwan"
  )
  const cursor = await page
    .locator("[data-map] canvas")
    .evaluate((node) => getComputedStyle(node).cursor)
  expect(cursor).toBe("pointer")

  const quiet = await catalogPoint(page, "taitung", 121.1, 22.6)
  await page.locator("[data-map] canvas").hover({
    position: { x: quiet.x, y: quiet.y },
  })
  await expect(page.getByRole("tooltip")).toHaveText(
    "\u2014 \u00b7 2024-03-01 08:00:00 \u00b7 Taitung, Taiwan"
  )
})

test("clicking a catalogue earthquake analyzes it and shows the waves", async ({
  page,
}) => {
  await openMap(page)
  await publishCatalog(page, [
    quake("hualien", 24.2, 121.6, 4.2, EARLY, "Hualien, Taiwan"),
  ])
  const point = await catalogPoint(page, "hualien", 121.6, 24.2)
  await page.locator("[data-map] canvas").click({
    position: { x: point.x, y: point.y },
  })
  await expect
    .poll(
      () =>
        page.evaluate(() => {
          const command = window.__QN_ENGINE?.events.find(
            (item) => item.type === "analyze_catalog_event"
          )
          if (!command || command.type !== "analyze_catalog_event") {
            return "missing"
          }
          const names = command.channels
            .map(
              (channel) =>
                `${channel.net}.${channel.sta}.${channel.loc}.${channel.cha}`
            )
            .join(",")
          return `${command.id} ${names}`
        }),
      { timeout: 15_000 }
    )
    .toBe(`hualien ${WAVE_CHANNELS}`)
  await expect(page.getByRole("button", { name: "Waves", exact: true })).toHaveAttribute(
    "aria-pressed",
    "true"
  )
  await expect(page.locator("[data-map]")).toBeHidden()
  await expect(page.locator("[data-plot]")).toBeVisible()
})

test("a catalogue earthquake does nothing while there are no rows", async ({
  page,
}) => {
  await page.route("https://static.lb.exptech.dev/**", (route) =>
    route.fulfill({
      status: 200,
      body: "",
      contentType: "application/octet-stream",
    })
  )
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto(
    "/harness.html?theme=dark&locale=en&frame=live&fixed=1&readback=1&rows=0"
  )
  await expect(page.locator("[data-waves-empty]")).toBeVisible({
    timeout: 15_000,
  })
  await page.getByRole("button", { name: "Map", exact: true }).click()
  await expect(page.locator("[data-map] canvas")).toBeVisible()
  await page.waitForFunction(() => window.__QN_MAP?.isStyleLoaded() === true)
  await publishCatalog(page, [
    quake("hualien", 24.2, 121.6, 4.2, EARLY, "Hualien, Taiwan"),
  ])
  const point = await catalogPoint(page, "hualien", 121.6, 24.2)
  await page.locator("[data-map] canvas").hover({
    position: { x: point.x, y: point.y },
  })
  await expect(page.getByRole("tooltip")).toBeVisible()
  const cursor = await page
    .locator("[data-map] canvas")
    .evaluate((node) => getComputedStyle(node).cursor)
  expect(cursor).not.toBe("pointer")
  await page.locator("[data-map] canvas").click({
    position: { x: point.x, y: point.y },
  })
  await expect
    .poll(
      () =>
        page.evaluate(
          () =>
            window.__QN_ENGINE?.events.filter(
              (item) => item.type === "analyze_catalog_event"
            ).length ?? 0
        ),
      { timeout: 15_000 }
    )
    .toBe(0)
  await expect(page.getByRole("button", { name: "Map", exact: true })).toHaveAttribute(
    "aria-pressed",
    "true"
  )
})

test("station codes are shown beside the dots and follow the station list", async ({
  page,
}) => {
  await openMap(page)
  await page.evaluate(() => {
    window.__QN_ENGINE?.pushEvent({
      type: "stations",
      stations: [
        {
          id: { net: "TW", sta: "NACB" },
          name: "Nanao",
          lat: 23.7,
          lon: 120.9,
          channels: [],
        },
      ],
    })
  })
  const nacb = page.locator("[data-station-code='TW.NACB']")
  await expect(nacb).toBeVisible()
  await expect(nacb).toHaveText("TW.NACB")
  await page.evaluate(() => {
    window.__QN_ENGINE?.pushEvent({
      type: "stations",
      stations: [
        {
          id: { net: "TW", sta: "YHNB" },
          name: "Yilan",
          lat: 24.67,
          lon: 121.76,
          channels: [],
        },
      ],
    })
  })
  await expect(page.locator("[data-station-code='TW.NACB']")).toHaveCount(0)
  await expect(page.locator("[data-station-code='TW.YHNB']")).toHaveText("TW.YHNB")
})

test("waves with no rows show how to add a channel", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto(
    "/harness.html?theme=dark&locale=en&frame=live&fixed=1&rows=0"
  )
  const message = page.locator("[data-waves-empty]")
  await expect(message).toHaveText("Add a channel with + in Sources")
  const plot = await page.locator("[data-plot]").boundingBox()
  const box = await message.boundingBox()
  if (!plot || !box) {
    throw new Error("missing plot")
  }
  const centerX = box.x + box.width / 2
  const centerY = box.y + box.height / 2
  expect(centerX).toBeGreaterThan(plot.x + plot.width * 0.35)
  expect(centerX).toBeLessThan(plot.x + plot.width * 0.65)
  expect(centerY).toBeGreaterThan(plot.y + plot.height * 0.35)
  expect(centerY).toBeLessThan(plot.y + plot.height * 0.65)
})

async function catalogPoint(page: Page, id: string, lon: number, lat: number) {
  await page.waitForFunction(
    ({ id, lon, lat }) => {
      const map = window.__QN_MAP
      if (!map?.isStyleLoaded()) {
        return false
      }
      const projected = map.project([lon, lat])
      return map
        .queryRenderedFeatures([projected.x, projected.y], {
          layers: ["catalog"],
        })
        .some((feature) => feature.properties?.id === id)
    },
    { id, lon, lat }
  )
  const point = await page.evaluate(
    ({ lon, lat }) => {
      const projected = window.__QN_MAP?.project([lon, lat])
      if (!projected) {
        return null
      }
      return { x: projected.x, y: projected.y }
    },
    { lon, lat }
  )
  if (!point) {
    throw new Error("missing catalogue point")
  }
  return point
}

const sampleStations = [
  {
    id: { net: "TW", sta: "TATO" },
    name: "Taipei",
    lat: 25.02,
    lon: 121.52,
    channels: [],
  },
  {
    id: { net: "TW", sta: "TCU" },
    name: "Taichung",
    lat: 24.15,
    lon: 120.68,
    channels: [],
  },
  {
    id: { net: "TW", sta: "KAU" },
    name: "Kaohsiung",
    lat: 22.63,
    lon: 120.3,
    channels: [],
  },
]

for (const item of [
  { width: 1280, height: 800, theme: "dark" },
  { width: 1280, height: 800, theme: "light" },
  { width: 1920, height: 1080, theme: "dark" },
  { width: 1920, height: 1080, theme: "light" },
]) {
  test(`map layout holds at ${item.width} ${item.theme}`, async ({ page }) => {
    mkdirSync(shots, { recursive: true })
    await page.route("https://static.lb.exptech.dev/**", (route) =>
      route.fulfill({
        status: 200,
        body: "",
        contentType: "application/octet-stream",
      })
    )
    await page.setViewportSize({ width: item.width, height: item.height })
    await page.goto(
      `/harness.html?theme=${item.theme}&locale=en&frame=live&fixed=1`
    )
    await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
    await page.getByRole("button", { name: "Map", exact: true }).click()
    await expect(page.locator("[data-map] canvas")).toBeVisible()
    await page.evaluate((stations) => {
      window.__QN_ENGINE?.pushEvent({ type: "stations", stations })
      window.__QN_ENGINE?.pushEvent({
        type: "catalog",
        catalog: {
          state: "ready",
          items: [
            {
              id: "hualien",
              time: 1_709_164_800,
              lat: 23.9,
              lon: 121.7,
              depth_km: 12,
              magnitude: 5.4,
              mag_type: "mb",
              place: "Hualien, Taiwan",
            },
          ],
          fetched_at: 1_709_164_800,
          message: null,
        },
      })
    }, sampleStations)
    await expect(page.locator("[data-station-code]")).toHaveCount(3)
    await page.waitForFunction(() => {
      const map = window.__QN_MAP
      if (!map?.isStyleLoaded()) {
        return false
      }
      const stations = map.queryRenderedFeatures({ layers: ["stations"] }).length
      const quakes = map.queryRenderedFeatures({ layers: ["catalog"] }).length
      return stations >= 3 && quakes >= 1
    })
    await page.screenshot({
      path: `${shots}/${item.width}-${item.theme}.png`,
    })
    await assertLayout(page)
  })
}

for (const item of [
  { width: 1280, height: 800, theme: "dark" },
  { width: 1280, height: 800, theme: "light" },
  { width: 1920, height: 1080, theme: "dark" },
  { width: 1920, height: 1080, theme: "light" },
]) {
  test(`empty waves fit ${item.width} ${item.theme}`, async ({ page }) => {
    mkdirSync(emptyShots, { recursive: true })
    await page.setViewportSize({ width: item.width, height: item.height })
    await page.goto(
      `/harness.html?theme=${item.theme}&locale=en&frame=live&fixed=1&rows=0`
    )
    await expect(page.locator("[data-waves-empty]")).toHaveText(
      "Add a channel with + in Sources"
    )
    await page.screenshot({
      path: `${emptyShots}/${item.width}-${item.theme}.png`,
    })
    await assertLayout(page)
  })
}
