import { expect, type Page } from "@playwright/test"

/**
 * Nothing with `data-ui` overlaps another, or spills out of a clipping parent.
 * The settings modal is the only `data-overlay`; it may cover the workbench.
 * A `data-scroll` region may hold rows above or below its fold. Those rows are
 * judged by the part that is actually on screen.
 */
export async function assertLayout(page: Page) {
  const problems = await page.evaluate(() => {
    const nodes = [...document.querySelectorAll<HTMLElement>("[data-ui]")]
    const found: string[] = []
    const shown = (node: HTMLElement, rect: DOMRect) => {
      let left = rect.left
      let right = rect.right
      let top = rect.top
      let bottom = rect.bottom
      let parent = node.parentElement
      while (parent) {
        if (parent.hasAttribute("data-scroll")) {
          const box = parent.getBoundingClientRect()
          left = Math.max(left, box.left)
          right = Math.min(right, box.right)
          top = Math.max(top, box.top)
          bottom = Math.min(bottom, box.bottom)
          if (right - left <= 1 || bottom - top <= 1) {
            return null
          }
        }
        parent = parent.parentElement
      }
      return { left, right, top, bottom }
    }
    const boxes = nodes.map((node) => {
      const rect = node.getBoundingClientRect()
      const text = (node.textContent || node.getAttribute("aria-label") || "")
        .trim()
        .slice(0, 40)
      return {
        node,
        rect,
        visible: shown(node, rect),
        name: `${node.getAttribute("data-ui")}:${text}`,
      }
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
          const scrolls = parent.hasAttribute("data-scroll")
          if (
            rect.left < parentRect.left - 1 ||
            rect.right > parentRect.right + 1 ||
            (!scrolls &&
              (rect.top < parentRect.top - 1 ||
                rect.bottom > parentRect.bottom + 1))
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
        if (!a || !b || !a.visible || !b.visible) {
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
        const x =
          Math.min(a.visible.right, b.visible.right) -
          Math.max(a.visible.left, b.visible.left)
        const y =
          Math.min(a.visible.bottom, b.visible.bottom) -
          Math.max(a.visible.top, b.visible.top)
        if (x > 1 && y > 1) {
          found.push(`overlap ${a.name} | ${b.name}`)
        }
      }
    }
    return found
  })
  expect(problems).toEqual([])
}
