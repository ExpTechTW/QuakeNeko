import type { Page } from "@playwright/test"

import type {
  ConfigCommand,
  ConfigView,
  MockEngine,
  MockStoreSeed,
  SetSection,
} from "../src/engine/client.ts"

/**
 * The `locate`, `display` and `channel_prefs` settings belong to the
 * engine's store (docs/STATE.md, "Settings sections"): every window reads them
 * from it and changes them with `config_command`. The harness runs
 * `MockEngine`, whose in-memory store starts empty on every page load, while
 * the app's store outlives its windows: `storeSettings` writes what another
 * window (or an earlier session) left there.
 */

/** The settings as the engine's store holds them. */
export async function storedSettings(page: Page): Promise<ConfigView> {
  return page.evaluate(() =>
    (window.__QN_ENGINE as MockEngine).config({ type: "get" })
  )
}

/**
 * What the page asked the store to change, oldest first: the `set` patches
 * of `section`, or the `channel_prefs_set` commands without their type.
 */
export async function settingsSent(
  page: Page,
  section: SetSection | "channel_prefs"
): Promise<Record<string, unknown>[]> {
  return page.evaluate(
    (wanted) =>
      (window.__QN_ENGINE as MockEngine).configCommands.flatMap((cmd) => {
        if (wanted === "channel_prefs" && cmd.type === "channel_prefs_set") {
          const { type: _type, ...rest } = cmd
          return [rest as Record<string, unknown>]
        }
        return cmd.type === "set" && cmd.section === wanted ? [cmd.patch] : []
      }),
    section
  )
}

/**
 * Writes the store as another window would; every page then gets the new
 * view in its `config` notice.
 */
export async function storeSettings(
  page: Page,
  cmd: ConfigCommand
): Promise<void> {
  await page.evaluate(async (command) => {
    await (window.__QN_ENGINE as MockEngine).config(command)
  }, cmd)
}

/**
 * The store as an earlier session left it, before the first page load:
 * each new mock engine starts from it, and runs its startup steps from it
 * (src/harness.tsx). After the first load a store kept with
 * `keepStoreAcrossReloads` comes first.
 */
export async function seedStore(
  page: Page,
  seed: MockStoreSeed
): Promise<void> {
  await page.addInitScript((value) => {
    sessionStorage.setItem("qn.e2e.seed", value)
  }, JSON.stringify(seed))
}

/**
 * Keeps the mock engine's store across reloads and navigations of this
 * tab, as the app's store outlives its windows (src/harness.tsx). Call it
 * before the first load.
 */
export async function keepStoreAcrossReloads(page: Page): Promise<void> {
  await page.addInitScript(() => {
    sessionStorage.setItem("qn.e2e.keepStore", "1")
  })
}

/**
 * The main window's layout as the engine's store holds it: the `workspace`
 * section in snake_case (docs/STATE.md, "Settings sections"), or null before
 * anything was stored.
 */
export async function storedLayout(
  page: Page
): Promise<Record<string, unknown> | null> {
  return page.evaluate(async () => {
    const view = await (window.__QN_ENGINE as MockEngine).config({
      type: "get",
      include: ["workspace"],
    })
    const workspace = view.workspace ?? {}
    return Object.keys(workspace).length > 0 ? workspace : null
  })
}
