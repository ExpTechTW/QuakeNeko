import { mkdirSync } from "node:fs"

import { expect, test, type Locator, type Page } from "@playwright/test"

import type {
  ConfigCommand,
  DiscordSettings,
  MockEngine,
} from "../src/engine/client.ts"
import { keepStoreAcrossReloads, storedSettings } from "./helpers-prefs.ts"
import {
  assertShellLayout,
  LOCALES,
  modal,
  openShell,
  SHOTS,
  waitReady,
} from "./helpers-shell.ts"

// Settings → Discord 通知: the webhooks the live monitor's automatic reports
// go to (`ConfigView.discord`). The mock engine validates the section as the
// engine does and answers `discord_test` without any network: a URL whose
// token is `ok` succeeds, any other fails as a wrong token does.

const shots = `${SHOTS}/discord`

const OK = "https://discord.com/api/webhooks/123456789012345678/ok"
const WRONG_TOKEN = "Zx9-wrong_token"
const WRONG = `https://discord.com/api/webhooks/223456789012345678/${WRONG_TOKEN}`

/** Opens Settings on Discord 通知. `?` opens the dialog on 快捷鍵. */
async function openDiscordSettings(page: Page): Promise<Locator> {
  await page.keyboard.press("?")
  const settings = modal(page, "settings")
  await expect(settings).toBeVisible()
  const tab = settings.locator("[data-settings-tab=discord]")
  await tab.click()
  await expect(settings.locator("[data-settings-pane]")).toHaveAttribute(
    "data-settings-pane",
    "discord"
  )
  return settings
}

function webhook(settings: Locator, index: number): Locator {
  return settings.locator(`[data-discord-webhook="${index}"]`)
}

function field(row: Locator, name: string): Locator {
  return row.locator(`[data-discord-field=${name}]`)
}

async function storedDiscord(page: Page): Promise<DiscordSettings> {
  return (await storedSettings(page)).discord
}

/** The `discord_test` commands the page sent, without their type. */
async function testsSent(page: Page): Promise<unknown[]> {
  return page.evaluate(() =>
    (window.__QN_ENGINE as MockEngine).configCommands.flatMap(
      (cmd: ConfigCommand) => {
        if (cmd.type !== "discord_test") {
          return []
        }
        const { type: _type, ...target } = cmd
        return [target]
      }
    )
  )
}

/** A store with these webhooks, as an earlier session left it. */
function seeded(webhooks: { label: string; url: string }[]) {
  return {
    config: [
      {
        type: "set" as const,
        section: "discord" as const,
        patch: { webhooks },
      },
    ],
  }
}

/** `assertShellLayout` with the settings pane judged as the scroll region it is. */
async function assertSettingsLayout(page: Page) {
  await page.evaluate(() =>
    document
      .querySelector<HTMLElement>("[data-settings-pane]")
      ?.setAttribute("data-scroll", "")
  )
  try {
    await assertShellLayout(page)
  } finally {
    await page.evaluate(() =>
      document
        .querySelector<HTMLElement>("[data-settings-pane]")
        ?.removeAttribute("data-scroll")
    )
  }
}

test("adds, edits and removes webhooks; every change reaches the store", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  const settings = await openDiscordSettings(page)
  await expect(settings.locator("[data-settings-tab=discord]")).toHaveText(
    "Discord 通知"
  )
  await expect(settings.locator("[data-discord-empty]")).toHaveText(
    "尚未設定 webhook"
  )
  await expect(settings.locator("[data-discord-count]")).toHaveText("0/5")
  await expect(settings.locator("[data-discord-secret]")).toHaveText(
    "Webhook URL 是機密：只儲存在這台電腦，不會包含在設定匯出檔中。"
  )

  // A new row: its URL field takes the focus, masked like a password.
  await settings.locator("[data-discord-add]").click()
  const first = webhook(settings, 0)
  const url = field(first, "url")
  await expect(url).toBeFocused()
  await expect(url).toHaveAttribute("type", "password")
  await expect(field(first, "min_magnitude")).toHaveValue("3.0")
  await url.fill(OK)
  await url.press("Enter")
  await field(first, "label").fill("主頻道")
  await field(first, "label").blur()
  await expect
    .poll(() => storedDiscord(page))
    .toEqual({
      webhooks: [{ label: "主頻道", url: OK, enabled: true, min_magnitude: 3 }],
      update_mode: "new",
      image_theme: "dark",
    })

  // The reveal toggle shows the URL and masks it again.
  const reveal = first.locator("[data-discord-reveal]")
  await expect(reveal).toHaveAttribute("aria-label", "顯示 URL")
  await reveal.click()
  await expect(url).toHaveAttribute("type", "text")
  await expect(reveal).toHaveAttribute("aria-pressed", "true")
  await reveal.click()
  await expect(url).toHaveAttribute("type", "password")

  // Threshold on Enter; the switch at once.
  await field(first, "min_magnitude").fill("4.5")
  await field(first, "min_magnitude").press("Enter")
  await expect
    .poll(async () => (await storedDiscord(page)).webhooks[0]?.min_magnitude)
    .toBe(4.5)
  const enabled = field(first, "enabled")
  await expect(enabled).toHaveAttribute("aria-checked", "true")
  await enabled.click()
  await expect(enabled).toHaveAttribute("aria-checked", "false")
  await expect
    .poll(async () => (await storedDiscord(page)).webhooks[0]?.enabled)
    .toBe(false)

  // A second webhook, then the first one goes.
  await settings.locator("[data-discord-add]").click()
  await field(webhook(settings, 1), "url").fill(WRONG)
  await field(webhook(settings, 1), "url").press("Enter")
  await expect
    .poll(async () => (await storedDiscord(page)).webhooks.length)
    .toBe(2)
  await first.locator("[data-discord-delete]").click()
  await expect(settings.locator("[data-discord-webhook]")).toHaveCount(1)
  await expect
    .poll(async () => (await storedDiscord(page)).webhooks)
    .toEqual([{ label: "", url: WRONG, enabled: true, min_magnitude: 3 }])
  await expect(field(webhook(settings, 0), "url")).toHaveValue(WRONG)

  // The two choices save at once.
  const editMode = settings.locator("[data-discord-mode=edit]")
  await editMode.click()
  await expect(editMode).toHaveAttribute("aria-pressed", "true")
  await expect(editMode).toContainText("編輯同一則訊息")
  await expect(settings.locator("[data-discord-mode=new]")).toContainText(
    "每報發新訊息"
  )
  await settings.locator("[data-discord-theme=light]").click()
  await expect
    .poll(async () => {
      const { update_mode, image_theme } = await storedDiscord(page)
      return { update_mode, image_theme }
    })
    .toEqual({ update_mode: "edit", image_theme: "light" })

  // At most five rows: 新增 webhook stops there.
  const add = settings.locator("[data-discord-add]")
  for (let i = 0; i < 4; i += 1) {
    await add.click()
  }
  await expect(settings.locator("[data-discord-webhook]")).toHaveCount(5)
  await expect(settings.locator("[data-discord-count]")).toHaveText("5/5")
  await expect(add).toBeDisabled()
  await expect(add).toHaveAttribute("title", "最多 5 個 webhook")
  await webhook(settings, 4).locator("[data-discord-delete]").click()
  await expect(add).toBeEnabled()
  // Rows without a URL were never sent.
  expect((await storedDiscord(page)).webhooks).toHaveLength(1)
  await assertSettingsLayout(page)
})

test("a refused field shows the engine's error where its path points; the rest still saves", async ({
  page,
}) => {
  await openShell(page, {
    locale: "zh-TW",
    store: seeded([{ label: "主頻道", url: OK }]),
  })
  const settings = await openDiscordSettings(page)
  const first = webhook(settings, 0)
  await expect(field(first, "label")).toHaveValue("主頻道")

  await settings.locator("[data-discord-add]").click()
  const second = webhook(settings, 1)
  const url = field(second, "url")
  await url.fill("https://example.com/hook")
  await url.press("Enter")
  const urlError = second.locator("[data-discord-error-for=url]")
  await expect(urlError).toHaveText(
    "不是 Discord webhook URL（https://discord.com/api/webhooks/…）"
  )
  await expect(urlError).toHaveAttribute("data-discord-error-kind", "url")
  await expect(url).toHaveAttribute("aria-invalid", "true")
  await expect(first.locator("[data-discord-error-for]")).toHaveCount(0)

  // Another row's change saves while this one is refused.
  await field(first, "enabled").click()
  await expect
    .poll(async () => (await storedDiscord(page)).webhooks)
    .toEqual([{ label: "主頻道", url: OK, enabled: false, min_magnitude: 3 }])
  await expect(urlError).toBeVisible()

  // The same webhook twice is a duplicate.
  await url.fill(OK)
  await url.press("Enter")
  await expect(urlError).toHaveAttribute("data-discord-error-kind", "duplicate")
  await expect(urlError).toHaveText("這個 webhook 已經在清單中")

  // Fixed: the error goes and the webhook is stored.
  await url.fill(WRONG)
  await url.press("Enter")
  await expect(second.locator("[data-discord-error-for]")).toHaveCount(0)
  await expect
    .poll(async () => (await storedDiscord(page)).webhooks.length)
    .toBe(2)

  // A threshold out of the engine's range.
  const magnitude = field(second, "min_magnitude")
  await magnitude.fill("11")
  await magnitude.press("Enter")
  const magnitudeError = second.locator(
    "[data-discord-error-for=min_magnitude]"
  )
  await expect(magnitudeError).toHaveText("規模門檻須介於 -5 到 10")
  await expect(magnitudeError).toHaveAttribute(
    "title",
    "must be between -5 and 10, got 11"
  )
  await expect(magnitude).toHaveAttribute("aria-invalid", "true")
  expect((await storedDiscord(page)).webhooks[1]?.min_magnitude).toBe(3)
  await assertSettingsLayout(page)
})

test("測試 is busy while the engine works, then shows success or the engine's text", async ({
  page,
}) => {
  await openShell(page, {
    locale: "zh-TW",
    store: seeded([
      { label: "主頻道", url: OK },
      { label: "備援", url: WRONG },
    ]),
  })
  await page.evaluate(() => {
    ;(window.__QN_ENGINE as MockEngine).discordTestDelayMs = 800
  })
  const settings = await openDiscordSettings(page)

  const first = webhook(settings, 0)
  const test1 = first.locator("[data-discord-test]")
  await test1.click()
  await expect(test1).toBeDisabled()
  await expect(test1).toHaveAttribute("aria-busy", "true")
  await expect(first.locator("[data-discord-test-result=busy]")).toHaveText(
    "正在傳送測試訊息，最多可能需要 90 秒"
  )
  await expect(first.locator("[data-discord-test-result=ok]")).toHaveText(
    "已送出測試訊息，請到 Discord 頻道確認"
  )
  await expect(test1).toBeEnabled()

  const second = webhook(settings, 1)
  await second.locator("[data-discord-test]").click()
  await expect(second.locator("[data-discord-test-result=busy]")).toBeVisible()
  const failed = second.locator("[data-discord-test-result=error]")
  await expect(failed).toHaveText(
    "Discord answered 401 Invalid Webhook Token for webhook …/webhooks/223456789012345678/****: it does not exist or the URL is wrong"
  )
  await expect(failed).not.toContainText(WRONG_TOKEN)

  // A URL typed and not saved yet is tested as typed.
  await settings.locator("[data-discord-add]").click()
  const third = webhook(settings, 2)
  await expect(third.locator("[data-discord-test]")).toBeDisabled()
  await field(third, "url").fill("https://example.com/hook")
  await third.locator("[data-discord-test]").click()
  await expect(third.locator("[data-discord-test-result=error]")).toContainText(
    "the webhook URL must be a Discord webhook URL"
  )
  expect(await testsSent(page)).toEqual([
    { index: 0 },
    { index: 1 },
    { url: "https://example.com/hook" },
  ])
})

test("webhooks and the two choices outlive a reload", async ({ page }) => {
  mkdirSync(shots, { recursive: true })
  await keepStoreAcrossReloads(page)
  await openShell(page, { locale: "zh-TW" })
  let settings = await openDiscordSettings(page)
  const add = settings.locator("[data-discord-add]")
  for (const [i, label, url, magnitude] of [
    [0, "主頻道", OK, "4.5"],
    [1, "備援頻道", WRONG, "5.0"],
  ] as const) {
    await add.click()
    const row = webhook(settings, i)
    await field(row, "url").fill(url)
    await field(row, "label").fill(label)
    await field(row, "min_magnitude").fill(magnitude)
    await field(row, "min_magnitude").press("Enter")
  }
  await field(webhook(settings, 1), "enabled").click()
  await settings.locator("[data-discord-mode=edit]").click()
  await settings.locator("[data-discord-theme=light]").click()
  await expect
    .poll(() => storedDiscord(page))
    .toEqual({
      webhooks: [
        { label: "主頻道", url: OK, enabled: true, min_magnitude: 4.5 },
        { label: "備援頻道", url: WRONG, enabled: false, min_magnitude: 5 },
      ],
      update_mode: "edit",
      image_theme: "light",
    })

  await page.reload()
  await waitReady(page)
  settings = await openDiscordSettings(page)
  await expect(settings.locator("[data-discord-webhook]")).toHaveCount(2)
  const first = webhook(settings, 0)
  const second = webhook(settings, 1)
  await expect(field(first, "label")).toHaveValue("主頻道")
  await expect(field(first, "url")).toHaveValue(OK)
  await expect(field(first, "url")).toHaveAttribute("type", "password")
  await expect(field(first, "min_magnitude")).toHaveValue("4.5")
  await expect(field(first, "enabled")).toHaveAttribute("aria-checked", "true")
  await expect(field(second, "label")).toHaveValue("備援頻道")
  await expect(field(second, "min_magnitude")).toHaveValue("5.0")
  await expect(field(second, "enabled")).toHaveAttribute(
    "aria-checked",
    "false"
  )
  await expect(settings.locator("[data-discord-mode=edit]")).toHaveAttribute(
    "aria-pressed",
    "true"
  )
  await expect(settings.locator("[data-discord-theme=light]")).toHaveAttribute(
    "aria-pressed",
    "true"
  )

  // The section as the user sees it: one test sent, one field refused.
  await first.locator("[data-discord-test]").click()
  await expect(first.locator("[data-discord-test-result=ok]")).toBeVisible()
  await field(second, "min_magnitude").fill("12")
  await field(second, "min_magnitude").press("Enter")
  await expect(
    second.locator("[data-discord-error-for=min_magnitude]")
  ).toBeVisible()
  await assertSettingsLayout(page)
  await page.screenshot({ path: `${shots}/discord-settings.png` })
})

for (const locale of LOCALES) {
  test(`the section fits a narrow window in ${locale}`, async ({ page }) => {
    mkdirSync(shots, { recursive: true })
    await openShell(page, {
      locale,
      theme: "light",
      width: 900,
      height: 700,
      store: seeded([
        { label: "x".repeat(40), url: OK },
        { label: "", url: WRONG },
      ]),
    })
    const settings = await openDiscordSettings(page)
    const first = webhook(settings, 0)
    await first.locator("[data-discord-test]").click()
    await expect(first.locator("[data-discord-test-result=ok]")).toBeVisible()
    const second = webhook(settings, 1)
    await field(second, "url").fill("https://example.com/hook")
    await field(second, "url").press("Enter")
    await expect(second.locator("[data-discord-error-for=url]")).toBeVisible()
    await assertSettingsLayout(page)
    // A form tab: it stops at the forms' readable width.
    const box = await settings.locator("[data-discord-settings]").boundingBox()
    expect(box?.width ?? Infinity).toBeLessThanOrEqual(640)
    await page.screenshot({ path: `${shots}/discord-900-${locale}.png` })
  })
}
