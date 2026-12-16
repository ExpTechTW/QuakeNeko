import type { CSSProperties, ReactNode } from "react"

import { useActions, useWorkspace } from "@/state/provider.tsx"
import type { PaneId } from "@/state/workspace.ts"
import { cn } from "cn"

/**
 * A pane that becomes the active pane on pointer down or hover (pane keys go
 * to it). The active pane shows a 2 px accent bar on its toolbar's left edge.
 */
export function PaneFrame({
  pane,
  className,
  style,
  children,
}: {
  pane: PaneId
  className?: string
  style?: CSSProperties
  children: ReactNode
}) {
  const actions = useActions()
  const active = useWorkspace((state) => state.activePane === pane)
  return (
    <section
      data-pane={pane}
      data-active={active ? "true" : "false"}
      className={cn("relative flex min-h-0 min-w-0 flex-col", className)}
      style={style}
      onPointerDownCapture={() => actions.setActivePane(pane)}
      onPointerEnter={() => actions.setActivePane(pane)}
    >
      {active ? (
        <span
          data-active-bar
          aria-hidden
          className="pointer-events-none absolute top-0 left-0 z-30 h-(--toolbar-h) w-[2px] bg-accent"
        />
      ) : null}
      {children}
    </section>
  )
}
