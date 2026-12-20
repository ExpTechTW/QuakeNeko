import { fill } from "@/i18n/index.ts"

export interface JobProgress {
  stage: string
  done: number
  total: number
}

/**
 * The figures every progress bar's label shows (`components/ProgressBar.tsx`):
 * `done / total` (or the stage's own counted text) and the percentage, both
 * null while the engine has not said how much there is to do.
 */
export interface ProgressFigures {
  /** Null when `total` is 0: the bar is indeterminate. */
  fraction: number | null
  /** `3 / 8`, or a stage's own `3 / 8 stations`; null without a total. */
  count: string | null
  /** `38%`; null without a total. */
  percent: string | null
}

/**
 * The whole percentage of `done` out of `total`, never 100 before the work
 * is done (199 / 200 is 99, not a rounded 100); null without a total.
 */
export function progressPercent(done: number, total: number): number | null {
  const fraction = jobFraction(done, total)
  if (fraction === null) {
    return null
  }
  return fraction >= 1 ? 100 : Math.min(99, Math.round(fraction * 100))
}

/** `done` of `total` as a progress label's figures, with `counted` as the count when given. */
export function progressFigures(
  done: number,
  total: number,
  counted: string | null = null
): ProgressFigures {
  const fraction = jobFraction(done, total)
  const percent = progressPercent(done, total)
  if (fraction === null || percent === null) {
    return { fraction: null, count: null, percent: null }
  }
  return {
    fraction,
    count: counted ?? `${done} / ${total}`,
    percent: `${percent}%`,
  }
}

export interface JobText extends ProgressFigures {
  stage: string
}

/**
 * What the job bar draws for one engine progress notice: the stage, and
 * once the engine has a total its count (in channels while loading, in
 * stations while picking, adding global stations or picking distant ones,
 * a bare `done / total` otherwise) and percentage.
 */
export function jobText(
  progress: JobProgress,
  t: (key: string) => string
): JobText {
  const countKey =
    progress.stage === "picking" ||
    progress.stage === "global_adding" ||
    progress.stage === "far_picking" ||
    progress.stage === "far_repicking"
      ? "job.stations"
      : progress.stage === "loading"
        ? "job.channels"
        : null
  const counted =
    countKey === null
      ? null
      : fill(t(countKey), {
          done: String(progress.done),
          total: String(progress.total),
        })
  return {
    stage: t(`job.${progress.stage}`),
    ...progressFigures(progress.done, progress.total, counted),
  }
}

/** Share of the bar to fill. Null means the total is unknown (an indeterminate bar). */
export function jobFraction(done: number, total: number): number | null {
  if (!(total > 0) || !Number.isFinite(done) || !Number.isFinite(total)) {
    return null
  }
  return Math.min(1, Math.max(0, done / total))
}

/**
 * The progress the bar draws. While a job runs, the engine's live progress.
 * Once it has ended, its final message takes over at once: holding the last
 * progress then would show a count the engine has already passed (several
 * notices can land in one frame). Only a job that ends without a message keeps
 * its last progress until it has been visible for `minMs`, so it does not flash.
 */
export function shownProgress(
  live: JobProgress | null,
  last: JobProgress | null,
  visibleMs: number,
  hasMessage: boolean,
  minMs: number
): JobProgress | null {
  if (live) {
    return live
  }
  if (hasMessage || !(visibleMs < minMs)) {
    return null
  }
  return last
}

/** What the bar draws now, and until when it holds it (null: not holding). */
export interface Handover {
  progress: JobProgress | null
  until: number | null
}

/**
 * The engine starts the next stage in the same instant the previous count
 * reaches its total (the last channels settle together, the last station is
 * picked), so the full count was never drawn and the bar seemed to skip from
 * 16 / 24 to the next stage. A stage only moves on once its work is done, so
 * when the stage changes the bar first shows the previous one at its total, for
 * `minMs` from when that full count was first drawn (`fullSince`). A job that
 * ends before its count is full (cancelled, failed) is not shown as finished.
 */
export function stageHandover(
  next: JobProgress | null,
  drawn: JobProgress | null,
  fullSince: number | null,
  now: number,
  minMs: number
): Handover {
  const pass = { progress: next, until: null }
  if (!drawn || !(drawn.total > 0) || (next && next.stage === drawn.stage)) {
    return pass
  }
  const full = drawn.done >= drawn.total
  if (!next && !full) {
    return pass
  }
  const until = (full ? (fullSince ?? now) : now) + minMs
  if (!(now < until)) {
    return pass
  }
  return { progress: { ...drawn, done: drawn.total }, until }
}

export interface HistoryProgressDisplay {
  stageLabel: string
  fraction: number | null
  percent: number | null
  done: number
  total: number
  etaLabel: string | null
}

/** Formats an estimated remaining duration in seconds into a short localized label. */
export function formatEta(
  etaS: number | null | undefined,
  t: (key: string) => string
): string | null {
  if (typeof etaS !== "number" || !Number.isFinite(etaS) || etaS < 0) {
    return null
  }
  const secs = Math.ceil(etaS)
  if (secs <= 1) {
    return t("history.eta_soon")
  }
  if (secs < 60) {
    return fill(t("history.eta_seconds"), { s: String(secs) })
  }
  const m = Math.floor(secs / 60)
  const s = secs % 60
  return fill(t("history.eta_minutes"), { m: String(m), s: String(s) })
}

export function historyProgressDisplay(
  progress:
    | {
        stage: string
        done: number
        total: number
        eta_s: number | null
      }
    | null
    | undefined,
  t: (key: string) => string
): HistoryProgressDisplay {
  const stage = progress?.stage ?? "waveforms"
  const stageLabel =
    stage === "discovering"
      ? t("history.stage_discovering")
      : stage === "responses"
        ? t("history.stage_responses")
        : stage === "fallback"
          ? t("history.stage_fallback")
          : t("history.loading")
  const done = progress?.done ?? 0
  const total = progress?.total ?? 0
  const fraction = jobFraction(done, total)
  const percent = progressPercent(done, total)
  const etaLabel = formatEta(progress?.eta_s ?? null, t)
  return { stageLabel, fraction, percent, done, total, etaLabel }
}
