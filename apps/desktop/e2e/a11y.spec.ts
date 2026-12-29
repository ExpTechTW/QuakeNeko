import { expect, test, type Locator, type Page } from "@playwright/test"

import { blockExternal, modal, openShell } from "./helpers-shell.ts"
import { kinds, openWave } from "./helpers-wave.ts"

// Every modal is the shared `Dialog` (components/ui/dialog.tsx): focus stays
// inside it, `Esc` closes the innermost layer first, and focus goes back to
// the element that had it when the dialog opened. Tab strips are the shared
// `Tabs` (components/ui/tabs.tsx): arrow keys select the next tab and show
// its panel. Segmented controls are `Segmented` (components/ui/segmented.tsx):
// toggle buttons with `aria-pressed`, arrow keys between them, Space or Enter
// to press one. Every top-bar control is a Tab stop in WebKit, in order.
// Keyboard focus draws one ring everywhere (docs/DESIGN.md, "Focus"): a 2 px
// outline, 1 px out, in `--ring` (components/ui/focus-ring.ts and the base
// layer of src/index.css).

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

/**
 * `tab` is selected and shows `panel`: a `tabpanel` labelled by the tab,
 * which names it in `aria-controls`.
 */
async function expectShown(tab: Locator, panel: Locator) {
  await expect(tab).toHaveAttribute("aria-selected", "true")
  await expect(panel).toBeVisible()
  await expect(panel).toHaveAttribute("role", "tabpanel")
  const tabId = await tab.getAttribute("id")
  const panelId = await panel.getAttribute("id")
  expect(tabId).toBeTruthy()
  expect(panelId).toBeTruthy()
  await expect(panel).toHaveAttribute("aria-labelledby", tabId ?? "")
  await expect(tab).toHaveAttribute("aria-controls", panelId ?? "")
}

test("left panel tabs: ArrowRight and ArrowLeft select 地圖 and 頻道 and show their panel", async ({
  page,
}) => {
  await openShell(page)
  const list = page.locator("[data-left-panel] [role=tablist]")
  const channels = list.locator("[data-tab=channels]")
  const map = list.locator("[data-tab=map]")
  // Only the two tabs are in the list: the fold chevron sits beside it.
  await expect(list.getByRole("tab")).toHaveCount(2)
  await channels.click()
  await expectShown(channels, page.locator("[data-panel=channels]"))
  await expect(map).toHaveAttribute("aria-selected", "false")

  await channels.focus()
  await page.keyboard.press("ArrowRight")
  await expect(map).toBeFocused()
  await expectShown(map, page.locator("[data-panel=map]"))
  await expect(channels).toHaveAttribute("aria-selected", "false")
  await expect(page.locator("[data-panel=channels]")).toHaveCount(0)

  await page.keyboard.press("ArrowLeft")
  await expect(channels).toBeFocused()
  await expectShown(channels, page.locator("[data-panel=channels]"))
  await expect(page.locator("[data-panel=map]")).toBeHidden()
})

test("review inspector: no tabs; each section header is a button that folds its section with Enter or Space", async ({
  page,
}) => {
  await openWave(page, { manual: { t0: 0, t1: 120 } })
  const column = page.locator("[data-right-column]")
  await expect(column.locator("[data-review-inspector]")).toBeVisible()
  await expect(column.locator("[role=tablist]")).toHaveCount(0)
  await expect(column.locator("[role=tab]")).toHaveCount(0)
  const toggles = column.locator("[data-review-section] [data-review-toggle]")
  await expect(toggles).toHaveCount(4)

  for (const id of ["summary", "magnitude", "picks", "locate"]) {
    const part = column.locator(`[data-review-section=${id}]`)
    const toggle = part.locator("[data-review-toggle]")
    // A heading holds the button, which names the part it controls.
    await expect(part.locator("h3 > [data-review-toggle]")).toHaveCount(1)
    await expect(toggle).toHaveAttribute("aria-expanded", "true")
    const bodyId = await toggle.getAttribute("aria-controls")
    expect(bodyId).toBeTruthy()
    await expect(part.locator("[data-review-body]")).toHaveAttribute(
      "id",
      bodyId ?? ""
    )

    await toggle.focus()
    await page.keyboard.press("Enter")
    await expect(toggle).toBeFocused()
    await expect(toggle).toHaveAttribute("aria-expanded", "false")
    await expect(part.locator("[data-review-body]")).toHaveCount(0)
    await expect(toggle).not.toHaveAttribute("aria-controls", /.+/)
    await page.keyboard.press("Space")
    await expect(toggle).toHaveAttribute("aria-expanded", "true")
    await expect(part.locator("[data-review-body]")).toBeVisible()
  }
})

test("settings nav: a vertical tablist, ArrowDown and ArrowUp select the next tab and show its pane", async ({
  page,
}) => {
  await openShell(page)
  await page.keyboard.press("?")
  const settings = modal(page, "settings")
  const nav = settings.locator("[data-settings-nav]")
  const pane = settings.locator("[data-settings-pane]")
  const tab = (id: string) => nav.locator(`[data-settings-tab=${id}]`)
  await expect(nav).toHaveAttribute("role", "tablist")
  await expect(nav).toHaveAttribute("aria-orientation", "vertical")
  await expect(nav.getByRole("tab")).toHaveCount(10)
  await expectShown(tab("shortcuts"), pane)

  // The nav stands vertically: up and down are its arrow keys.
  await tab("shortcuts").focus()
  await page.keyboard.press("ArrowDown")
  await expect(tab("backup")).toBeFocused()
  await expectShown(tab("backup"), pane)
  await expect(pane).toHaveAttribute("data-settings-pane", "backup")
  await expect(tab("shortcuts")).toHaveAttribute("aria-selected", "false")

  await page.keyboard.press("ArrowUp")
  await page.keyboard.press("ArrowUp")
  await expect(tab("time")).toBeFocused()
  await expectShown(tab("time"), pane)
  await expect(pane).toHaveAttribute("data-settings-pane", "time")
  await expect(settings.locator("[data-ntp-host]")).toBeVisible()
})

test("W S G O: one Tab stop, arrow keys move focus, Space and Enter press a view", async ({
  page,
}) => {
  await openWave(page)
  const group = page.getByRole("group", { name: "View", exact: true })
  const button = (kind: string) => group.locator(`[data-view-kind=${kind}]`)
  await expect(group.locator("[data-view-kind]")).toHaveCount(4)
  await expect(button("wave")).toHaveAttribute("aria-pressed", "true")
  // One Tab stop for the group: the others wait for the arrow keys.
  await expect(button("wave")).toHaveAttribute("tabindex", "0")
  await expect(button("spectra")).toHaveAttribute("tabindex", "-1")

  await button("wave").focus()
  await page.keyboard.press("ArrowRight")
  await expect(button("spectra")).toBeFocused()
  // Moving focus presses nothing.
  await expect(button("wave")).toHaveAttribute("aria-pressed", "true")
  await expect(button("spectra")).toHaveAttribute("aria-pressed", "false")
  await page.keyboard.press("Space")
  await expect(button("spectra")).toHaveAttribute("aria-pressed", "true")
  await expect(button("wave")).toHaveAttribute("aria-pressed", "false")
  await expect.poll(() => kinds(page)).toEqual(Array(8).fill("spectra"))

  await page.keyboard.press("ArrowRight")
  await expect(button("spectrogram")).toBeFocused()
  await page.keyboard.press("Enter")
  await expect(button("spectrogram")).toHaveAttribute("aria-pressed", "true")
  await expect(button("spectra")).toHaveAttribute("aria-pressed", "false")
  await expect.poll(() => kinds(page)).toEqual(Array(8).fill("spectrogram"))

  // ArrowLeft from the first wraps to the last.
  await button("wave").focus()
  await page.keyboard.press("ArrowLeft")
  await expect(button("particle_motion")).toBeFocused()
})

test("Tab from the start of the page reaches every top-bar control of the live window, in order", async ({
  page,
}) => {
  await openShell(page)
  // The shared field order (src/shell/AppShell.tsx): role chip (no stop),
  // source, monitor, ⌘G; then the window's action, 開啟審閱台, and the tools.
  const order = [
    page.locator("header [data-source-control]"),
    page.locator("header [data-monitor-control]"),
    page.locator("header [data-time-field]"),
    page.locator("header [data-open-manual-window]"),
    page.getByRole("button", { name: "Tsunami simulation", exact: true }),
    page.getByRole("button", { name: "Log", exact: true }),
    page.getByRole("button", { name: "Settings", exact: true }),
  ]
  await expect(order[6]).toHaveAttribute("data-open", "settings")
  expect(
    await page.evaluate(() => document.activeElement === document.body)
  ).toBe(true)
  for (const control of order) {
    await page.keyboard.press("Tab")
    await expect(control, await focused(page)).toBeFocused()
  }
  // The next stop is past the top bar.
  await page.keyboard.press("Tab")
  expect(
    await page.evaluate(
      () => document.activeElement?.closest("header") === null
    )
  ).toBe(true)
})

/**
 * Marks the top bar's controls that Tab should stop on, in DOM order: the
 * enabled, shown ones with a tab index of 0 or more (a tab strip shows only
 * its selected tab). Returns their `data-*` names, for messages.
 */
async function markTopBarStops(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const header = document.querySelector("header")
    if (!header) {
      return []
    }
    const names: string[] = []
    for (const el of header.querySelectorAll<HTMLElement>(
      "button, input, select, textarea, a[href], [tabindex]"
    )) {
      el.removeAttribute("data-stop")
      const disabled = el.matches(":disabled") || el.closest("[inert]")
      if (disabled || el.tabIndex < 0 || el.getClientRects().length === 0) {
        continue
      }
      el.setAttribute("data-stop", String(names.length))
      // The control's own `data-*` name, not the ones base-ui or the
      // shared components add.
      const own = [...el.attributes].find(
        (a) =>
          a.name.startsWith("data-") &&
          !a.name.startsWith("data-base-ui") &&
          !a.name.startsWith("data-composite") &&
          ![
            "data-ui",
            "data-slot",
            "data-active",
            "data-orientation",
            "data-activation-direction",
            "data-state",
            "data-phase",
          ].includes(a.name)
      )
      names.push(
        own === undefined
          ? el.tagName.toLowerCase()
          : own.value === "" || own.value === "true"
            ? own.name
            : `${own.name}=${own.value}`
      )
    }
    return names
  })
}

test("Tab reaches every top-bar control of the review desk in order; the 歷史 │ 檔案 tabs in 資料 move with the arrows", async ({
  page,
}) => {
  await blockExternal(page)
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto("/harness.html?theme=dark&locale=en&mode=manual")
  await expect(page.locator("[data-manual-empty]")).toBeVisible({
    timeout: 15_000,
  })

  // The top bar: role chip (no stop), the data scope chip, ⌘G, ⟲ ⟳, 儲存, then
  // the log and Settings. The history query and the file import are in the left
  // panel's 資料 tab.
  const stops = await markTopBarStops(page)
  expect(stops).toEqual([
    "data-scope-chip",
    "data-time-field",
    "data-top-action=undo",
    "data-top-action=redo",
    "data-top-action=save",
    "data-open=tsunami",
    "data-open=log",
    "data-open=settings",
  ])
  expect(
    await page.evaluate(() => document.activeElement === document.body)
  ).toBe(true)
  for (let i = 0; i < stops.length; i += 1) {
    await page.keyboard.press("Tab")
    await expect(
      page.locator(`[data-stop="${i}"]`),
      `${stops[i]}: ${await focused(page)}`
    ).toBeFocused()
  }

  // 資料: one Tab stop for the source tabs, then the query.
  const history = page.locator("[data-manual-source=history]")
  const file = page.locator("[data-manual-source=file]")
  await expect(history).toHaveAttribute("aria-selected", "true")
  await history.focus()
  await page.keyboard.press("Tab")
  await expect(page.locator("[data-history-time-prev]")).toBeFocused()

  await history.focus()
  await page.keyboard.press("ArrowRight")
  await expect(file).toBeFocused()
  await expect(file).toHaveAttribute("aria-selected", "true")
  const panel = page.locator("[data-left-panel] [data-manual-source-panel]")
  await expect(panel).toHaveAttribute(
    "aria-labelledby",
    (await file.getAttribute("id")) ?? ""
  )
  await expect(panel.locator("[data-import-mseed]")).toBeVisible()
  await page.keyboard.press("ArrowLeft")
  await expect(history).toHaveAttribute("aria-selected", "true")
  await expect(panel.locator("[data-history-time-trigger]")).toBeVisible()
})

test("the filter menu is a menu of radio items, and the checked one is the active filter", async ({
  page,
}) => {
  await openWave(page)
  const trigger = page.locator("[data-filter-trigger]")
  const menu = page.locator("[data-filter-menu]")
  const checked = menu.locator("[role=menuitemradio][aria-checked=true]")
  await expect(trigger).toHaveText("No filter")

  await trigger.focus()
  await page.keyboard.press("Enter")
  await expect(menu).toHaveAttribute("role", "menu")
  await expect(menu).toHaveAccessibleName("Filter (F toggles)")
  // The seven presets, then 自訂…, all radio items of one group.
  await expect(menu.getByRole("menuitemradio")).toHaveCount(8)
  await expect(menu.getByRole("group").getByRole("menuitemradio")).toHaveCount(
    8
  )
  await expect(checked).toHaveCount(1)
  await expect(checked).toHaveAttribute("data-filter", "No filter")

  // A keyboard open highlights the first item; ArrowDown walks the list and
  // Enter chooses.
  const bandpass = menu.locator('[data-filter="Band-pass 2–8 Hz"]')
  for (let i = 0; i < 4; i += 1) {
    await page.keyboard.press("ArrowDown")
  }
  await expect(bandpass).toBeFocused()
  await page.keyboard.press("Enter")
  await expect(menu).toHaveCount(0)
  await expect(trigger).toHaveText("Band-pass 2–8 Hz")

  await trigger.click()
  await expect(checked).toHaveCount(1)
  await expect(checked).toHaveAttribute("data-filter", "Band-pass 2–8 Hz")
  await expect(checked).toContainText("✓")

  // A custom filter checks 自訂… alone.
  await menu.locator("[data-filter-custom]").click()
  await menu.locator("[data-filter-low]").fill("0.7")
  await menu.locator("[data-filter-high]").fill("9")
  await menu.locator("[data-filter-high]").press("Enter")
  await expect(menu).toHaveCount(0)
  await expect(trigger).toHaveText("Band-pass 0.7–9 Hz")
  await trigger.click()
  await expect(checked).toHaveCount(1)
  await expect(checked).toHaveAttribute("data-filter-custom")
  await page.keyboard.press("Escape")
  await expect(menu).toHaveCount(0)
})

/**
 * Presses Tab until `target` has focus, from wherever focus is (wrapping past
 * the end of the page), so the focus is the keyboard's: `:focus-visible`.
 */
async function tabTo(page: Page, target: Locator, what: string, max = 90) {
  for (let i = 0; i < max; i += 1) {
    await page.keyboard.press("Tab")
    if (await target.evaluate((el) => el === document.activeElement)) {
      return
    }
  }
  throw new Error(`Tab never reached the ${what}; last: ${await focused(page)}`)
}

/**
 * The focus ring `el` draws: its outline, and whether the outline's colour
 * is the `--ring` token's (read through a probe, so the theme decides).
 */
async function ringOf(el: Locator) {
  return el.evaluate((node) => {
    const probe = document.createElement("span")
    probe.style.color = "var(--ring)"
    document.body.append(probe)
    const ring = getComputedStyle(probe).color
    probe.remove()
    const style = getComputedStyle(node)
    return {
      focusVisible: node.matches(":focus-visible"),
      width: style.outlineWidth,
      offset: style.outlineOffset,
      drawn: style.outlineStyle !== "none",
      colour: style.outlineColor === ring ? "--ring" : style.outlineColor,
    }
  })
}

/**
 * `el` has keyboard focus and draws the ring. Polled: controls with
 * `transition-colors` ease the outline colour in over 120 ms.
 */
async function expectRing(el: Locator, what: string) {
  await expect
    .poll(() => ringOf(el), { message: `the ${what}'s focus ring` })
    .toEqual({
      focusVisible: true,
      width: "2px",
      offset: "1px",
      drawn: true,
      colour: "--ring",
    })
}

for (const window of ["live", "review"] as const) {
  test(`${window} window: Tab to a button, a tab, an input, a segmented item, a menu trigger and a wave row label draws the 2 px ring`, async ({
    page,
  }) => {
    if (window === "live") {
      await openShell(page)
    } else {
      // At 1920 px the review desk's one-line wave toolbar keeps the view
      // group on the line (at 1280 it moves into ⋯, e2e/toolbar.spec.ts).
      await openWave(page, {
        manual: { t0: 0, t1: 120 },
        width: 1920,
        height: 1080,
      })
    }
    // The channel search is on the 頻道 tab of the left panel.
    const channelsTab = page.locator("[data-left-panel] [data-tab=channels]")
    await channelsTab.click()
    await expect(channelsTab).toHaveAttribute("aria-selected", "true")

    // In Tab order from the 頻道 tab, wrapping to the top bar.
    const targets: [string, Locator][] = [
      ["input", page.locator("[data-left-panel] [data-channel-search]")],
      [
        "segmented item",
        page
          .getByRole("group", { name: "View", exact: true })
          .locator("[data-view-kind=wave]"),
      ],
      ["menu trigger", page.locator("[data-filter-trigger]")],
      ["wave row label", page.locator("[data-row][tabindex='0']")],
      ["button", page.locator("header [data-open=settings]")],
      ["tab", channelsTab],
    ]
    for (const [what, target] of targets) {
      await tabTo(page, target, what)
      await expectRing(target, what)
    }
  })
}

test("Esc closes a menu opened from the keyboard and focus goes back to its trigger, ring and all", async ({
  page,
}) => {
  await openWave(page)
  const trigger = page.locator("[data-filter-trigger]")
  const menu = page.locator("[data-filter-menu]")
  await tabTo(page, trigger, "filter trigger")
  await page.keyboard.press("Enter")
  await expect(menu).toBeVisible()
  // A keyboard open focuses the first item; it draws the ring too.
  const first = menu.getByRole("menuitemradio").first()
  await expect(first).toBeFocused()
  await expectRing(first, "menu item")

  await page.keyboard.press("Escape")
  await expect(menu).toHaveCount(0)
  await expect(trigger).toBeFocused()
  await expectRing(trigger, "filter trigger, back from the menu")
})

test("wave row labels: one Tab stop; Enter and Space click it, the arrow keys move the selection and focus with it", async ({
  page,
}) => {
  await openWave(page)
  const labels = page.locator("[data-row][role=button]")
  const stop = page.locator("[data-row][role=button][tabindex='0']")
  // No selection: the first row's label is the column's one stop.
  await expect(stop).toHaveCount(1)
  await expect(labels.first()).toHaveAttribute("tabindex", "0")
  await tabTo(page, stop, "first row label")
  await expect(labels.first()).toBeFocused()

  await page.keyboard.press("Enter")
  await expect(labels.first()).toHaveAttribute("data-selected", "true")
  await page.keyboard.press("ArrowDown")
  const second = labels.nth(1)
  await expect(second).toHaveAttribute("data-selected", "true")
  await expect(labels.first()).toHaveAttribute("data-selected", "false")
  await expect(second).toBeFocused()
  await expect(second).toHaveAttribute("tabindex", "0")
  await expect(labels.first()).toHaveAttribute("tabindex", "-1")
  await expectRing(second, "row label the selection moved to")

  // Space clicks it: a click on the only selected row clears the selection.
  await page.keyboard.press("Space")
  await expect(page.locator("[data-row][data-selected=true]")).toHaveCount(0)
  await expect(second).toBeFocused()
})

test("the channel settings panel opened from a row's menu gives focus back to the row label on Esc", async ({
  page,
}) => {
  await openWave(page)
  const row = page.locator("[data-row='TW.NACB..BHZ']")
  await row.click({ button: "right" })
  await page.locator("[data-row-menu] [data-menu=channel-settings]").click()
  const panel = page.locator("[data-channel-settings-menu='TW.NACB..BHZ']")
  await expect(panel).toBeVisible()
  await expect
    .poll(() => focusAt(page, "[data-channel-settings-menu]"))
    .toBe("inside")

  // The stage ignores a close in the panel's first 180 ms (the menu's own
  // closing click); Esc again until it closes.
  await expect(async () => {
    await page.keyboard.press("Escape")
    await expect(panel).toHaveCount(0, { timeout: 300 })
  }).toPass()
  await expect(row).toBeFocused()
})
