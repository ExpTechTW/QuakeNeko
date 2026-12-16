import type { ReactNode } from "react"

import { useAppMode } from "@/state/provider.tsx"
import { useCompactViewport } from "./layout.ts"
import { ReviewDeskEffects } from "./ReviewDesk.tsx"

/**
 * The one shell of the live window (the monitor wall) and the manual window
 * (the review desk), so the two read as one app (docs/UI_REDESIGN.md 3):
 * the top bar, three columns (left tabs, wave pane, right column) and the
 * status bar. Below 900 × 440 px only the wave pane shows
 * (`useCompactViewport`). The panels change only when the user changes
 * them. `children` (modals, global keys, effects) come last, after the
 * panes, so their effects run after the panes' ones.
 */
export function AppShell({
  topBar,
  left,
  centre,
  compactCentre,
  right,
  statusBar,
  children,
}: {
  topBar: ReactNode
  left: ReactNode
  centre: ReactNode
  /** The wave pane alone, below the compact size. */
  compactCentre: ReactNode
  right: ReactNode
  statusBar: ReactNode
  children?: ReactNode
}) {
  const mode = useAppMode()
  const compact = useCompactViewport()

  return (
    <div
      data-app-mode={mode}
      data-compact={compact ? "true" : "false"}
      className="flex h-svh flex-col overflow-hidden bg-background text-[12px] text-foreground"
    >
      {/* Before the panes: a hand-off is the desk's before any pane loads it. */}
      {mode === "manual" ? <ReviewDeskEffects /> : null}
      {compact ? (
        <main className="flex min-h-0 min-w-0 flex-1 flex-col">
          {compactCentre}
        </main>
      ) : (
        <>
          {topBar}
          <div className="flex min-h-0 flex-1">
            {left}
            <main className="flex min-h-0 min-w-0 flex-1 flex-col">
              {centre}
            </main>
            {right}
          </div>
          {statusBar}
        </>
      )}
      {children}
    </div>
  )
}

/**
 * The top bar's field order, the same in both windows: brand, role chip
 * (`即時`, `審閱 #1 …`), data (the source, or the data scope), the monitor
 * (live only), `跳到時間 ⌘G`; then, at the right, the unread problems
 * (`⚠ n`), the window's actions (`開啟審閱台`, or `⟲ ⟳ │ 儲存 ⌘S`) and its
 * tools (log, Settings). 36 px.
 */
export function TopBarFrame({
  brand,
  role,
  notice = null,
  data,
  monitor = null,
  time,
  problems = null,
  actions,
  tools,
}: {
  brand: ReactNode
  role: ReactNode
  /** Beside the role chip: `重啟更新 {version}` once an update is staged. */
  notice?: ReactNode
  data: ReactNode
  monitor?: ReactNode
  time: ReactNode
  /** `⚠ n` while problems are unread; nothing otherwise. */
  problems?: ReactNode
  actions: ReactNode
  tools: ReactNode
}) {
  return (
    <header className="flex h-9 shrink-0 items-center gap-3 border-b bg-panel px-2">
      <div className="flex shrink-0 items-center gap-1.5">
        {brand}
        {role}
        {notice}
      </div>
      {data}
      {monitor}
      {time}
      <div className="min-w-0 flex-1" />
      {problems}
      {actions}
      <div className="flex shrink-0 items-center gap-0.5">{tools}</div>
    </header>
  )
}
