import {
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
  type RefObject,
} from "react"

import {
  clampSideWidth,
  type SideWidthLimits as StoreWidthLimits,
} from "@/state/workspace.ts"

export interface SideWidthLimits extends StoreWidthLimits {
  /**
   * The panel edge the handle sits on: `"right"` for a left column (dragging
   * right widens it), `"left"` for a right column (dragging left widens it).
   */
  edge: "left" | "right"
}

/**
 * The width a drag gives: `startPx` moved by `dx` on `edge`, rounded to a
 * whole pixel and clamped to the limits.
 */
export function dragWidth(
  startPx: number,
  dx: number,
  limits: SideWidthLimits
): number {
  const grown = limits.edge === "right" ? startPx + dx : startPx - dx
  return clampSideWidth(grown, limits)
}

export interface SideWidth {
  /** Put on the panel: a drag writes its width straight to the element. */
  panelRef: RefObject<HTMLElement | null>
  dragging: boolean
  /** Spread on the resize handle. */
  handle: {
    onDoubleClick: () => void
    onPointerDown: (event: ReactPointerEvent<HTMLElement>) => void
    onPointerMove: (event: ReactPointerEvent<HTMLElement>) => void
    onPointerUp: () => void
    onPointerCancel: () => void
  }
}

/**
 * The drag handle of a side column whose width the store keeps (the
 * workspace's `leftWidthPx` / `rightWidthPx`, persisted by the main window).
 * While dragging, the width is written to the panel element on each move and
 * committed once on release, so the column's content does not re-render per
 * move. A double-click resets it to the default.
 */
export function useSideWidth(
  limits: SideWidthLimits,
  width: number,
  commit: (px: number) => void
): SideWidth {
  const [dragging, setDragging] = useState(false)
  const panelRef = useRef<HTMLElement | null>(null)
  const dragRef = useRef<{
    startX: number
    startW: number
    last: number
  } | null>(null)

  const end = () => {
    const drag = dragRef.current
    dragRef.current = null
    if (drag) {
      commit(drag.last)
    }
    setDragging(false)
  }

  return {
    panelRef,
    dragging,
    handle: {
      onDoubleClick: () => commit(limits.defaultPx),
      onPointerDown: (event) => {
        if (event.button !== 0) {
          return
        }
        event.currentTarget.setPointerCapture(event.pointerId)
        dragRef.current = { startX: event.clientX, startW: width, last: width }
        setDragging(true)
      },
      onPointerMove: (event) => {
        const drag = dragRef.current
        if (!drag) {
          return
        }
        const next = dragWidth(drag.startW, event.clientX - drag.startX, limits)
        if (next === drag.last) {
          return
        }
        drag.last = next
        if (panelRef.current) {
          panelRef.current.style.width = `${next}px`
        }
      },
      onPointerUp: end,
      onPointerCancel: end,
    },
  }
}
