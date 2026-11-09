import { expect, test, type Page } from "@playwright/test"

import { assertLayout } from "./overlap.ts"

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

for (const item of [
  { width: 1280, height: 800, theme: "dark" },
  { width: 1280, height: 800, theme: "light" },
  { width: 1920, height: 1080, theme: "dark" },
  { width: 1920, height: 1080, theme: "light" },
]) {
  test(`map layout holds at ${item.width} ${item.theme}`, async ({ page }) => {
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
    await assertLayout(page)
  })
}
