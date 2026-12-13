import { mkdirSync, writeFileSync } from "node:fs"

import { expect, test } from "@playwright/test"

import { blockExternal, leftTab, topTab } from "../helpers-shell.ts"

// Walks the v2 workbench against the real engine (QN_REAL: the URL of a
// desktop bridge streaming live EarthScope data) and saves a screenshot per
// step. It asserts little on purpose: the screenshots are what a person
// reads. ExpTech map tiles stay blocked, so the map shows its overlays on an
// empty basemap.
const shots = process.env.QN_SHOTS_DIR ?? "test-results/shots/audit"

test("walk through every pane on real data", async ({ page }) => {
  test.setTimeout(1_200_000)
  const bridge = process.env.QN_REAL
  if (!bridge) {
    throw new Error("QN_REAL is not set")
  }
  mkdirSync(shots, { recursive: true })
  const log: string[] = []
  page.on("pageerror", (error) => log.push(`pageerror: ${String(error)}`))
  page.on("console", (message) => {
    if (message.type() === "error" || message.type() === "warning") {
      log.push(`${message.type()}: ${message.text()}`)
    }
  })
  let step = 0
  const shot = async (name: string) => {
    step += 1
    await page.screenshot({
      path: `${shots}/${String(step).padStart(2, "0")}-${name}.png`,
    })
    writeFileSync(`${shots}/console.txt`, log.join("\n"))
  }
  const wait = (ms: number) => page.waitForTimeout(ms)

  // Every job-bar text the page shows, however briefly.
  await page.addInitScript(() => {
    const seen: string[] = []
    Object.assign(window, { __jobLog: seen })
    const sample = () => {
      const stage =
        document.querySelector("[data-job-stage]")?.textContent ?? ""
      const count =
        document.querySelector("[data-job-count]")?.textContent ?? ""
      const text = `${stage} ${count}`.trim()
      if (text !== "" && seen.at(-1) !== text) {
        seen.push(text)
      }
      requestAnimationFrame(sample)
    }
    requestAnimationFrame(sample)
  })
  await blockExternal(page)
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.goto(
    `/harness.html?bridge=${encodeURIComponent(bridge)}&locale=zh-TW&theme=dark&readback=1`
  )
  await wait(3_000)
  await shot("first-seconds")
  const rows = page.locator("[data-row]")
  await expect(rows).toHaveCount(8, { timeout: 120_000 })
  await wait(45_000)
  await shot("waves-live")

  // Row view kinds from the row menu (檢視 ▸), then back to waves with keys.
  const kinds = ["spectrogram", "spectra", "particle_motion"] as const
  for (const [index, kind] of kinds.entries()) {
    await rows.nth(index + 1).click({ button: "right" })
    const menu = page.locator("[data-row-menu]")
    await expect(menu).toBeVisible()
    if (index === 0) {
      await shot("row-menu")
    }
    await menu.locator("[data-menu=view]").hover()
    await page.locator(`[data-kind=${kind}]`).click()
    await wait(index === 1 ? 4_000 : 8_000)
  }
  await shot("rows-mixed")
  await rows.first().click()
  await page.keyboard.press("ControlOrMeta+a")
  await page.keyboard.press("w")
  await page.keyboard.press("Escape")
  await wait(2_000)

  await expect(page.locator("[data-heli]")).toBeVisible()
  await wait(90_000)
  await shot("helicorder")

  await topTab(page, "map").click()
  await wait(6_000)
  await shot("map")
  await topTab(page, "helicorder").click()
  await wait(1_000)

  await leftTab(page, "channels").click()
  await wait(1_000)
  await shot("channels")
  await leftTab(page, "log").click()
  await wait(500)
  await shot("log")
  await leftTab(page, "events").click()
  await wait(4_000)
  await shot("events")

  const quakes = page.locator("[data-catalog]")
  if ((await quakes.count()) > 0) {
    await quakes.first().click()
    const discard = page.locator("[data-confirm=discard]")
    if ((await discard.count()) > 0) {
      await discard.click()
    }
    await wait(15_000)
    await shot("catalog-event")
    const auto = page.locator("[data-action=autopick]")
    if (await auto.isEnabled()) {
      await auto.click()
      await wait(300)
      await shot("during-autopick-early")
      await wait(900)
      await shot("during-autopick-mid")
      await expect(page.locator("[data-job-bar]")).toHaveCount(0, {
        timeout: 180_000,
      })
      await wait(5_000)
      await shot("after-autopick")
    }
    const locate = page.locator("[data-action=locate]")
    if (await locate.isEnabled()) {
      await locate.click()
      await wait(10_000)
      await shot("after-locate")
    }
    const magnitude = page.locator("[data-action=magnitude]")
    if (await magnitude.isEnabled()) {
      await magnitude.click()
      await wait(15_000)
      await shot("after-magnitude")
    }
    // The bridge saves into a temporary event folder, never ~/Documents.
    await page.keyboard.press("ControlOrMeta+s")
    await wait(2_000)
    await shot("saved")
    await page.keyboard.press("ControlOrMeta+n")
    const confirm = page.locator("[data-confirm=discard]")
    if ((await confirm.count()) > 0) {
      await confirm.click()
    }
    await wait(2_000)
    await shot("new-event")
  } else {
    await shot("catalog-empty")
  }

  await page.locator("[data-open=settings]").click()
  await wait(800)
  await shot("settings")
  await page.keyboard.press("Escape")
  await page.keyboard.press("?")
  await wait(500)
  await shot("shortcuts")
  await page.keyboard.press("Escape")
  const jobs = await page.evaluate(
    () => (window as unknown as { __jobLog: string[] }).__jobLog
  )
  writeFileSync(`${shots}/jobs.txt`, jobs.join("\n"))
})
