import { expect, test, type Page } from "@playwright/test"

import { defaultConfigView, type ConfigView } from "../src/engine/client.ts"
import type { LogEntry } from "../src/shell/LogWindow.tsx"
import type { MemoryReport } from "../src/shell/memoryView.ts"
import { blockExternal } from "./helpers-shell.ts"

// The log window (`index.html?mode=log`) talks to Tauri directly: it invokes
// `log_entries` for the snapshot, listens for `log-entry`, and subscribes to
// the live shell's notices for its theme and language (`subscribe_events`).
// The browser has no Tauri, so these tests stand in a small
// `__TAURI_INTERNALS__` that answers those calls and keeps the listener and
// the notice channel, then stream entries and notices through them the way
// Tauri delivers them. Any other command is refused and recorded, and each
// test fails on one (a call the shell does not answer for this window).

function entry(seq: number): LogEntry {
  const levels = ["info", "warn", "error", "debug"]
  return {
    seq,
    time: "12:00:00.000",
    level: levels[seq % levels.length] ?? "info",
    target: "qn_engine::monitor",
    message: `m${seq}`,
  }
}

/**
 * Opens the log window over the stand-in Tauri. With `hold`, the snapshot
 * waits for `__qnReleaseSnapshot()`.
 */
async function openLog(
  page: Page,
  snapshot: LogEntry[],
  hold = false
): Promise<void> {
  await blockExternal(page)
  await page.setViewportSize({ width: 1000, height: 700 })
  await page.addInitScript(
    ({ initial, hold }) => {
      const callbacks = new Map<number, (event: unknown) => void>()
      let next = 0
      const w = window as unknown as Record<string, unknown>
      w.__qnUnknown = []
      w.__qnTitles = []
      w.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} }
      w.__TAURI_INTERNALS__ = {
        metadata: {
          currentWindow: { label: "log" },
          currentWebview: { windowLabel: "log", label: "log" },
        },
        transformCallback(callback: (event: unknown) => void) {
          next += 1
          callbacks.set(next, callback)
          return next
        },
        invoke(cmd: string, args: Record<string, unknown>) {
          if (cmd === "log_entries") {
            if (!hold) {
              return Promise.resolve(initial)
            }
            return new Promise((resolve) => {
              w.__qnReleaseSnapshot = () => resolve(initial)
            })
          }
          if (cmd === "memory_report" && w.__qnMemory) {
            w.__qnMemoryReads = ((w.__qnMemoryReads as number) ?? 0) + 1
            return Promise.resolve(w.__qnMemory)
          }
          if (cmd === "log_dir") {
            return Promise.resolve("/tmp/quakeneko/logs")
          }
          if (cmd === "plugin:event|listen" && args.event === "log-entry") {
            const handler = callbacks.get(args.handler as number)
            w.__qnLogEmit = (payload: unknown) =>
              handler?.({ event: "log-entry", id: 1, payload })
            return Promise.resolve(1)
          }
          if (cmd === "subscribe_events") {
            // A Tauri channel: messages carry their index.
            const channel = callbacks.get((args.channel as { id: number }).id)
            let index = 0
            w.__qnNotice = (message: unknown) => {
              channel?.({ index, message })
              index += 1
            }
            return Promise.resolve(null)
          }
          if (cmd === "plugin:window|set_title") {
            // The window titles itself in its language (LogWindow.tsx).
            ;(w.__qnTitles as unknown[]).push(args.value)
            return Promise.resolve(null)
          }
          if (
            [
              "log_clear",
              "open_log_dir",
              "frontend_log",
              "plugin:event|unlisten",
            ].includes(cmd)
          ) {
            return Promise.resolve(null)
          }
          ;(w.__qnUnknown as string[]).push(cmd)
          return Promise.reject(new Error(`unknown command ${cmd}`))
        },
      }
    },
    { initial: snapshot, hold }
  )
  await page.goto("/index.html?mode=log")
  await expect(page.locator("[data-log-window]")).toBeVisible()
}

/** The commands the page sent that the stand-in Tauri does not know. */
function unknownCommands(page: Page): Promise<string[]> {
  return page.evaluate(
    () => (window as unknown as { __qnUnknown?: string[] }).__qnUnknown ?? []
  )
}

test.afterEach(async ({ page }) => {
  expect(await unknownCommands(page)).toEqual([])
})

/** Emits entries in one task, as one burst. */
async function emit(page: Page, seqs: number[]): Promise<void> {
  await page.evaluate(
    ({ seqs, entries }) => {
      const send = (window as unknown as { __qnLogEmit: (p: unknown) => void })
        .__qnLogEmit
      for (let i = 0; i < seqs.length; i += 1) {
        send(entries[i])
      }
    },
    { seqs, entries: seqs.map(entry) }
  )
}

function rowMessages(page: Page): Promise<string[]> {
  return page.evaluate(() =>
    Array.from(
      document.querySelectorAll("[data-scroll] [data-log-entry]"),
      (row) => row.children[3]?.textContent ?? ""
    )
  )
}

function range(from: number, to: number): number[] {
  return Array.from({ length: to - from + 1 }, (_, i) => from + i)
}

test("the log shows the snapshot, then streamed entries in order, skips a repeat of the last one and keeps the newest 2500", async ({
  page,
}) => {
  await openLog(page, [entry(1), entry(2), entry(3)])
  const rows = page.locator("[data-scroll] [data-log-entry]")
  await expect(rows).toHaveCount(3)
  await expect(page.locator("[data-log-window] header")).toContainText("3/3")

  await expect
    .poll(() =>
      page.evaluate(
        () => typeof (window as { __qnLogEmit?: unknown }).__qnLogEmit
      )
    )
    .toBe("function")

  // 3 repeats the snapshot's last entry; 5 repeats the one before it.
  await emit(page, [3, 4, 5, 5, 6])
  await expect(rows).toHaveCount(6)
  expect(await rowMessages(page)).toEqual(range(1, 6).map((n) => `m${n}`))
  await expect(rows.nth(3)).toHaveAttribute("data-log-entry", "info")
  await expect(rows.nth(4)).toHaveAttribute("data-log-entry", "warn")
  await expect(rows.nth(5)).toHaveAttribute("data-log-entry", "error")

  // A repeat across bursts is skipped too.
  await page.evaluate(
    () => new Promise((resolve) => requestAnimationFrame(() => resolve(null)))
  )
  await emit(page, [6, 7, 8, 9])
  await expect(rows).toHaveCount(9)
  expect(await rowMessages(page)).toEqual(range(1, 9).map((n) => `m${n}`))

  // Past 2500 only the newest stay, and the list follows the bottom.
  const burst = range(10, 2610)
  burst.splice(90, 0, 100)
  await emit(page, burst)
  // The burst goes in 500 at a time while it streams and the last 102 on the
  // next frame. The list is full after the first 2500 already, so wait for
  // the burst's last entry before reading it.
  await expect(rows.last().locator(":scope > span").nth(3)).toHaveText("m2610")
  await expect(page.locator("[data-log-window] header")).toContainText(
    "2500/2500"
  )
  const all = range(1, 2610)
  expect(await rowMessages(page)).toEqual(all.slice(-2500).map((n) => `m${n}`))
  await expect
    .poll(() =>
      page.evaluate(() => {
        const el = document.querySelector<HTMLElement>("[data-scroll]")
        return el ? el.scrollHeight - el.scrollTop - el.clientHeight : -1
      })
    )
    .toBeLessThan(2)

  // Filters and counts follow the streamed entries.
  await page.locator("[data-log-filter=error]").click()
  const errors = all.slice(-2500).filter((n) => n % 4 === 2)
  await expect(rows).toHaveCount(errors.length)
  await expect(page.locator("[data-log-window] header")).toContainText(
    `${errors.length}/2500`
  )
})

test("a full log keeps following the bottom as newer entries push the oldest out", async ({
  page,
}) => {
  await openLog(page, range(1, 2500).map(entry))
  const rows = page.locator("[data-scroll] [data-log-entry]")
  await expect(rows).toHaveCount(2500)
  const gap = () =>
    page.evaluate(() => {
      const el = document.querySelector<HTMLElement>("[data-scroll]")
      return el ? el.scrollHeight - el.scrollTop - el.clientHeight : -1
    })
  await expect.poll(gap).toBeLessThan(2)
  await expect
    .poll(() =>
      page.evaluate(
        () => typeof (window as { __qnLogEmit?: unknown }).__qnLogEmit
      )
    )
    .toBe("function")

  // The count stays at 2500 while the rows change.
  await emit(page, range(2501, 2600))
  await expect(rows.last().locator(":scope > span").nth(3)).toHaveText("m2600")
  await expect(rows).toHaveCount(2500)
  await expect.poll(gap).toBeLessThan(2)
})

test("entries streamed one task at a time draw at most once per frame", async ({
  page,
}) => {
  await openLog(page, [entry(1)])
  const rows = page.locator("[data-scroll] [data-log-entry]")
  await expect(rows).toHaveCount(1)
  await expect
    .poll(() =>
      page.evaluate(
        () => typeof (window as { __qnLogEmit?: unknown }).__qnLogEmit
      )
    )
    .toBe("function")

  // Tauri hands each event to the page in its own task. Send 120 of them a
  // few milliseconds apart, count the frames that pass, and count the commits
  // that change the list (one MutationObserver callback per commit).
  const got = await page.evaluate(
    (entries) =>
      new Promise<{ frames: number; commits: number }>((resolve) => {
        const send = (
          window as unknown as { __qnLogEmit: (p: unknown) => void }
        ).__qnLogEmit
        const scroller = document.querySelector("[data-scroll]")
        let commits = 0
        const observer = new MutationObserver(() => {
          commits += 1
        })
        if (scroller) {
          observer.observe(scroller, { childList: true })
        }
        let frames = 0
        let streaming = true
        const tick = () => {
          frames += 1
          if (streaming) {
            requestAnimationFrame(tick)
          }
        }
        requestAnimationFrame(tick)
        let i = 0
        const timer = setInterval(() => {
          send(entries[i])
          i += 1
          if (i === entries.length) {
            clearInterval(timer)
            // Let the last frame land before counting.
            requestAnimationFrame(() =>
              requestAnimationFrame(() => {
                streaming = false
                observer.disconnect()
                resolve({ frames, commits })
              })
            )
          }
        }, 2)
      }),
    range(2, 121).map(entry)
  )
  await expect(rows).toHaveCount(121)
  expect(await rowMessages(page)).toEqual(range(1, 121).map((n) => `m${n}`))
  expect(got.commits).toBeGreaterThan(0)
  expect(got.commits).toBeLessThanOrEqual(got.frames + 1)
})

test("the snapshot and Clear replace what was streamed before them, also entries not drawn yet", async ({
  page,
}) => {
  // The window's language is the engine's `general.locale`; before (or
  // without) a view it draws with the boot cache (docs/STATE.md,
  // "The first frame").
  await page.addInitScript(() =>
    localStorage.setItem(
      "qn.boot.v1",
      JSON.stringify({
        revision: 1,
        general: { locale: "en", timezone: "taipei", theme: "dark" },
      })
    )
  )
  await openLog(page, range(1, 5).map(entry), true)
  const rows = page.locator("[data-scroll] [data-log-entry]")
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          typeof (window as { __qnLogEmit?: unknown }).__qnLogEmit ===
            "function" &&
          typeof (window as { __qnReleaseSnapshot?: unknown })
            .__qnReleaseSnapshot === "function"
      )
    )
    .toBe(true)

  // Entries that arrive before the snapshot are in it: the snapshot stands,
  // also when they came in the same task, before a frame drew them.
  await emit(page, [1, 2, 3])
  await page.evaluate((entries) => {
    const w = window as unknown as {
      __qnLogEmit: (p: unknown) => void
      __qnReleaseSnapshot: () => void
    }
    for (const item of entries) {
      w.__qnLogEmit(item)
    }
    w.__qnReleaseSnapshot()
  }, [4, 5].map(entry))
  await expect(rows).toHaveCount(5)
  await page.evaluate(
    () =>
      new Promise((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve(null)))
      )
  )
  expect(await rowMessages(page)).toEqual(range(1, 5).map((n) => `m${n}`))

  await emit(page, [6])
  await expect(rows).toHaveCount(6)

  // Clear empties the list, entries received just before it included.
  await page.evaluate((entries) => {
    const w = window as unknown as { __qnLogEmit: (p: unknown) => void }
    for (const item of entries) {
      w.__qnLogEmit(item)
    }
    document.querySelector<HTMLButtonElement>('button[title="Clear"]')?.click()
  }, [7, 8].map(entry))
  await expect(rows).toHaveCount(0)
  await page.evaluate(
    () =>
      new Promise((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve(null)))
      )
  )
  await expect(rows).toHaveCount(0)
  await emit(page, [9])
  await expect(rows).toHaveCount(1)
  expect(await rowMessages(page)).toEqual(["m9"])
})

test("the log window follows a theme or language change made in another window", async ({
  page,
}) => {
  await page.addInitScript(() =>
    localStorage.setItem(
      "qn.boot.v1",
      JSON.stringify({
        revision: 1,
        general: { locale: "en", timezone: "taipei", theme: "dark" },
      })
    )
  )
  await openLog(page, [entry(1)])
  const html = page.locator("html")
  await expect(html).toHaveClass(/\bdark\b/)
  await expect(html).toHaveAttribute("lang", "en")
  // The shell sends the live shell's notices: the settings view first.
  await expect
    .poll(() =>
      page.evaluate(
        () => typeof (window as { __qnNotice?: unknown }).__qnNotice
      )
    )
    .toBe("function")

  // As the engine numbers them: the section's revision moves with it, and
  // the mirror replaces only sections whose revision changed.
  const base = defaultConfigView()
  const view = (revision: number, general: Partial<ConfigView["general"]>) => ({
    ...base,
    revision,
    section_revisions: { general: revision },
    general: { ...base.general, ...general },
  })
  const send = (config: ConfigView) =>
    page.evaluate((value) => {
      ;(window as unknown as { __qnNotice: (m: unknown) => void }).__qnNotice({
        type: "config",
        config: value,
      })
    }, config)
  await send(view(2, { locale: "en", theme: "dark" }))
  // Settings → 一般 in the main window: light, 日本語.
  await send(view(3, { locale: "ja", theme: "light" }))
  await expect(html).toHaveClass(/\blight\b/)
  await expect(html).toHaveAttribute("lang", "ja")
  // Its title follows the language too.
  await expect
    .poll(() =>
      page.evaluate(() =>
        (window as unknown as { __qnTitles: string[] }).__qnTitles.at(-1)
      )
    )
    .toMatch(/^QuakeNeko — (?!Log)/)
})

const MB = 2 ** 20

/**
 * A review desk with a large file: 40 min of use, a pick at its highest
 * 20 min ago, and the machine asleep for 5 min before that.
 */
function memoryReport(): MemoryReport {
  const now = 1_798_440_000
  const engine = {
    channels: 1464,
    samples: 167_335_200,
    waveforms: 640 * MB,
    waveforms_spare: 51 * MB,
    drawing: {
      rows: 1464,
      levels: 96 * MB,
      columns: 71 * MB,
      spectra: 0,
    },
    analysing: false,
    simulations: 0,
    simulating: false,
  }
  const idle = {
    channels: 0,
    samples: 0,
    waveforms: 0,
    waveforms_spare: 0,
    drawing: { rows: 0, levels: 0, columns: 0, spectra: 0 },
    analysing: false,
    simulations: 0,
    simulating: false,
  }
  const at = (over: Partial<MemoryReport["now"]>) => ({
    at: now,
    process: 1243 * MB,
    live: 1066 * MB,
    engines: [
      { window: "main", memory: idle },
      { window: "manual-1", memory: engine },
    ],
    tables: { stations: 488, held: MB, mapped: 3891 * MB },
    pages: 412 * MB,
    ...over,
  })
  const timeline: MemoryReport["timeline"] = []
  for (let s = 2400; s > 0; s -= 10) {
    if (s > 1500 && s < 1800) {
      continue
    }
    const pick = Math.exp(-(((s - 1200) / 120) ** 2))
    const loaded = s < 2300 ? 1 : 0.2
    timeline.push([
      now - s,
      (loaded * 1100 + pick * 1087 + 90) * MB,
      (loaded * 950 + pick * 480) * MB,
    ])
  }
  return {
    now: at({}),
    peak: at({
      at: now - 1200,
      process: 2277 * MB,
      live: 1430 * MB,
      engines: [
        { window: "main", memory: idle },
        { window: "manual-1", memory: { ...engine, analysing: true } },
      ],
    }),
    machine: 65536 * MB,
    timeline,
  }
}

async function openMemory(page: Page): Promise<void> {
  await page.addInitScript((report) => {
    ;(window as unknown as Record<string, unknown>).__qnMemory = report
  }, memoryReport())
  await openLog(page, range(1, 5).map(entry))
  await page.getByRole("tab").nth(1).click()
  await expect(page.locator("[data-memory-page]")).toBeVisible()
}

test("the memory page shows what the app takes, now and at its highest, and reads it again", async ({
  page,
}) => {
  await openMemory(page)
  const figure = (id: string) => page.locator(`[data-memory-figure="${id}"] p`)
  await expect(figure("now").last()).toHaveText("1.21 GB")
  await expect(figure("peak").last()).toHaveText("2.22 GB")
  await expect(figure("machine").last()).toHaveText("64.00 GB")

  const sizes = (id: string) =>
    page.locator(`[data-memory-row="${id}"] td.font-mono`).allTextContents()
  expect(await sizes("manual-1.all")).toEqual(["858 MB", "858 MB"])
  expect(await sizes("manual-1.waveforms")).toEqual(["640 MB", "640 MB"])
  expect(await sizes("other")).toEqual(["207 MB", "571 MB"])
  expect(await sizes("kept")).toEqual(["177 MB", "847 MB"])
  expect(await sizes("mapped")).toEqual(["3.80 GB", "3.80 GB"])
  // The live window holds nothing.
  await expect(page.locator('[data-memory-row^="main."]')).toHaveCount(0)

  const reads = () =>
    page.evaluate(
      () => (window as unknown as { __qnMemoryReads: number }).__qnMemoryReads
    )
  await expect.poll(reads, { timeout: 6000 }).toBeGreaterThanOrEqual(2)

  // Going back, the log is as it was, and its page went on taking entries.
  await emit(page, [6])
  await page.getByRole("tab").first().click()
  await expect
    .poll(() => rowMessages(page))
    .toEqual(range(1, 6).map((n) => `m${n}`))
  const before = await reads()
  await page.waitForTimeout(2500)
  expect(await reads(), "the hidden page reads nothing").toBe(before)
})

test("the timeline's readout follows the pointer and the arrow keys", async ({
  page,
}) => {
  await openMemory(page)
  const readout = page.locator("[data-memory-readout]")
  await expect(readout).toContainText("1.21 GB")
  const chart = page.locator("[data-memory-timeline]")
  const box = await chart.boundingBox()
  if (!box) {
    throw new Error("the timeline has no box")
  }
  // Half way: the pick, at its highest.
  await page.mouse.move(box.x + 56 + (box.width - 68) / 2, box.y + 60)
  await expect(readout).toContainText("2.22 GB")
  await page.mouse.move(box.x + 60, box.y - 40)
  await expect(readout).toContainText("1.21 GB")

  await chart.focus()
  await page.keyboard.press("ArrowLeft")
  await expect(readout).toContainText("1.16 GB")
  await page.keyboard.press("ArrowRight")
  await expect(readout).toContainText("1.21 GB")

  // The machine slept once, so each line has two stretches.
  const line = await chart.locator("path.stroke-foreground").getAttribute("d")
  expect(line?.match(/M/g)).toHaveLength(2)
})
