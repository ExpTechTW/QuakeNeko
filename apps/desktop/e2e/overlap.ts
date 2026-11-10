import { expect, type Page } from "@playwright/test"

/**
 * Nothing with `data-ui` overlaps another, or spills out of a clipping parent.
 * The settings modal is the only `data-overlay`; it may cover the workbench.
 */
export async function assertLayout(page: Page) {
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
        if (!a || !b) {
          continue
        }
        if (a.node.contains(b.node) || b.node.contains(a.node)) {
          continue
        }
        const overlayA = a.node.closest("[data-overlay]")
        const overlayB = b.node.closest("[data-overlay]")
        if (
          (overlayA && !overlayA.contains(b.node)) ||
          (overlayB && !overlayB.contains(a.node))
        ) {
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
