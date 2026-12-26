import { expect, test, type BrowserContext, type Page } from "@playwright/test"

import type {
  BackupCommand,
  MockEngine,
  SettingsArchive,
} from "../src/engine/client.ts"
import { modal, openShell, viewportRows, leftTab } from "./helpers-shell.ts"
import { storeSettings, storedLayout, storedSettings } from "./helpers-prefs.ts"

// Settings → Backup (docs/STATE.md, "Backup"): export the settings to an
// archive, and import one after a preview. The MockEngine keeps archives in
// memory under `mock://` paths: its save dialog picks a new path, its open
// dialog the one a test sets (`backupOpenPath`).

/** What the export sends with the default ticks: every section but `window` and `responses`. */
const DEFAULT_EXPORT = [
  "general",
  "time",
  "sources",
  "subscriptions",
  "stations",
  "monitor",
  "locate",
  "display",
  "channel_prefs",
  "map",
  "keybindings",
  "workspace",
]

async function openBackup(page: Page) {
  await page.locator("[data-open=settings]").click()
  const settings = modal(page, "settings")
  await expect(settings).toBeVisible()
  await settings.locator("[data-settings-tab=backup]").click()
  await expect(settings.locator("[data-settings-pane]")).toHaveAttribute(
    "data-settings-pane",
    "backup"
  )
  await expect(settings.locator("[data-backup-export-list]")).toBeVisible()
  return settings
}

async function backupCommands(page: Page): Promise<BackupCommand[]> {
  return page.evaluate(() =>
    structuredClone((window.__QN_ENGINE as MockEngine).backupCommands)
  )
}

/** The last command but the list's `inventory` refreshes. */
async function lastCommand(page: Page): Promise<BackupCommand | undefined> {
  return (await backupCommands(page))
    .filter((c) => c.type !== "inventory")
    .at(-1)
}

async function exportsSent(page: Page): Promise<number> {
  return (await backupCommands(page)).filter((c) => c.type === "export").length
}

/** Puts an archive at `path` and makes the open dialog pick it. */
async function seedArchive(
  page: Page,
  path: string,
  sections: SettingsArchive["sections"]
): Promise<void> {
  await page.evaluate(
    ({ at, value }) => {
      const engine = window.__QN_ENGINE as MockEngine
      engine.seedArchive(at, value)
      engine.backupOpenPath = at
    },
    { at: path, value: sections }
  )
}

/** The token of the preview the mock holds, or null. */
async function pendingToken(page: Page): Promise<string | null> {
  return page.evaluate(
    () =>
      (
        window.__QN_ENGINE as unknown as {
          backupPending: { token: string } | null
        }
      ).backupPending?.token ?? null
  )
}

/** Keeps every page of the context, popups too, off remote hosts. */
async function blockRemote(context: BrowserContext): Promise<void> {
  const local = new Set(["127.0.0.1", "localhost", "[::1]"])
  await context.route(
    (url) => url.protocol.startsWith("http") && !local.has(url.hostname),
    (route) => route.abort()
  )
}

test("an export with the default ticks sends every section but window and responses; the toast shows the path and the redactions", async ({
  page,
}) => {
  await openShell(page)
  const first = (await storedSettings(page)).sources[0]
  if (!first) {
    throw new Error("no built-in source")
  }
  // A source whose URL carries sign-in details.
  await storeSettings(page, {
    type: "source_upsert",
    source: {
      ...first,
      id: "private",
      name: "Private",
      enabled: false,
      auto_connect: false,
      endpoint: "https://user:secret@fdsn.invalid/",
      fdsn: "",
    },
  })
  const settings = await openBackup(page)
  const rows = settings.locator("[data-backup-export-row]")
  await expect(rows).toHaveCount(14)
  const ticked = await rows.evaluateAll((nodes) =>
    nodes
      .filter(
        (node) =>
          node.querySelector<HTMLInputElement>("[data-backup-export-tick]")
            ?.checked
      )
      .map((node) => node.getAttribute("data-backup-export-row"))
  )
  expect(ticked).toEqual(DEFAULT_EXPORT)
  const responses = settings.locator("[data-backup-export-row=responses]")
  const downloaded = responses.locator("[data-backup-include-downloaded] input")
  await expect(downloaded).toBeDisabled()
  // The engine sends counts and names; the page words them.
  await expect(
    settings.locator("[data-backup-export-row=sources] [data-backup-summary]")
  ).toHaveText(/^3 sources: .+, Private$/)
  await expect(
    settings.locator("[data-backup-export-row=time] [data-backup-summary]")
  ).toHaveText("Built-in NTP server")

  await settings.locator("[data-backup-export]").click()
  const toast = settings.locator("[data-backup-toast=success]")
  await expect(toast).toContainText(/Saved to mock:\/\/quakeneko-\d+\.json\.gz/)
  await expect(toast).toContainText(
    "Sign-in details were removed from the URLs of: private"
  )
  const sent = await lastCommand(page)
  expect(sent).toEqual({
    type: "export",
    sections: DEFAULT_EXPORT,
    include_downloaded_responses: false,
    path: null,
  })
  // The archive holds the URL without its userinfo.
  const endpoint = await page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine
    const archive = [...engine.archives.values()].at(-1)
    const data = archive?.sections.sources?.data as
      { sources: { id: string; endpoint: string }[] } | undefined
    return data?.sources.find((s) => s.id === "private")?.endpoint
  })
  expect(endpoint).toBe("https://fdsn.invalid/")

  // Ticking responses offers its downloaded epochs; unticking map leaves it out.
  await responses.locator("[data-backup-export-tick]").check()
  await expect(downloaded).toBeEnabled()
  await downloaded.check()
  await settings
    .locator("[data-backup-export-row=map] [data-backup-export-tick]")
    .uncheck()
  await settings.locator("[data-backup-export]").click()
  await expect.poll(() => exportsSent(page)).toBe(2)
  expect(await lastCommand(page)).toEqual({
    type: "export",
    sections: [...DEFAULT_EXPORT.filter((s) => s !== "map"), "responses"],
    include_downloaded_responses: true,
    path: null,
  })

  // A closed save dialog says nothing.
  await settings.locator("[data-backup-toast-close]").click()
  await page.evaluate(() => {
    ;(window.__QN_ENGINE as MockEngine).cancelBackupSave = true
  })
  await settings.locator("[data-backup-export]").click()
  await expect.poll(() => exportsSent(page)).toBe(3)
  await expect(settings.locator("[data-backup-toast]")).toHaveCount(0)
})

test("a preview shows the file, diff counts, problems and disabled rows; an unticked section stays out of the plan; Cancel discards", async ({
  page,
}) => {
  await openShell(page)
  const view = await storedSettings(page)
  const first = view.sources[0]
  if (!first) {
    throw new Error("no built-in source")
  }
  await seedArchive(page, "mock://seeded.json.gz", {
    sources: {
      schema: 1,
      data: {
        sources: [
          { ...first, name: `${first.name} (renamed)` },
          { ...first, id: "lab", name: "Lab" },
        ],
      },
    },
    general: { schema: 1, data: { ...view.general, theme: "light" } },
    map: { schema: 1, data: { ...view.map } },
    monitor: { schema: 2, data: { ...view.monitor } },
    future_thing: { schema: 1, data: {} },
  })
  const settings = await openBackup(page)
  await settings.locator("[data-backup-import]").click()
  const preview = settings.locator("[data-backup-preview]")
  await expect(preview).toBeVisible()
  await expect(preview.locator("[data-backup-file]")).toContainText(
    "seeded.json.gz"
  )
  // The header: who wrote it, and when, in the display zone (UTC+8).
  await expect(preview.locator("[data-backup-file-meta]")).toHaveText(
    "Saved by QuakeNeko 0.1.0 · 2026-12-15 10:36:12 UTC+8"
  )
  const rows = preview.locator("[data-backup-row]")
  expect(
    await rows.evaluateAll((nodes) =>
      nodes.map((node) => node.getAttribute("data-backup-row"))
    )
  ).toEqual(["future_thing", "general", "map", "monitor", "sources"])

  const row = (name: string) => preview.locator(`[data-backup-row=${name}]`)
  // What the file holds, worded by the page; nothing for an unknown section.
  const summary = (name: string) => row(name).locator("[data-backup-summary]")
  await expect(summary("sources")).toHaveText(
    `2 sources: ${first.name} (renamed), Lab`
  )
  await expect(summary("general")).toContainText("Light theme")
  await expect(summary("monitor")).toHaveText(
    /^Every \d+ s over \d+ s, alert at M[\d.]+$/
  )
  await expect(summary("future_thing")).toHaveText("—")
  // Keyed: one added, one changed, in the default mode (merge).
  await expect(row("sources").locator("[data-backup-diff-added]")).toHaveText(
    "+1"
  )
  await expect(row("sources").locator("[data-backup-diff-changed]")).toHaveText(
    "~1"
  )
  await expect(
    row("sources").locator("[data-backup-diff-removed]")
  ).toHaveCount(0)
  await expect(row("sources").locator("[data-backup-mode]")).toHaveValue(
    "merge"
  )
  expect(
    await row("sources")
      .locator("[data-backup-mode] option")
      .evaluateAll((nodes) => nodes.map((n) => (n as HTMLOptionElement).value))
  ).toEqual(["merge", "overwrite", "skip"])
  // The others: the fields that differ.
  await expect(row("general").locator("[data-backup-field]")).toHaveText([
    "theme",
  ])
  expect(
    await row("general")
      .locator("[data-backup-mode] option")
      .evaluateAll((nodes) => nodes.map((n) => (n as HTMLOptionElement).value))
  ).toEqual(["overwrite", "skip"])
  // Nothing to change: unticked.
  await expect(row("map").locator("[data-backup-tick]")).not.toBeChecked()
  await expect(row("map").locator("[data-backup-diff=none]")).toHaveText(
    "No change"
  )
  // A newer schema: disabled, and the row says why.
  await expect(row("monitor")).toHaveAttribute("data-disabled", "true")
  await expect(row("monitor").locator("[data-backup-tick]")).toBeDisabled()
  await expect(row("monitor").locator("[data-backup-tick]")).not.toBeChecked()
  await expect(row("monitor").locator("[data-backup-mode]")).toHaveCount(0)
  await expect(row("monitor").locator("[data-backup-why]")).toHaveText(
    "Cannot be imported: Saved by a newer QuakeNeko"
  )
  await expect(
    row("monitor").locator("[data-backup-problem=newer_schema]")
  ).toHaveAttribute("data-severity", "error")
  // An unknown section: disabled, ignored.
  await expect(row("future_thing")).toHaveAttribute("data-disabled", "true")
  await expect(row("future_thing").locator("[data-backup-tick]")).toBeDisabled()
  await expect(row("future_thing").locator("[data-backup-why]")).toHaveText(
    "Not known to this version; it will be ignored"
  )

  const apply = preview.locator("[data-backup-apply]")
  await expect(apply).toHaveText("Apply (2)")
  await row("general").locator("[data-backup-tick]").uncheck()
  await expect(apply).toHaveText("Apply (1)")
  await apply.click()
  const toast = settings.locator("[data-backup-toast=success]")
  await expect(toast).toContainText("Sections imported: 1")
  await expect(toast).toContainText("Data sources: +1 ~1 −0")
  await expect(preview).toHaveCount(0)
  const sent = (await backupCommands(page)).filter((c) => c.type === "apply")
  expect(sent).toHaveLength(1)
  expect(sent[0]).toMatchObject({ plan: { sources: "merge" } })
  const after = await storedSettings(page)
  expect(after.sources.map((s) => s.id)).toContain("lab")
  expect(after.general.theme).toBe("dark")
  await expect(page.locator("html")).toHaveClass(/\bdark\b/)

  // Cancel drops the preview's token.
  await settings.locator("[data-backup-import]").click()
  await expect(preview).toBeVisible()
  const token = await pendingToken(page)
  expect(token).not.toBeNull()
  await preview.locator("[data-backup-cancel]").click()
  await expect(preview).toHaveCount(0)
  expect(await lastCommand(page)).toEqual({ type: "discard", token })
  expect(await pendingToken(page)).toBeNull()

  // So does closing Settings with a preview open.
  await settings.locator("[data-backup-import]").click()
  await expect(preview).toBeVisible()
  const again = await pendingToken(page)
  await page.keyboard.press("Escape")
  await expect(page.locator("[data-overlay=modal]")).toHaveCount(0)
  await expect
    .poll(() => lastCommand(page))
    .toEqual({
      type: "discard",
      token: again,
    })

  // A file that is no archive: the error is named by its code.
  await page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine
    engine.archives.set("mock://other.json", {
      format: "something-else",
      version: 1,
      app_version: "",
      created: "",
      sections: {},
    })
    engine.backupOpenPath = "mock://other.json"
  })
  const reopened = await openBackup(page)
  await reopened.locator("[data-backup-import]").click()
  await expect(reopened.locator("[data-backup-toast=error]")).toContainText(
    "Not a QuakeNeko settings file"
  )
  await expect(reopened.locator("[data-backup-preview]")).toHaveCount(0)
})

test("in Taiwan Chinese, the summaries of the export list and of a preview hold no English sentence", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  const view = await storedSettings(page)
  await seedArchive(page, "mock://zh.json.gz", {
    general: { schema: 1, data: { ...view.general, theme: "light" } },
    time: { schema: 1, data: { ntp_server: "time.example.org" } },
    monitor: { schema: 2, data: { ...view.monitor } },
    future_thing: { schema: 1, data: {} },
  })
  const settings = await openBackup(page)
  const exported = settings.locator(
    "[data-backup-export-row] [data-backup-summary]"
  )
  await expect(exported).toHaveCount(14)
  await expect(
    settings.locator("[data-backup-export-row=general] [data-backup-summary]")
  ).toHaveText("繁體中文、UTC+8（台北）、深色主題")
  // The preview takes the export list's place.
  const texts = await exported.allTextContents()
  await settings.locator("[data-backup-import]").click()
  const previewed = settings.locator(
    "[data-backup-preview] [data-backup-row] [data-backup-summary]"
  )
  await expect(previewed).toHaveCount(4)
  await expect(
    settings.locator("[data-backup-row=time] [data-backup-summary]")
  ).toHaveText("NTP 伺服器 time.example.org")

  texts.push(...(await previewed.allTextContents()))
  // All but the unknown section's "—".
  const worded = texts.filter((text) => text !== "—")
  expect(worded).toHaveLength(17)
  for (const text of worded) {
    // Worded in Chinese, and no two English words in a row (names such
    // as "ExpTech Studio" are capitalised; ids have no spaces).
    expect(text).toMatch(/[\u3400-\u9fff]/)
    expect(text).not.toMatch(/\b[A-Za-z]{2,} [a-z]{2,}\b/)
  }
})

test("after an import, a second window on the same engine shows the new settings", async ({
  page,
}) => {
  await blockRemote(page.context())
  await openShell(page)
  const [second] = await Promise.all([
    page.waitForEvent("popup"),
    page.evaluate(() => {
      window.open(
        "/harness.html?mode=helicorder&engine=opener&locale=en&theme=dark",
        "_blank"
      )
    }),
  ])
  await expect(second.locator("html")).toHaveAttribute("lang", "en")
  await expect(second.locator("html")).toHaveClass(/\bdark\b/)
  expect(
    await second.evaluate(
      () => window.__QN_ENGINE === (window.opener as Window | null)?.__QN_ENGINE
    )
  ).toBe(true)

  const view = await storedSettings(page)
  await seedArchive(page, "mock://look.json.gz", {
    general: {
      schema: 1,
      data: { ...view.general, theme: "light", locale: "ja" },
    },
  })
  const settings = await openBackup(page)
  await settings.locator("[data-backup-import]").click()
  await expect(settings.locator("[data-backup-row=general]")).toBeVisible()
  await settings.locator("[data-backup-apply]").click()
  await expect(settings.locator("[data-backup-toast=success]")).toBeVisible()

  for (const shown of [second, page]) {
    await expect(shown.locator("html")).toHaveClass(/\blight\b/)
    await expect(shown.locator("html")).toHaveAttribute("lang", "ja")
  }
  await second.close()
})

test("a layout save on its way when another window imports is refused, and the window shows the import", async ({
  page,
}) => {
  await openShell(page)
  const events = page.locator("[data-event-panel]")
  await expect(events).toHaveAttribute("data-panel-collapsed", "false")
  // The next layout save reaches the engine just after another window's
  // import of the layout committed (docs/STATE.md, "The main window's layout").
  await page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine
    const send = engine.config.bind(engine)
    let armed = true
    engine.config = async (cmd) => {
      if (armed && cmd.type === "set" && cmd.section === "workspace") {
        armed = false
        engine.seedArchive("mock://race.json", {
          workspace: {
            schema: 1,
            data: {
              rows: [{ nslc: "TW.YULB..BHZ", kind: "wave" }],
              left: { tab: "channels", collapsed: false },
              event_panel: { tab: "event", collapsed: false },
            },
          },
        })
        const preview = await engine.backup({
          type: "preview",
          path: "mock://race.json",
        })
        if (preview.type !== "preview") {
          throw new Error(preview.type)
        }
        await engine.backup({
          type: "apply",
          token: preview.token,
          plan: { workspace: "overwrite" },
        })
      }
      return send(cmd)
    }
  })
  await events.locator("[data-event-toggle]").first().click()
  await expect(events).toHaveAttribute("data-panel-collapsed", "true")

  // The save was made on the old revision: refused, and the import stays.
  await expect.poll(() => viewportRows(page)).toEqual(["TW.YULB..BHZ"])
  await expect(events).toHaveAttribute("data-panel-collapsed", "false")
  await expect(leftTab(page, "channels")).toHaveAttribute(
    "aria-selected",
    "true"
  )
  expect(await storedLayout(page)).toMatchObject({
    rows: [{ nslc: "TW.YULB..BHZ", kind: "wave" }],
    event_panel: { collapsed: false },
  })
  const saves = await page.evaluate(() =>
    (window.__QN_ENGINE as MockEngine).configCommands.filter(
      (c) => c.type === "set" && c.section === "workspace"
    )
  )
  expect(saves).toHaveLength(1)
  expect(saves[0]).toMatchObject({
    base_revision: expect.any(Number) as number,
    patch: { event_panel: { collapsed: true } },
  })
})

test("an imported layout replaces the main window's, from this window or another, and the next save keeps it", async ({
  page,
}) => {
  await openShell(page)
  const left = page.locator("[data-left-panel]")
  const events = page.locator("[data-event-panel]")
  await expect(left).toHaveAttribute("data-panel-collapsed", "false")
  await expect(events).toHaveAttribute("data-panel-collapsed", "false")

  // From this window, through Settings → Backup.
  await seedArchive(page, "mock://layout.json.gz", {
    workspace: {
      schema: 1,
      data: {
        rows: [
          { nslc: "TW.NACB..BHZ", kind: "wave" },
          { nslc: "TW.SSLB..BHZ", kind: "wave" },
        ],
        left: { tab: "channels", collapsed: true },
      },
    },
  })
  const settings = await openBackup(page)
  await settings.locator("[data-backup-import]").click()
  const row = settings.locator("[data-backup-row=workspace]")
  await expect(row.locator("[data-backup-tick]")).toBeChecked()
  await settings.locator("[data-backup-apply]").click()
  await expect(settings.locator("[data-backup-toast=success]")).toBeVisible()
  await page.keyboard.press("Escape")
  await expect(page.locator("[data-overlay=modal]")).toHaveCount(0)
  await expect(left).toHaveAttribute("data-panel-collapsed", "true")
  await expect
    .poll(() => viewportRows(page))
    .toEqual(["TW.NACB..BHZ", "TW.SSLB..BHZ"])

  // The next change is saved on top of the imported layout, not the old one.
  await events.locator("[data-event-toggle]").first().click()
  await expect(events).toHaveAttribute("data-panel-collapsed", "true")
  await expect
    .poll(() => storedLayout(page))
    .toMatchObject({
      rows: [
        { nslc: "TW.NACB..BHZ", kind: "wave" },
        { nslc: "TW.SSLB..BHZ", kind: "wave" },
      ],
      left: { tab: "channels", collapsed: true },
      event_panel: { collapsed: true },
    })

  // From another window on the same engine: only the layout, which no
  // `config` notice carries; the view's workspace revision tells this one.
  await page.evaluate(async () => {
    const engine = window.__QN_ENGINE as MockEngine
    engine.seedArchive("mock://other.json", {
      workspace: {
        schema: 1,
        data: {
          rows: [{ nslc: "TW.YULB..BHZ", kind: "wave" }],
          left: { tab: "channels", collapsed: false },
          event_panel: { tab: "event", collapsed: true },
        },
      },
    })
    const preview = await engine.backup({
      type: "preview",
      path: "mock://other.json",
    })
    if (preview.type !== "preview") {
      throw new Error(preview.type)
    }
    await engine.backup({
      type: "apply",
      token: preview.token,
      plan: { workspace: "overwrite" },
    })
  })
  await expect.poll(() => viewportRows(page)).toEqual(["TW.YULB..BHZ"])
  await expect(left).toHaveAttribute("data-panel-collapsed", "false")
  await expect(leftTab(page, "channels")).toHaveAttribute(
    "aria-selected",
    "true"
  )
  await events.locator("[data-event-toggle]").first().click()
  await expect(events).toHaveAttribute("data-panel-collapsed", "false")
  await expect
    .poll(() => storedLayout(page))
    .toMatchObject({
      rows: [{ nslc: "TW.YULB..BHZ", kind: "wave" }],
      left: { tab: "channels", collapsed: false },
      event_panel: { collapsed: false },
    })
})
