import { mkdirSync, writeFileSync } from "node:fs"

import { expect, test } from "@playwright/test"

// Walks the whole app against the real engine and saves a screenshot per step.
// It asserts little on purpose: the screenshots are what a person reads.
const shots = process.env.QN_SHOTS_DIR ?? "test-results/shots/audit"

test("walk through every view on real data", async ({ page }) => {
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
      const stage = document.querySelector("[data-job-stage]")?.textContent ?? ""
      const count = document.querySelector("[data-job-count]")?.textContent ?? ""
      const text = `${stage} ${count}`.trim()
      if (text !== "" && seen.at(-1) !== text) {
        seen.push(text)
      }
      requestAnimationFrame(sample)
    }
    requestAnimationFrame(sample)
  })
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.goto(
    `/harness.html?bridge=${encodeURIComponent(bridge)}&locale=zh-TW&theme=dark&readback=1&hint=1`
  )
  await wait(3_000)
  await shot("first-seconds")
  await expect(page.locator("[data-row]")).toHaveCount(8, { timeout: 120_000 })
  await wait(45_000)
  await shot("waves-live")

  await page.locator("[data-row]").nth(1).click({ button: "right" })
  await wait(400)
  await shot("row-menu")
  await page.locator("[data-row-menu] [data-kind=spectrogram]").click()
  await wait(8_000)
  await shot("row-spectrogram")
  await page.locator("[data-row]").nth(2).click({ button: "right" })
  await page.locator("[data-row-menu] [data-kind=spectra]").click()
  await wait(4_000)
  await page.locator("[data-row]").nth(3).click({ button: "right" })
  await page.locator("[data-row-menu] [data-kind=particle_motion]").click()
  await wait(8_000)
  await shot("rows-mixed")
  await page.keyboard.press(",")
  await wait(2_000)

  await page.getByRole("button", { name: "連續記錄圖", exact: true }).click()
  await wait(90_000)
  await shot("helicorder")

  await page.getByRole("button", { name: "地圖", exact: true }).click()
  await wait(6_000)
  await shot("map")
  await page.getByRole("button", { name: "波形", exact: true }).click()
  await wait(1_000)

  await page.locator("[data-tab=stations]").click()
  await wait(1_000)
  await shot("sources")
  await page.locator("[data-tab=log]").click()
  await wait(500)
  await shot("log")
  await page.locator("[data-tab=catalog]").click()
  await wait(4_000)
  await shot("catalog")

  const rows = page.locator("[data-catalog]")
  if ((await rows.count()) > 0) {
    await rows.first().click()
    await wait(15_000)
    await shot("analyze-catalog-event")
    const openStep = async (id: string) => {
      const step = page.locator(`[data-step=${id}]`)
      if ((await step.count()) === 0) {
        return
      }
      if ((await step.getAttribute("data-step-open")) !== "true") {
        await page.locator(`[data-step-header=${id}]`).click()
      }
    }
    await openStep("pick")
    const auto = page.getByRole("button", { name: "自動挑選", exact: true })
    if (await auto.isEnabled()) {
      await auto.click()
      await wait(300)
      await shot("during-autopick-early")
      await wait(900)
      await shot("during-autopick-mid")
      await expect
        .poll(() => page.locator("[data-pick-row]").count(), { timeout: 180_000 })
        .toBeGreaterThanOrEqual(0)
      await wait(40_000)
      await openStep("pick")
      await shot("after-autopick")
    }
    await openStep("locate")
    const locate = page.getByRole("button", { name: "定位", exact: true })
    if (await locate.isEnabled()) {
      await locate.click()
      await wait(10_000)
      await shot("after-locate")
    }
    await openStep("magnitude")
    const magnitude = page.getByRole("button", { name: "計算規模", exact: true })
    if (await magnitude.isEnabled()) {
      await magnitude.click()
      await wait(15_000)
      await shot("after-magnitude")
    }
    await page.getByRole("button", { name: "關閉事件", exact: true }).click()
    await wait(2_000)
    await shot("back-to-monitor")
  } else {
    await shot("catalog-empty")
  }

  await page.getByRole("button", { name: "分析", exact: true }).click()
  await wait(5_000)
  await shot("analyze-from-top-bar")
  await page.getByRole("button", { name: "監看", exact: true }).click()
  await wait(1_000)

  await page.locator("header button").last().click()
  await wait(800)
  await shot("settings")
  const jobs = await page.evaluate(
    () => (window as unknown as { __jobLog: string[] }).__jobLog
  )
  writeFileSync(`${shots}/jobs.txt`, jobs.join("\n"))
})
