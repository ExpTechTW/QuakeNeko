import { expect, test, type Page } from "@playwright/test"

const shots =
  "/private/tmp/claude-501/-Users-yuyu1015-Documents-GitHub-QuakeNeko/e005810c-34fb-477f-9d2b-fc1e6d2350dd/scratchpad/shots-m3a"

const cases = [
  { width: 1280, height: 800, theme: "dark", locale: "zh-TW" },
  { width: 1280, height: 800, theme: "light", locale: "zh-TW" },
  { width: 1280, height: 800, theme: "dark", locale: "en" },
  { width: 1280, height: 800, theme: "light", locale: "en" },
  { width: 1920, height: 1080, theme: "dark", locale: "zh-TW" },
  { width: 1920, height: 1080, theme: "light", locale: "zh-TW" },
  { width: 1920, height: 1080, theme: "dark", locale: "en" },
  { width: 1920, height: 1080, theme: "light", locale: "en" },
]

async function assertLayout(page: Page) {
  const problems = await page.evaluate(() => {
    const nodes = [...document.querySelectorAll<HTMLElement>("[data-ui]")]
    const found: string[] = []
    const boxes = nodes.map((node) => {
      const rect = node.getBoundingClientRect()
      const text = (node.textContent || node.getAttribute("aria-label") || "")
        .trim()
        .slice(0, 40)
      return { node, rect, name: `${node.getAttribute("data-ui")}:${text}` }
    })
    for (const item of boxes) {
      const { rect } = item
      if (rect.width < 1 || rect.height < 1) {
        continue
      }
      let parent = item.node.parentElement
      while (parent) {
        const style = getComputedStyle(parent)
        const hidden = (value: string) =>
          value === "hidden" ||
          value === "auto" ||
          value === "scroll" ||
          value === "clip"
        if (
          hidden(style.overflow) ||
          hidden(style.overflowX) ||
          hidden(style.overflowY)
        ) {
          const parentRect = parent.getBoundingClientRect()
          if (
            rect.left < parentRect.left - 1 ||
            rect.right > parentRect.right + 1 ||
            rect.top < parentRect.top - 1 ||
            rect.bottom > parentRect.bottom + 1
          ) {
            found.push(`clipped ${item.name}`)
          }
          break
        }
        parent = parent.parentElement
      }
    }
    for (let i = 0; i < boxes.length; i += 1) {
      for (let j = i + 1; j < boxes.length; j += 1) {
        const a = boxes[i]
        const b = boxes[j]
        if (a.node.contains(b.node) || b.node.contains(a.node)) {
          continue
        }
        if (a.rect.width < 1 || b.rect.width < 1) {
          continue
        }
        const x =
          Math.min(a.rect.right, b.rect.right) -
          Math.max(a.rect.left, b.rect.left)
        const y =
          Math.min(a.rect.bottom, b.rect.bottom) -
          Math.max(a.rect.top, b.rect.top)
        if (x > 1 && y > 1) {
          found.push(`overlap ${a.name} | ${b.name}`)
        }
      }
    }
    return found
  })
  expect(problems).toEqual([])
}

/** Tick labels sit in the strip under the plot, clear of every row band. */
async function assertAxisClearOfRows(page: Page) {
  const problems = await page.evaluate(() => {
    const plot = document.querySelector("[data-plot]")
    if (!(plot instanceof HTMLElement)) {
      return ["missing plot"]
    }
    const plotRect = plot.getBoundingClientRect()
    const rows = Math.max(1, document.querySelectorAll("[data-row]").length)
    const rowHeight = plotRect.height / rows
    const found: string[] = []
    for (const label of document.querySelectorAll<HTMLElement>("[data-tick]")) {
      const rect = label.getBoundingClientRect()
      if (rect.width < 1 || rect.height < 1) {
        continue
      }
      for (let i = 0; i < rows; i += 1) {
        const top = plotRect.top + i * rowHeight
        const bottom = top + rowHeight
        const x =
          Math.min(rect.right, plotRect.right) -
          Math.max(rect.left, plotRect.left)
        const y = Math.min(rect.bottom, bottom) - Math.max(rect.top, top)
        if (x > 1 && y > 1) {
          found.push(
            `tick ${label.textContent?.trim() ?? ""} overlaps row ${i}`
          )
        }
      }
    }
    return found
  })
  expect(problems).toEqual([])
}

/** A coverage caption is omitted unless its box sits fully inside the plot. */
async function assertCoverageLabelsInsidePlot(page: Page) {
  const problems = await page.evaluate(() => {
    const plot = document.querySelector("[data-plot]")
    if (!(plot instanceof HTMLElement)) {
      return ["missing plot"]
    }
    const plotRect = plot.getBoundingClientRect()
    const found: string[] = []
    for (const label of document.querySelectorAll<HTMLElement>(
      "[data-coverage-label]"
    )) {
      const rect = label.getBoundingClientRect()
      if (rect.width < 1 || rect.height < 1) {
        continue
      }
      if (
        rect.left < plotRect.left - 1 ||
        rect.right > plotRect.right + 1 ||
        rect.top < plotRect.top - 1 ||
        rect.bottom > plotRect.bottom + 1
      ) {
        found.push(`coverage ${label.textContent?.trim() ?? ""} outside plot`)
      }
    }
    return found
  })
  expect(problems).toEqual([])
}

/** Trace ink from the preserved WebGL bitmap. Coverage hatch stays under alpha 128. */
async function assertWaveInk(page: Page) {
  await expect
    .poll(
      async () => {
        return page.evaluate(() => {
          const gl = (window as unknown as { __QN_GL?: WebGL2RenderingContext })
            .__QN_GL
          const canvas = gl?.canvas
          if (!gl || !(canvas instanceof HTMLCanvasElement)) {
            return "no gl"
          }
          const width = canvas.width
          const height = canvas.height
          if (width < 2 || height < 2) {
            return "empty canvas"
          }
          const pixels = new Uint8Array(width * height * 4)
          gl.readPixels(0, 0, width, height, gl.RGBA, gl.UNSIGNED_BYTE, pixels)
          const rows = document.querySelectorAll("[data-row]").length
          const bands = rows > 0 ? rows : 8
          const rowHeight = Math.floor(height / bands)
          if (rowHeight < 4) {
            return "short rows"
          }
          const problems: string[] = []
          for (let row = 0; row < bands; row += 1) {
            const y0 = height - (row + 1) * rowHeight + 2
            const y1 = height - row * rowHeight - 2
            const band = y1 - y0
            let ink = 0
            let run = 0
            let widest = 0
            for (let x = 1; x < width - 1; x += 1) {
              let lit = 0
              for (let y = y0; y < y1; y += 1) {
                if (pixels[(y * width + x) * 4 + 3] > 128) {
                  lit += 1
                }
              }
              if (lit > 0) {
                ink += 1
              }
              if (lit > band * 0.7) {
                run += 1
                widest = Math.max(widest, run)
              } else {
                run = 0
              }
            }
            const plot = width - 2
            if (ink < plot * 0.5) {
              problems.push(`row ${row} ink ${ink}/${plot}`)
            }
            if (widest > 8) {
              problems.push(`row ${row} block ${widest}px`)
            }
          }
          return problems.length === 0 ? "ok" : problems.join("; ")
        })
      },
      { timeout: 15_000 }
    )
    .toBe("ok")
}

for (const item of cases) {
  test(`shell ${item.width} ${item.theme} ${item.locale}`, async ({ page }) => {
    await page.setViewportSize({ width: item.width, height: item.height })
    await page.goto(
      `/harness.html?theme=${item.theme}&locale=${item.locale}&frame=live&fixed=1&readback=1`
    )
    await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
    await assertLayout(page)
    await assertAxisClearOfRows(page)
    await assertCoverageLabelsInsidePlot(page)
    await assertWaveInk(page)
    await page.screenshot({
      path: `${shots}/${item.width}-${item.theme}-${item.locale}.png`,
    })
  })
}

test("3h frame is a waveform, not columns", async ({ page }) => {
  await page.setViewportSize({ width: 1920, height: 1080 })
  await page.goto(
    "/harness.html?theme=dark&locale=en&frame=3h&span=10800&readback=1"
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  await assertLayout(page)
  await assertAxisClearOfRows(page)
  await assertCoverageLabelsInsidePlot(page)
  await assertWaveInk(page)
  await page.screenshot({ path: `${shots}/1920-dark-en-3h.png` })
})

test("only one modal is open", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto(
    "/harness.html?theme=dark&locale=en&frame=live&fixed=1&readback=1"
  )
  await expect(page.getByText("NACB BHZ")).toBeVisible({ timeout: 15_000 })
  await page.keyboard.press("Control+k")
  await expect(page.locator("[data-overlay=modal]")).toHaveCount(1)
  await page.locator("[data-command=about]").click()
  await expect(page.locator("[data-modal=about]")).toBeVisible()
  await expect(page.locator("[data-overlay=modal]")).toHaveCount(1)
  await page.keyboard.press("Escape")
  await expect(page.locator("[data-overlay=modal]")).toHaveCount(0)
  await page.locator("[data-rail=sources]").click()
  await expect(page.locator("[data-overlay=drawer]")).toHaveCount(1)
  await expect(page.locator("[data-overlay=modal]")).toHaveCount(0)
  await page.keyboard.press("Control+k")
  await expect(page.locator("[data-overlay=drawer]")).toHaveCount(0)
  await expect(page.locator("[data-overlay=modal]")).toHaveCount(1)
})
