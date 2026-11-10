import { fill } from "@/i18n/index.ts"

export interface JobProgress {
  stage: string
  done: number
  total: number
}

export interface JobText {
  stage: string
  /** Null when this stage has no count, or `total` is 0. */
  count: string | null
  /** Null when `total` is 0: the bar is indeterminate. */
  fraction: number | null
}

/**
 * What the job bar draws for one engine progress notice.
 * `fraction` is null when the stage has no count yet.
 */
export function jobText(
  progress: JobProgress,
  t: (key: string) => string
): JobText {
  const fraction = jobFraction(progress.done, progress.total)
  const countKey =
    fraction === null
      ? null
      : progress.stage === "picking"
        ? "job.stations"
        : progress.stage === "loading"
          ? "job.channels"
          : null
  return {
    stage: t(`job.${progress.stage}`),
    count:
      countKey === null
        ? null
        : fill(t(countKey), {
            done: String(progress.done),
            total: String(progress.total),
          }),
    fraction,
  }
}

/** Share of the bar to fill. Null means a moving segment. */
export function jobFraction(done: number, total: number): number | null {
  if (!(total > 0) || !Number.isFinite(done) || !Number.isFinite(total)) {
    return null
  }
  return Math.min(1, Math.max(0, done / total))
}
