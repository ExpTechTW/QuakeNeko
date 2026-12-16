import { expect, test, type Page } from "@playwright/test"

import { modal, openShell } from "./helpers-shell.ts"
import { openWave } from "./helpers-wave.ts"

// Every modal is the shared `Dialog` (components/ui/dialog.tsx): focus stays
// inside it, `Esc` closes the innermost layer first, and focus goes back to
// the element that had it when the dialog opened.

/**
 * Where focus is: `inside` the selector, on one of the trap's focus guards
 * (it moves focus on a frame later), or `outside`.
 */
async function focusAt(
  page: Page,
  selector: string
): Promise<"inside" | "guard" | "outside"> {
  return page.evaluate((sel) => {
    const el = document.activeElement
    if (el?.closest(sel)) {
      return "inside"
    }
    return el?.hasAttribute("data-base-ui-focus-guard") ? "guard" : "outside"
  }, selector)
}

/** A short description of the focused element, for failure messages. */
async function focused(page: Page): Promise<string> {
  return page.evaluate(() => {
    const el = document.activeElement
    if (!el || el === document.body) {
      return "body"
    }
    const attrs = [...el.attributes]
      .filter((a) => a.name.startsWith("data-") || a.name === "aria-label")
      .map((a) => a.name)
      .join(" ")
    return `${el.tagName.toLowerCase()} ${attrs}`
  })
}

/** Presses `key` and waits until focus has left the trap's guards. */
async function tabInside(page: Page, key: string, selector: string) {
  await page.keyboard.press(key)
  await expect.poll(() => focusAt(page, selector)).not.toBe("guard")
  expect(await focusAt(page, selector), await focused(page)).toBe("inside")
}

test("Tab and Shift+Tab wrap inside the settings dialog", async ({ page }) => {
  await openShell(page)
  await page.keyboard.press("?")
  const settings = modal(page, "settings")
  await expect(settings).toBeVisible()
  await settings.locator("[data-settings-tab=time]").click()
  await expect(settings.locator("[data-settings-pane]")).toHaveAttribute(
    "data-settings-pane",
    "time"
  )
  const close = settings.getByRole("button", { name: "Close", exact: true })
  const ntp = settings.locator("[data-ntp-host]")
  await close.focus()
  await expect(close).toBeFocused()

  // Forward from the first control: every stop is inside the dialog, the
  // pane's NTP field is one of them, and Tab on the last one wraps back to
  // the first. (WebKit skips plain buttons, such as the tabs, on Tab.)
  let stops = 0
  let ntpVisited = false
  do {
    await tabInside(page, "Tab", "[data-modal=settings]")
    stops += 1
    ntpVisited ||= await ntp.evaluate((el) => el === document.activeElement)
    expect(stops).toBeLessThan(40)
  } while (!(await close.evaluate((el) => el === document.activeElement)))
  expect(ntpVisited).toBe(true)
  expect(stops).toBeGreaterThan(2)

  // Backward: Shift+Tab on the first control wraps to the last one, and Tab
  // from there comes back to the first.
  await tabInside(page, "Shift+Tab", "[data-modal=settings]")
  await expect(close).not.toBeFocused()
  await tabInside(page, "Tab", "[data-modal=settings]")
  await expect(close).toBeFocused()
})

test("Esc closes the innermost layer first: the shortcut being recorded, then Settings", async ({
  page,
}) => {
  // One `workspace.modal` at a time: no dialog opens over another. The layer
  // inside Settings is the shortcut recorder.
  await openShell(page)
  const row = page.locator("[data-row='TW.NACB..BHZ']")
  await row.click()
  await expect(row).toHaveAttribute("data-selected", "true")
  await page.keyboard.press("?")
  const settings = modal(page, "settings")
  await expect(settings.locator("[data-settings-pane]")).toHaveAttribute(
    "data-settings-pane",
    "shortcuts"
  )
  const record = settings.locator("[data-record-shortcut='global.shortcuts']")
  await record.click()
  await expect(record).toHaveAttribute("aria-pressed", "true")

  await page.keyboard.press("Escape")
  await expect(record).toHaveAttribute("aria-pressed", "false")
  await expect(settings).toBeVisible()

  await page.keyboard.press("Escape")
  await expect(settings).toHaveCount(0)
  await expect(page.locator("[data-overlay=modal]")).toHaveCount(0)
  // The window's own Esc (clear the selection) did not run as well.
  await expect(row).toHaveAttribute("data-selected", "true")
})

test("closing Settings puts focus back on the ⚙ button that opened it", async ({
  page,
}) => {
  await openShell(page)
  const open = page.locator("[data-open=settings]")
  const settings = modal(page, "settings")

  // Esc.
  await open.focus()
  await page.keyboard.press("Enter")
  await expect(settings).toBeVisible()
  await expect.poll(() => focusAt(page, "[data-modal=settings]")).toBe("inside")
  await page.keyboard.press("Escape")
  await expect(settings).toHaveCount(0)
  await expect(open).toBeFocused()

  // Its Close button.
  await page.keyboard.press("Enter")
  await expect(settings).toBeVisible()
  const close = settings.getByRole("button", { name: "Close", exact: true })
  await expect(close).toBeFocused()
  await page.keyboard.press("Enter")
  await expect(settings).toHaveCount(0)
  await expect(open).toBeFocused()
})

test("channel details: focus moves in, Esc closes it, and focus goes back to the row", async ({
  page,
}) => {
  await openWave(page, { query: "&span=10" })
  const nslc = await page.locator("[data-row]").nth(1).getAttribute("data-row")
  const row = page.locator(`[data-row='${nslc}']`)
  await row.click({ button: "right" })
  const menu = page.locator("[data-row-menu]")
  await expect(menu).toBeVisible()
  await menu.locator("[data-menu=channel-details]").click()
  const details = page.locator("[data-channel-details-modal]")
  await expect(details).toBeVisible()
  await expect(details).toHaveAttribute("role", "dialog")
  // Labelled by its title, the channel.
  await expect(details).toHaveAccessibleName(nslc ?? "")
  await expect
    .poll(() => focusAt(page, "[data-channel-details-modal]"))
    .toBe("inside")

  await page.keyboard.press("Escape")
  await expect(details).toHaveCount(0)
  await expect(menu).toHaveCount(0)
  await expect(row).toBeFocused()
})
