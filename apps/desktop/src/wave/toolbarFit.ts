/**
 * Which wave toolbar groups fit on its one line (docs/DESIGN.md, "Wave pane").
 *
 * The line reads, in both windows: time (◀ ▶ − span + ⟲), live or fit, view,
 * filter, the spectrogram's dB control, P S (review desk only), 自動挑選
 * (review desk only), then the display and row controls, the legend and the
 * overflow `⋯`. The time group, 自動挑選 and `⋯` are always on the line.
 * The other groups stay on it in this priority order, most essential first,
 * while they fit; from the first one that does not, it and every less
 * essential group move into `⋯`:
 *
 * 1. `live`: `● 即時` / `回到即時`, or `完整波形` in the review desk.
 * 2. `picks`: P and S, the review desk's manual picking.
 * 3. `filter`: its label is the only place that says how the waves are
 *    filtered.
 * 4. `view`: W S G O; the rows themselves show their view.
 * 5. `spectro`: dB and window, only while spectrogram rows show.
 * 6. `pickDisplay`: 挑選 ▾ (current event or all).
 * 7. `sort`: 排序 ▾.
 * 8. `rowHeight`: − 自動 +.
 * 9. `channels`: 頻道 (n) ▾, also in the left panel's 頻道 tab.
 * 10. `legend`: P S 理論 P 理論 S, a reading aid.
 *
 * 自動挑選, the review desk's primary action, is placed before any group:
 * with its label while that fits beside time and `⋯`, else as its icon
 * alone (then the span label gives way, as it does when even time and `⋯`
 * do not fit).
 *
 * A status (自動定位中) is no control: it takes the room left once the
 * controls are placed, and is left out when it does not fit.
 */
export const TOOLBAR_PRIORITY = [
  "live",
  "picks",
  "filter",
  "view",
  "spectro",
  "pickDisplay",
  "sort",
  "rowHeight",
  "channels",
  "legend",
] as const

export type ToolbarGroupId = (typeof TOOLBAR_PRIORITY)[number]

/** Widths in CSS pixels, as measured on the line. */
export interface ToolbarFitInput {
  /** The line's width. */
  available: number
  /** The time group and `⋯`, always on the line. */
  fixed: number
  /**
   * 自動挑選 (review desk), also always on the line: its width with its
   * label (`whole`) and with its icon alone (`icon`).
   */
  primary?: { whole: number; icon: number }
  /** Every group the window shows now; a group left out is not offered. */
  widths: Partial<Record<ToolbarGroupId, number>>
  /** The status label's width, when there is one. */
  status?: number
}

export interface ToolbarFit {
  /** On the line, in priority order. */
  shown: ToolbarGroupId[]
  /** In `⋯`, in priority order. */
  moved: ToolbarGroupId[]
  /** Whether the status label fits in the room left. */
  status: boolean
  /**
   * 自動挑選 shows its icon alone: with its label it does not fit beside
   * time and `⋯`. False when there is no 自動挑選.
   */
  primaryIcon: boolean
}

/** Sub-pixel widths add up with rounding errors; this much over still fits. */
const EPSILON = 0.01

/** The groups on the line and the ones in `⋯` (see `TOOLBAR_PRIORITY`). */
export function fitToolbar(input: ToolbarFitInput): ToolbarFit {
  let room = input.available - input.fixed
  let primaryIcon = false
  if (input.primary !== undefined) {
    primaryIcon = input.primary.whole > room + EPSILON
    room -= primaryIcon ? input.primary.icon : input.primary.whole
  }
  const shown: ToolbarGroupId[] = []
  const moved: ToolbarGroupId[] = []
  for (const id of TOOLBAR_PRIORITY) {
    const width = input.widths[id]
    if (width === undefined) {
      continue
    }
    if (moved.length === 0 && width <= room + EPSILON) {
      shown.push(id)
      room -= width
    } else {
      moved.push(id)
    }
  }
  const status = input.status !== undefined && input.status <= room + EPSILON
  return { shown, moved, status, primaryIcon }
}
