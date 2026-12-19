import type { ReactNode } from "react"

import type { ProgressFigures } from "@/shell/job.ts"
import { cn } from "cn"

/**
 * The app's one progress bar (the job bar, the review desk's scope chip,
 * the history fetch): a 3 px pill, the track `--border`, the fill
 * `--foreground` (the accent is the current selection only, docs/CHARTS.md
 * section 1.2), as long as the engine's real fraction. While the engine has
 * not said how much there is to do (`fraction` null) the whole track pulses
 * gently in opacity (`qn-progress-pulse`): nothing moves along it, so it
 * never suggests progress the engine has not reported.
 */

type DataAttributes = Record<`data-${string}`, string | undefined>

export function ProgressTrack({
  fraction,
  label,
  className,
  trackData,
  fillData,
  pulseData,
}: {
  /** 0–1 from the engine's `done / total`; null while the total is unknown. */
  fraction: number | null
  /** The accessible name: what is in progress. */
  label: string
  className?: string
  trackData?: DataAttributes
  fillData?: DataAttributes
  pulseData?: DataAttributes
}) {
  const percent =
    fraction === null ? null : Math.min(100, Math.max(0, fraction * 100))
  return (
    <div
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={percent === null ? undefined : Math.floor(percent)}
      data-progress-track
      className={cn(
        "relative h-[3px] w-full overflow-hidden rounded-full bg-border",
        className
      )}
      {...trackData}
    >
      {percent === null ? (
        <div
          data-progress-indeterminate
          className="qn-progress-pulse h-full w-full rounded-full bg-muted-foreground"
          {...pulseData}
        />
      ) : (
        <div
          data-progress-fill
          className="h-full rounded-full bg-foreground transition-[width] duration-150 ease-out"
          style={{ width: `${percent}%` }}
          {...fillData}
        />
      )}
    </div>
  )
}

/**
 * A progress bar's label, the same everywhere: the stage, then, once the
 * engine has a total, `done / total` and the percentage. Each part takes its
 * own data attributes so callers keep their hooks.
 */
export function ProgressLabel({
  stage,
  figures,
  className,
  stageClassName,
  stageData,
  countData,
  percentData,
  end,
}: {
  stage: ReactNode
  figures: ProgressFigures
  className?: string
  stageClassName?: string
  stageData?: DataAttributes
  countData?: DataAttributes
  percentData?: DataAttributes
  /** Shown after the figures, e.g. the engine's time estimate. */
  end?: ReactNode
}) {
  return (
    <span
      data-progress-label
      className={cn("flex items-baseline gap-2", className)}
    >
      <span
        data-ui="label"
        className={cn("min-w-0", stageClassName)}
        {...stageData}
      >
        {stage}
      </span>
      {figures.count !== null ? (
        <span
          data-ui="label"
          className="shrink-0 font-mono whitespace-nowrap text-muted-foreground tabular-nums"
          {...countData}
        >
          {figures.count}
        </span>
      ) : null}
      {figures.percent !== null ? (
        <span
          data-ui="label"
          className="shrink-0 font-mono whitespace-nowrap text-muted-foreground tabular-nums"
          {...percentData}
        >
          {figures.percent}
        </span>
      ) : null}
      {end}
    </span>
  )
}
