import { useRef, useState, type RefObject } from "react"

import { useActions, useLocale, useWorkspace } from "@/state/provider.tsx"
import { TOP_MAX_FRACTION, TOP_MIN_FRACTION } from "@/state/workspace.ts"
import { cn } from "cn"

/**
 * The bar between the top pane and the wave pane. Dragging sets the top
 * pane's share (committed on release); a double-click collapses or expands it.
 * `preview` shows the fraction while dragging.
 */
export function Splitter({
  columnRef,
  onPreview,
}: {
  columnRef: RefObject<HTMLDivElement | null>
  onPreview: (fraction: number | null) => void
}) {
  const { t } = useLocale()
  const actions = useActions()
  const collapsed = useWorkspace((state) => state.top.collapsed)
  const drag = useRef<{ pointerId: number; fraction: number } | null>(null)
  const [dragging, setDragging] = useState(false)

  function fractionAt(clientY: number): number | null {
    const rect = columnRef.current?.getBoundingClientRect()
    if (!rect || rect.height <= 0) {
      return null
    }
    const fraction = (clientY - rect.top) / rect.height
    return Math.min(TOP_MAX_FRACTION, Math.max(TOP_MIN_FRACTION, fraction))
  }

  return (
    <div
      role="separator"
      aria-orientation="horizontal"
      aria-label={t("top.splitter")}
      title={t("top.splitter")}
      data-splitter
      className={cn(
        "group relative z-10 h-[5px] shrink-0 cursor-row-resize border-y bg-panel",
        dragging && "bg-raised"
      )}
      onPointerDown={(event) => {
        if (event.button !== 0) {
          return
        }
        const fraction = fractionAt(event.clientY)
        if (fraction === null) {
          return
        }
        event.preventDefault()
        event.currentTarget.setPointerCapture(event.pointerId)
        drag.current = { pointerId: event.pointerId, fraction }
      }}
      onPointerMove={(event) => {
        const current = drag.current
        if (!current) {
          return
        }
        const fraction = fractionAt(event.clientY)
        if (fraction === null) {
          return
        }
        current.fraction = fraction
        setDragging(true)
        onPreview(fraction)
      }}
      onPointerUp={() => {
        const current = drag.current
        drag.current = null
        if (current && dragging) {
          actions.setTop({ fraction: current.fraction, collapsed: false })
        }
        setDragging(false)
        onPreview(null)
      }}
      onPointerCancel={() => {
        drag.current = null
        setDragging(false)
        onPreview(null)
      }}
      onDoubleClick={() => actions.setTop({ collapsed: !collapsed })}
    >
      <span className="absolute top-1/2 left-1/2 h-px w-8 -translate-x-1/2 -translate-y-1/2 bg-dim group-hover:bg-muted-foreground" />
    </div>
  )
}
