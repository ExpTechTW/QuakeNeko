import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import type { AutoEventItem, MockEngine } from "../src/engine/client.ts"
import type { TsunamiRequest, TsunamiRunView } from "../src/engine/tsunami.ts"
import { event, openApp, origin, pushEvent } from "./helpers-event.ts"
import {
  assertShellLayout,
  blockExternal,
  FIXTURE_NOW,
  openShell,
  pushNotice,
  SHOTS,
  showEventGroup,
  type TestLocale,
} from "./helpers-shell.ts"

/**
 * The tsunami window (docs/DESIGN.md, "Tsunami window"): the buttons that open
 * it, the form with what its blank fields will be, a run as it goes on, and
 * the result on the map and in the tables. The mock engine
 * (`src/engine/tsunamiMock.ts`) settles the forms and runs a made-up sea.
 */

const shots = `${SHOTS}/tsunami`

interface OpenOptions {
  /** The first tab filled from an event with a moment tensor. */
  event?: boolean
  locale?: TestLocale
  theme?: "dark" | "light"
  width?: number
  height?: number
}

async function openTsunami(page: Page, options: OpenOptions = {}) {
  await blockExternal(page)
  await page.setViewportSize({
    width: options.width ?? 1280,
    height: options.height ?? 860,
  })
  const params = new URLSearchParams({
    mode: "tsunami",
    locale: options.locale ?? "en",
    theme: options.theme ?? "dark",
    ...(options.event ? { event: "" } : {}),
  })
  await page.goto(`/harness.html?${params.toString()}`)
  await expect(page.locator("[data-tsunami-window]")).toBeVisible()
}

const field = (page: Page, name: string) =>
  page.locator(`[data-tsunami-form] [data-field="${name}"]`)
const mark = (page: Page, name: string) =>
  field(page, name).locator("[data-provenance]")
const status = (page: Page, state: string) =>
  page.locator(`[data-tsunami-status="${state}"]`)
const tabs = (page: Page) => page.locator("[data-tsunami-tab]")

/** Runs `change` on the mock's tsunami engine. */
function mock<T>(
  page: Page,
  change: (engine: MockEngine["tsunami"], argument: T) => void,
  argument?: T
): Promise<void> {
  return page.evaluate(
    ([source, value]) => {
      const engine = (window.__QN_ENGINE as MockEngine).tsunami
      // The function itself cannot cross into the page, its text can.
      const run = new Function(`return (${source as string})`)() as (
        engine: unknown,
        argument: unknown
      ) => void
      run(engine, value)
    },
    [change.toString(), argument] as const
  )
}

function calls(page: Page) {
  return page.evaluate(() =>
    (window.__QN_ENGINE as MockEngine).tsunami.calls.map((call) => ({
      ...call,
    }))
  )
}

/** The answers the page gives to `close_requested`, from now on. */
async function closeAnswers(page: Page): Promise<() => Promise<unknown[]>> {
  await page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine
    const answers: unknown[] = []
    Object.assign(window, { __answers: answers })
    engine.answerClose = (close) => {
      answers.push(close)
      return Promise.resolve()
    }
  })
  return () =>
    page.evaluate(
      () => (window as unknown as { __answers: unknown[] }).__answers
    )
}

/** Holds the answer to each start until `__release` is called. */
function holdStarts(page: Page) {
  return mock(page, (engine) => {
    const start = engine.start.bind(engine)
    engine.start = async (request) => {
      const begun = await start(request)
      await new Promise<void>((release) => {
        Object.assign(window, { __release: release })
      })
      return begun
    }
  })
}

const release = (page: Page) =>
  page.evaluate(() =>
    (window as unknown as { __release: () => void }).__release()
  )

/** Types into a field and starts before the page can ask what that means. */
async function typeAndStart(page: Page, name: string, value: string) {
  await expect(page.locator("[data-tsunami-start]")).toBeEnabled()
  await page.evaluate(
    ([key, text]) => {
      const input = document.querySelector<HTMLInputElement>(
        `[data-tsunami-form] [data-field="${key}"] input`
      )!
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value"
      )!.set!.call(input, text)
      input.dispatchEvent(new Event("input", { bubbles: true }))
      document.querySelector<HTMLButtonElement>("[data-tsunami-start]")!.click()
    },
    [name, value] as const
  )
}

async function runToTheEnd(page: Page) {
  await mock(page, (engine) => {
    engine.tickMs = 10
  })
  await page.locator("[data-tsunami-start]").click()
  await expect(status(page, "done")).toBeVisible({ timeout: 30_000 })
}

/** No label is cut, and nothing makes the window itself scroll. */
async function assertFits(page: Page) {
  const cut = await page
    .locator("[data-tsunami-window]")
    .evaluate((root) =>
      [...root.querySelectorAll<HTMLElement>("button, label, th, dt, dd")]
        .filter(
          (node) =>
            node.offsetParent !== null &&
            node.scrollWidth > node.clientWidth + 1 &&
            getComputedStyle(node).overflowX !== "visible"
        )
        .map((node) => node.textContent)
    )
  expect(cut).toEqual([])
  const { scrollWidth, scrollHeight } = await page.evaluate(() => ({
    scrollWidth: document.documentElement.scrollWidth - window.innerWidth,
    scrollHeight: document.documentElement.scrollHeight - window.innerHeight,
  }))
  expect([scrollWidth, scrollHeight]).toEqual([0, 0])
}

test.beforeAll(() => {
  mkdirSync(shots, { recursive: true })
})

test.describe("ways into the window", () => {
  test("the top bar opens it blank", async ({ page }) => {
    await openShell(page)
    await page.locator("[data-open=tsunami]").click()
    expect(await calls(page)).toEqual([{ command: "open", argument: null }])
    await assertShellLayout(page)
    await page.screenshot({ path: `${shots}/top-bar.png` })
  })

  test("the event menu opens it with the event, once that has an origin", async ({
    page,
  }) => {
    // The review desk's inspector, then the live window's card: one menu.
    await openApp(page, { locale: "en", query: "mode=manual" })
    await page.locator("[data-event-panel] [data-event-toggle]").click()
    await page.locator("[data-event-panel] [data-event-menu]").click()
    const item = page.locator("[data-event-menu-popup] [data-menu=tsunami]")
    await expect(item).toHaveAttribute("data-disabled", "")
    await expect(item).toHaveAttribute(
      "title",
      "Locate the earthquake before simulating its tsunami"
    )

    await openShell(page)
    await pushEvent(page, event({ origin: origin() }))
    await page.locator("[data-event-summary] [data-event-menu]").click()
    await expect(item).not.toHaveAttribute("data-disabled")
    await page.screenshot({ path: `${shots}/event-menu.png` })
    await item.click()
    expect(await calls(page)).toEqual([
      { command: "open", argument: { kind: "open" } },
    ])
  })

  test("a row of the automatic list opens it with that event", async ({
    page,
  }) => {
    await openShell(page, { locale: "zh-TW" })
    const time = FIXTURE_NOW - 300
    const item: AutoEventItem = {
      id: "a7",
      status: "open",
      revision: 1,
      created_at: time + 20,
      updated_at: time + 40,
      origin: {
        time,
        lat: 23.85,
        lon: 121.6,
        depth_km: 14.2,
        depth_fixed: false,
        depth_source: "solved",
        rms: 0.21,
        quality: "B",
      },
      magnitude: { value: 6.8, type: "ML" },
      picks: 14,
      stations: 8,
      place: "花蓮縣秀林鄉",
      path: "/mock/a7.xml",
    }
    await pushNotice(page, { type: "auto_events", items: [item] })
    await showEventGroup(page, "auto")
    const button = page.locator("[data-auto-tsunami=a7]")
    await button.hover()
    await assertShellLayout(page)
    await page.screenshot({ path: `${shots}/auto-row.png` })
    // A second click while the window opens is no second question.
    await mock(page, (engine) => {
      const open = engine.open.bind(engine)
      engine.open = async (prefill) => {
        await open(prefill)
        await new Promise((opened) => setTimeout(opened, 500))
      }
    })
    await button.dblclick()
    expect(await calls(page)).toEqual([
      { command: "open", argument: { kind: "auto", id: "a7" } },
    ])
  })

  test("one that does not open it says why", async ({ page }) => {
    await openShell(page)
    await pushEvent(page, event({ origin: origin() }))
    const failure = page.locator("[data-modal=tsunami_failed]")
    for (const [error, text] of [
      ["unknown_event", "This earthquake is not there any more"],
      ["no_location", "Locate the earthquake before"],
      ["webview: no memory", "could not be opened: webview: no memory"],
    ] as const) {
      await mock(
        page,
        (engine, reason) => {
          engine.openError = reason
        },
        error
      )
      await page.locator("[data-event-summary] [data-event-menu]").click()
      await page.locator("[data-event-menu-popup] [data-menu=tsunami]").click()
      await expect(failure.getByRole("alert")).toContainText(text)
      await page.keyboard.press("Escape")
      await expect(failure).toHaveCount(0)
    }
  })
})

test.describe("the form", () => {
  test("a blank one says what is needed, then what every field will be", async ({
    page,
  }) => {
    await openTsunami(page)
    const start = page.locator("[data-tsunami-start]")
    await expect(start).toBeDisabled()
    await expect(page.locator("[data-tsunami-obstacle]")).toHaveText(
      "Latitude is needed."
    )
    await expect(mark(page, "lat")).toHaveAttribute(
      "data-provenance",
      "required"
    )
    await field(page, "lat").getByRole("textbox").fill("24.1")
    await field(page, "lon").getByRole("textbox").fill("122.4")
    await field(page, "mw").getByRole("textbox").fill("7.6")
    await expect(start).toBeEnabled()
    await expect(mark(page, "lat")).toHaveAttribute(
      "data-provenance",
      "entered"
    )
    // Nothing was typed here: the value is shown, and that it was worked out.
    const length = field(page, "length_km").getByRole("textbox")
    await expect(length).toHaveValue("")
    await expect(length).toHaveAttribute("placeholder", /^\d+(\.\d+)?$/)
    await expect(mark(page, "length_km")).toHaveAttribute(
      "data-provenance",
      "derived"
    )
    await expect(mark(page, "rigidity_gpa")).toHaveAttribute(
      "data-provenance",
      "default"
    )
    await length.fill("90")
    await expect(mark(page, "length_km")).toHaveAttribute(
      "data-provenance",
      "entered"
    )
    await length.fill("")
    await expect(mark(page, "length_km")).toHaveAttribute(
      "data-provenance",
      "derived"
    )
    await expect(page.locator("[data-tsunami-cost]")).toContainText("Cells")
    await page.screenshot({ path: `${shots}/form-blank-filled.png` })
  })

  test("a value that cannot be is said at its field and stops the start", async ({
    page,
  }) => {
    await openTsunami(page, { event: true })
    await expect(mark(page, "lat")).toHaveAttribute("data-provenance", "event")
    const dip = field(page, "dip").getByRole("textbox")
    await dip.fill("95")
    await expect(page.locator('[data-field-error="dip"]')).toHaveText(
      "Dip has to be between 0 and 90."
    )
    await expect(page.locator("[data-tsunami-start]")).toBeDisabled()
    await dip.fill("steep")
    await expect(page.locator('[data-field-error="dip"]')).toHaveText(
      "Not a number"
    )
    await dip.fill("30")
    await expect(page.locator("[data-tsunami-start]")).toBeEnabled()
  })

  test("a table of faults takes the place of the single one", async ({
    page,
  }) => {
    await openTsunami(page, { event: true })
    await page.locator("[data-open-faults]").click()
    await page
      .locator("[data-fault-text]")
      .fill(
        [
          "lon,lat,depth_km,strike,dip,rake,length_km,width_km,slip_m",
          "121.9,23.8,5,211,32,66,40,25,2.1",
          "122.1,24.1,5,211,32,66,40,25,3.4",
        ].join("\n")
      )
    await page.screenshot({ path: `${shots}/faults.png` })
    await page.locator("[data-take-faults]").click()
    await page.locator("[data-tsunami-start]").click()
    const started = (await calls(page)).find((call) => call.command === "start")
    const { source } = started!.argument as TsunamiRequest
    expect(source.faults.map((fault) => fault.slip_m)).toEqual([2.1, 3.4])
  })
})

test.describe("a run", () => {
  test("shows its stage, the time left and the newest waves, and stops", async ({
    page,
  }) => {
    await openTsunami(page, { event: true })
    await page.locator("[data-tsunami-start]").click()
    await expect(page.locator('[data-tsunami-stage="solve"]')).toBeVisible({
      timeout: 15_000,
    })
    await mock(page, (engine) => {
      engine.paused = true
    })
    await expect(page.locator("[data-tsunami-shown]")).toBeVisible()
    await expect(page.locator("[data-tsunami-simulated]")).toContainText("/")
    await page.screenshot({ path: `${shots}/running.png` })

    // Hours of work are told in hours, as the engine says and no more often.
    const run: TsunamiRunView = {
      id: 1,
      state: "running",
      error: null,
      name: "Long run",
      model: "jagurs",
      stage: "solve",
      done: 41_000,
      total: 200_000,
      simulated_s: 14_400,
      elapsed_s: 5000,
      eta_s: 19_380,
      eta_of: "run",
      frame: 3,
    }
    const data = { state: "ready", done: 0, total: 0, error: null } as const
    await pushNotice(page, { type: "tsunami", runs: [run], data })
    const eta = page.locator("[data-tsunami-eta]")
    await expect(eta).toContainText("5 h 23 min")
    await page.waitForTimeout(1200)
    await expect(eta).toContainText("5 h 23 min")
    await expect(status(page, "running")).toContainText("21%")

    await page.locator("[data-tsunami-cancel]").click()
    await expect(status(page, "cancelled")).toBeVisible()
    // The form can be changed and started again.
    await expect(page.locator("[data-tsunami-start]")).toBeEnabled()
  })

  test("one that fails says why", async ({ page }) => {
    await openTsunami(page, { event: true })
    await page.locator("[data-tsunami-start]").click()
    await expect(status(page, "running")).toBeVisible()
    await mock(page, (engine) => {
      engine.fail("unstable", "the solution grew without bound at 912 s")
    })
    await expect(status(page, "failed")).toContainText("became unstable")
    await expect(status(page, "failed")).toContainText("912 s")
  })

  test("a tab with a run asks before it closes; the window does too", async ({
    page,
  }) => {
    await openTsunami(page, { event: true })
    await page.locator("[data-tsunami-add]").click()
    await expect(tabs(page)).toHaveCount(2)
    await tabs(page).first().click()
    await mock(page, (engine) => {
      engine.tickMs = 1000
    })
    await page.locator("[data-tsunami-start]").click()
    await expect(tabs(page).first()).toHaveAttribute(
      "data-run-state",
      /queued|running/
    )
    await page.locator("[data-tab-close]").first().click()
    await page.locator('[data-confirm="no"]').click()
    await expect(tabs(page)).toHaveCount(2)

    const answers = await closeAnswers(page)
    await pushNotice(page, { type: "close_requested" })
    await expect(page.getByRole("dialog")).toBeVisible()
    // The question is taken at once, whatever the answer will be.
    expect(await answers()).toEqual([null])
    await page.locator('[data-confirm="no"]').click()
    expect(await answers()).toEqual([null, false])

    await page.locator("[data-tab-close]").first().click()
    await page.locator('[data-confirm="yes"]').click()
    await expect(tabs(page)).toHaveCount(1)
    expect((await calls(page)).at(-1)).toEqual({
      command: "close",
      argument: 1,
    })
  })

  test("one whose tab closed while it started ends too", async ({ page }) => {
    await openTsunami(page, { event: true })
    await mock(page, (engine) => {
      engine.paused = true
    })
    const closes = async () =>
      (await calls(page))
        .filter(({ command }) => command === "close")
        .map(({ argument }) => argument)

    // The start answers after the tab is gone.
    await holdStarts(page)
    await page.locator("[data-tsunami-start]").click()
    await page.locator("[data-tab-close]").click()
    await page.locator('[data-confirm="yes"]').click()
    await expect(page.locator("[data-tsunami-obstacle]")).toBeVisible()
    await release(page)
    await expect.poll(closes).toEqual([1])

    // It answers while the question is still open.
    await pushNotice(page, {
      type: "tsunami_tab",
      request: await page.evaluate(
        () =>
          (window.__QN_ENGINE as MockEngine).tsunami.calls.find(
            ({ command }) => command === "start"
          )!.argument as TsunamiRequest
      ),
    })
    await page.locator("[data-tsunami-start]").click()
    await page.locator("[data-tab-close]").click()
    await release(page)
    await expect(status(page, "queued")).toBeVisible()
    await page.locator('[data-confirm="yes"]').click()
    await expect.poll(closes).toEqual([1, 2])

    // The window closes once the run on the way is closed.
    await openTsunami(page, { event: true })
    await holdStarts(page)
    const answers = await closeAnswers(page)
    await page.locator("[data-tsunami-start]").click()
    await pushNotice(page, { type: "close_requested" })
    await page.locator('[data-confirm="yes"]').click()
    expect(await answers()).toEqual([null])
    await release(page)
    await expect.poll(answers).toEqual([null, true])
    expect(await closes()).toEqual([1])
  })

  test("a question goes when the run it is about has ended", async ({
    page,
  }) => {
    await openTsunami(page, { event: true })
    const pause = (paused: boolean) =>
      mock(
        page,
        (engine, value) => {
          engine.tickMs = 10
          engine.paused = value
        },
        paused
      )
    const question = page.locator("[data-modal=tsunami_confirm]")
    const answers = await closeAnswers(page)
    await pause(true)
    await page.locator("[data-tsunami-start]").click()
    await expect(status(page, "queued")).toBeVisible()

    await pushNotice(page, { type: "close_requested" })
    await expect(question).toContainText("running or waiting: 1.")
    const told = await question.evaluate((node) => {
      const seen = new Set<string>()
      new MutationObserver(() => seen.add(node.textContent)).observe(node, {
        subtree: true,
        childList: true,
        characterData: true,
      })
      Object.assign(window, { __told: seen })
      return node.textContent
    })
    expect(told).toContain("1.")
    await pause(false)
    // The window stays, with the result that came meanwhile.
    await expect(status(page, "done")).toBeVisible({ timeout: 30_000 })
    await expect(question).toHaveCount(0)
    expect(await answers()).toEqual([null, false])
    expect(
      await page.evaluate(() =>
        [...(window as unknown as { __told: Set<string> }).__told].filter(
          (text) => text.includes(" 0.")
        )
      )
    ).toEqual([])

    // The last run ended before the question came: there is nothing to ask.
    await pushNotice(page, { type: "close_requested" })
    await expect.poll(answers).toEqual([null, false, true])
    await expect(question).toHaveCount(0)

    // The same for the question of a tab.
    await pause(true)
    await page.locator("[data-tsunami-copy]").click()
    await page.locator("[data-tsunami-start]").click()
    await expect(status(page, "queued")).toBeVisible()
    await page.locator("[data-tab-close]").last().click()
    await expect(question).toBeVisible()
    await pause(false)
    await expect(status(page, "done")).toBeVisible({ timeout: 30_000 })
    await expect(question).toHaveCount(0)
    await expect(tabs(page)).toHaveCount(2)
  })

  test("one started right after a change shows what it was started with", async ({
    page,
  }) => {
    await openTsunami(page, { event: true })
    await mock(page, (engine) => {
      engine.paused = true
    })
    await typeAndStart(page, "hours", "24")
    await expect(status(page, "queued")).toBeVisible()
    const hours = page.locator('[data-parameter="hours"]')
    await expect(hours).toContainText("24")
    await expect(hours).toContainText("Entered")
    await mock(page, (engine) => {
      engine.tickMs = 100
      engine.paused = false
    })
    await expect(page.locator("[data-tsunami-simulated]")).toContainText(
      "/ 24:00"
    )
  })

  test("a refused start names the field in the page's language", async ({
    page,
  }) => {
    await openTsunami(page, { event: true, locale: "zh-TW" })
    await typeAndStart(page, "depth_km", "900")
    const failure = page.locator("[data-tsunami-failure]")
    await expect(failure).toHaveText("「震源深度」必須介於 0 到 700 之間。")
    // It is about the value that was there.
    await field(page, "depth_km").getByRole("textbox").fill("30")
    await expect(failure).toHaveCount(0)
    await expect(page.locator("[data-tsunami-start]")).toBeEnabled()

    await mock(page, (engine) => {
      engine.start = () => Promise.reject(new Error("no such command"))
    })
    await page.locator("[data-tsunami-start]").click()
    await expect(failure).toHaveText("模擬無法開始：no such command")
  })

  test("without the depths of the sea floor a start loads them again", async ({
    page,
  }) => {
    await openTsunami(page, { event: true, locale: "zh-TW" })
    await mock(page, (engine) => {
      engine.tickMs = 20
      engine.data = {
        state: "failed",
        done: 0,
        total: 0,
        error: "gebco-2026-4min.bin: HTTP 404",
      }
      engine.publish()
    })
    const line = page.locator("[data-tsunami-data=failed]")
    await expect(line).toHaveText("全球海底深度載入失敗，無法計算")
    await expect(line).toHaveAttribute("title", "gebco-2026-4min.bin: HTTP 404")
    const retry = page.locator("[data-tsunami-retry]")
    await expect(retry).toContainText("開始模擬會重新載入")
    await assertFits(page)
    await page.screenshot({ path: `${shots}/no-data.png` })

    await page.locator("[data-tsunami-start]").click()
    await expect(page.locator("[data-tsunami-data=loading]")).toBeVisible()
    await expect(status(page, "queued")).toBeVisible()
    await expect(retry).toHaveCount(0)
    await mock(page, (engine) => {
      engine.data = { state: "ready", done: 0, total: 0, error: null }
    })
    await expect(status(page, "done")).toBeVisible({ timeout: 30_000 })
  })

  test("the form of each comes back when the page loads again, however it went", async ({
    page,
    context,
  }) => {
    await openTsunami(page, { event: true })
    const start = page.locator("[data-tsunami-start]")
    const hours = field(page, "hours").getByRole("textbox")
    const arrival = field(page, "arrival_m").getByRole("textbox")
    const paused = (value: boolean) =>
      mock(
        page,
        (engine, held) => {
          engine.paused = held
        },
        value
      )
    // One that was cancelled, one that failed, one that runs and one that waits.
    await hours.fill("1.125")
    await start.click()
    await page.locator("[data-tsunami-cancel]").click()
    await expect(status(page, "cancelled")).toBeVisible()
    for (const [n, text] of [
      [2, "2"],
      [3, "3"],
      [4, "4"],
    ] as const) {
      await page.locator("[data-tsunami-add]").click()
      await expect(tabs(page)).toHaveCount(n)
      await field(page, "lat").getByRole("textbox").fill("24.1")
      await field(page, "lon").getByRole("textbox").fill("122.4")
      await field(page, "mw").getByRole("textbox").fill("7.6")
      await arrival.fill("0.0001")
      await hours.fill(text)
      await start.click()
      if (n === 2) {
        await expect(status(page, "running")).toBeVisible()
        await mock(page, (engine) => {
          engine.fail("unstable", "the solution grew without bound at 912 s")
        })
        await expect(status(page, "failed")).toBeVisible()
      } else if (n === 3) {
        await expect(status(page, "running")).toBeVisible()
        await paused(true)
      }
    }
    await expect(status(page, "queued")).toBeVisible()

    const [again] = await Promise.all([
      context.waitForEvent("page"),
      page.evaluate(() => {
        window.open("/harness.html?mode=tsunami&engine=opener")
      }),
    ])
    await blockExternal(again)
    await expect(tabs(again)).toHaveCount(4)
    for (const [n, state, text] of [
      [0, "cancelled", "1.125"],
      [1, "failed", "2"],
      [2, "running", "3"],
      [3, "queued", "4"],
    ] as const) {
      await tabs(again).nth(n).click()
      await expect(status(again, state)).toBeVisible()
      const box = field(again, "hours").getByRole("textbox")
      await expect(box).toHaveValue(text)
      await expect(mark(again, "hours")).toHaveAttribute(
        "data-provenance",
        "entered"
      )
      if (n > 0) {
        await expect(
          field(again, "arrival_m").getByRole("textbox")
        ).toHaveValue("0.0001")
      }
      // The two that ended can be changed and started again.
      await (n < 2 ? expect(box).toBeEnabled() : expect(box).toBeDisabled())
    }
    // What the event gave is still the event's.
    await tabs(again).first().click()
    await expect(mark(again, "lat")).toHaveAttribute("data-provenance", "event")
    await expect(
      again.locator('[data-parameter="name"] [data-provenance]')
    ).toHaveAttribute("data-provenance", "event")
    await again.locator("[data-tsunami-name]").fill("Mine")
    await expect(
      again.locator('[data-parameter="name"] [data-provenance]')
    ).toHaveAttribute("data-provenance", "entered")
  })

  test("runs come back with their tabs when the page loads again", async ({
    page,
    context,
  }) => {
    await openTsunami(page, { event: true })
    await runToTheEnd(page)
    // A page over the same engine, as after a reload.
    const [again] = await Promise.all([
      context.waitForEvent("page"),
      page.evaluate(() => {
        window.open("/harness.html?mode=tsunami&engine=opener")
      }),
    ])
    await blockExternal(again)
    await expect(tabs(again)).toHaveCount(1)
    await expect(status(again, "done")).toBeVisible()
    await expect(again.locator("[data-tsunami-zones]")).toBeVisible()
    await expect(field(again, "lat").getByRole("textbox")).toHaveValue(
      await field(page, "lat").getByRole("textbox").inputValue()
    )
    await expect(mark(again, "lat")).toHaveAttribute("data-provenance", "event")
    await expect(mark(again, "manning")).toHaveAttribute(
      "data-provenance",
      "default"
    )
  })
})

test.describe("the result", () => {
  test("has every layer with its own key, and plays the waves", async ({
    page,
  }) => {
    await openTsunami(page, { event: true })
    await runToTheEnd(page)
    const kinds = {
      max_eta: "height",
      arrival_s: "arrival",
      surface: "signed",
      max_speed: "speed",
      uplift: "signed",
      initial: "signed",
      depth: "depth",
    }
    for (const [layer, kind] of Object.entries(kinds)) {
      await page.locator(`[data-tsunami-layer="${layer}"]`).click()
      await expect(
        page.locator(`[data-tsunami-legend="${kind}"]`)
      ).toBeVisible()
      expect(await page.locator("[data-legend-tick]").count()).toBeGreaterThan(
        1
      )
      await expect(page.locator("[data-tsunami-playback]")).toHaveCount(
        layer === "surface" ? 1 : 0
      )
    }

    await page.locator('[data-tsunami-layer="surface"]').click()
    // It stands at the origin and plays from there.
    const moment = page.locator("[data-tsunami-moment]")
    const slider = page.locator("[data-tsunami-playback] input")
    await expect(moment).toContainText("T+0:00")
    await page.locator("[data-tsunami-play]").click()
    await expect(moment).toContainText("T+0:")
    await expect(moment).not.toContainText("T+0:00")
    // At the end, playing begins anew.
    await slider.fill((await slider.getAttribute("max"))!)
    await expect(moment).toContainText("T+6:00")
    await page.locator("[data-tsunami-play]").click()
    await expect(moment).toContainText("T+0:")
    await slider.fill("20")
    const text = await moment.textContent()
    // Moving the slider stops the play.
    await page.waitForTimeout(500)
    await expect(moment).toHaveText(text!)
    await expect(page.locator('[data-tsunami-shown="20"]')).toBeVisible()
  })

  test("reads the value under the pointer", async ({ page }) => {
    await openTsunami(page, { event: true })
    await runToTheEnd(page)
    const map = (await page.locator("[data-tsunami-map]").boundingBox())!
    await page.mouse.move(map.x + map.width * 0.55, map.y + map.height * 0.5)
    await expect(page.locator("[data-tsunami-readout]")).toContainText(/°[NS]/)
  })

  test("zones sort by each column, stations have a chart each", async ({
    page,
  }) => {
    await openTsunami(page, { event: true })
    await runToTheEnd(page)
    const heights = () =>
      page
        .locator("[data-zone] td:nth-child(2)")
        .allTextContents()
        .then((texts) => texts.map(Number))
    const high = await heights()
    expect(high).toEqual(high.toSorted((a, b) => b - a))
    await page.locator('[data-sort="height_m"]').click()
    expect(await heights()).toEqual(high.toSorted((a, b) => a - b))
    await page.locator('[data-sort="arrival_s"]').click()
    await expect(
      page.locator('th:has([data-sort="arrival_s"])')
    ).toHaveAttribute("aria-sort", "ascending")

    await page.locator('[data-panel="gauges"]').click()
    await expect(page.locator("[data-gauge-max]").first()).toBeVisible()
    expect(await page.locator("[data-gauge]").count()).toBeGreaterThan(3)
    // The arrow keys read every chart at one time, as the pointer does.
    const first = page.locator("[data-gauge] figcaption").first()
    await expect(first).toContainText("max")
    await page.locator("[data-gauge-charts]").focus()
    await page.keyboard.press("End")
    await expect(first).toContainText("T+6:00")
    await page.keyboard.press("ArrowLeft")
    await expect(first).toContainText("T+5:56")
  })

  test("the parameters say which were not filled in", async ({ page }) => {
    await openTsunami(page, { event: true, locale: "zh-TW" })
    await runToTheEnd(page)
    await page.locator('[data-panel="parameters"]').click()
    const from = (key: string) =>
      page.locator(`[data-parameter="${key}"] [data-provenance]`).first()
    await expect(from("lat")).toHaveAttribute("data-provenance", "event")
    await expect(from("rigidity_gpa")).toHaveAttribute(
      "data-provenance",
      "default"
    )
    await expect(from("rigidity_gpa")).toHaveText("預設")
    const words = await page
      .locator("[data-tsunami-parameters] [data-provenance]")
      .evaluateAll((nodes) => [
        ...new Set(nodes.map((node) => node.getAttribute("data-provenance"))),
      ])
    expect(words).toEqual(
      expect.arrayContaining(["event", "derived", "default"])
    )
    // No name went through untranslated.
    const list = page.locator("[data-tsunami-parameters] table")
    expect(await list.innerText()).not.toMatch(/tsunami\.|_[a-z]/)
    await expect(page.locator("[data-tsunami-credits]")).toContainText("GEBCO")
    await expect(page.locator("[data-tsunami-disclaimer]")).toContainText(
      "模擬結果，非官方海嘯警報"
    )
  })

  test("a finished tab is copied to change it, and its picture is saved", async ({
    page,
  }) => {
    await openTsunami(page, { event: true })
    await runToTheEnd(page)
    await expect(field(page, "mw").getByRole("textbox")).toBeDisabled()
    await page.locator("[data-tsunami-share]").click()
    await expect(page.locator("[data-tsunami-share-preview]")).toBeVisible()
    await page.locator('[data-tsunami-share-theme="light"]').click()
    await page.locator("[data-tsunami-share-save]").click()
    await expect
      .poll(async () => (await calls(page)).at(-1)?.command)
      .toBe("save")
    const saved = (await calls(page)).at(-1)!.argument as {
      theme: string
      defaultName: string
    }
    expect(saved.theme).toBe("light")
    expect(saved.defaultName).toMatch(/^tsunami_.*_light\.png$/)
    await page.keyboard.press("Escape")
    await page.locator("[data-tsunami-copy]").click()
    await expect(tabs(page)).toHaveCount(2)
    await expect(field(page, "mw").getByRole("textbox")).toBeEnabled()
  })
})

for (const { width, height } of [
  { width: 1280, height: 860 },
  { width: 960, height: 640 },
]) {
  for (const [locale, theme] of [
    ["zh-TW", "dark"],
    ["en", "light"],
    ["ja", "dark"],
  ] as const) {
    test(`nothing is cut at ${width}×${height}, ${locale}, ${theme}`, async ({
      page,
    }) => {
      await openTsunami(page, { event: true, locale, theme, width, height })
      await expect(mark(page, "length_km")).toBeVisible()
      await assertFits(page)
      await runToTheEnd(page)
      const name = `${shots}/${width}-${locale}-${theme}`
      for (const panel of ["zones", "gauges", "parameters", "diagnostics"]) {
        const tab = page.locator(`[data-panel="${panel}"]`)
        await tab.click()
        await expect(tab).toHaveAttribute("aria-selected", "true")
        // The charts measure their place first; colours fade for 120 ms.
        await page.waitForTimeout(300)
        await assertFits(page)
        await page.screenshot({ path: `${name}-${panel}.png` })
      }
    })
  }
}
