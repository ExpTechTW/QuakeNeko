import { useEffect, useRef, useState, type ReactNode } from "react"

import { Button } from "@/components/ui/button.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type { EventView, MessageView } from "@/engine/client.ts"
import { fill, translate, type Locale } from "@/i18n/index.ts"
import { useRootPx } from "@/lib/density.ts"
import { useSessionSelector } from "@/state/provider.tsx"
import {
  jobText,
  shownProgress,
  stageHandover,
  type JobProgress,
} from "./job.ts"

/** The bar's height at compact; it is one list row (`--list-row`) tall. */
const BAR_PX = 24
const HOLD_MS = 3000
const SLIDE_MS = 120
/** A real pick can finish in a few hundred ms. Keep it readable. */
const MIN_RUN_MS = 700
/** How long a stage stays on the bar at its full count before the next one. */
const FULL_MS = 400

/**
 * Centre-column job bar. Stage, count and fraction come from the session's
 * `jobProgress` (the event's `progress`, which progress-only notices do not
 * pass on through `event`). After the job ends, the event message stays for
 * 3 s, then the bar collapses.
 */
export function JobBar({
  event,
  locale,
  onCancel,
}: {
  event: EventView | null
  locale: Locale
  onCancel: () => void
}) {
  const t = (key: string) => translate(locale, key)
  const live = useSessionSelector((state) => state.jobProgress)
  const startedAt = useRef<number | null>(null)
  const lastProgress = useRef(live)
  const drawn = useRef<JobProgress | null>(null)
  const fullSince = useRef<number | null>(null)
  const [, wake] = useState(0)
  const now = performance.now()
  if (live) {
    startedAt.current ??= now
    lastProgress.current = live
  }
  const next =
    startedAt.current === null
      ? live
      : shownProgress(
          live,
          lastProgress.current,
          now - startedAt.current,
          (event?.message ?? null) !== null,
          MIN_RUN_MS
        )
  const handover = stageHandover(
    next,
    drawn.current,
    fullSince.current,
    now,
    FULL_MS
  )
  const progress = handover.progress
  if (progress && progress.total > 0 && progress.done >= progress.total) {
    const same =
      drawn.current !== null &&
      drawn.current.stage === progress.stage &&
      drawn.current.done === progress.done &&
      drawn.current.total === progress.total
    if (!same) {
      fullSince.current = now
    }
  } else {
    fullSince.current = null
  }
  drawn.current = progress
  if (!progress) {
    startedAt.current = null
  }
  const until = handover.until
  useEffect(() => {
    if (until === null) {
      return undefined
    }
    const left = until - performance.now()
    const id = window.setTimeout(
      () => wake((n) => n + 1),
      Math.max(left, 0) + 16
    )
    return () => window.clearTimeout(id)
  }, [until])
  useEffect(() => {
    if (live || startedAt.current === null) {
      return undefined
    }
    const left = MIN_RUN_MS - (performance.now() - startedAt.current)
    const id = window.setTimeout(
      () => wake((n) => n + 1),
      Math.max(left, 0) + 16
    )
    return () => window.clearTimeout(id)
  }, [live])
  const [phase, setPhase] = useState<"idle" | "run" | "hold">("idle")
  const [hold, setHold] = useState<MessageView | null>(null)
  const [height, setHeight] = useState(0)
  const [present, setPresent] = useState(false)
  const barPx = useRootPx("--list-row", BAR_PX)

  if (progress) {
    if (phase !== "run") {
      setPhase("run")
    }
    if (hold !== null) {
      setHold(null)
    }
  } else if (phase === "run") {
    const message = event?.message ?? null
    if (message) {
      setPhase("hold")
      setHold(message)
    } else {
      setPhase("idle")
    }
  } else if (phase === "hold" && hold === null) {
    setPhase("idle")
  }

  const open = progress !== null || hold !== null

  useEffect(() => {
    if (hold === null) {
      return undefined
    }
    const id = window.setTimeout(() => setHold(null), HOLD_MS)
    return () => window.clearTimeout(id)
  }, [hold])

  useEffect(() => {
    if (open) {
      setPresent(true)
      const id = window.requestAnimationFrame(() => setHeight(barPx))
      return () => window.cancelAnimationFrame(id)
    }
    setHeight(0)
    const id = window.setTimeout(() => setPresent(false), SLIDE_MS)
    return () => window.clearTimeout(id)
  }, [open, barPx])

  if (!present && !open) {
    return null
  }

  let body: ReactNode = null
  if (progress) {
    const text = jobText(progress, t)
    body = (
      <>
        <Spinner className="text-accent" />
        <span
          data-ui="label"
          data-job-stage
          className="shrink-0 whitespace-nowrap"
        >
          {text.stage}
        </span>
        {text.count ? (
          <span
            data-ui="label"
            data-job-count
            className="shrink-0 font-mono whitespace-nowrap text-muted-foreground tabular-nums"
          >
            {text.count}
          </span>
        ) : null}
        <span className="min-w-0 flex-1" />
        <Button
          data-ui="control"
          data-job-cancel
          size="xs"
          variant="ghost"
          onClick={onCancel}
        >
          {t("job.cancel")}
        </Button>
        <div
          data-job-track
          className="absolute inset-x-0 bottom-0 h-[2px] overflow-hidden bg-border"
        >
          {text.fraction === null ? (
            <div data-job-indeterminate className="qn-indet h-full bg-accent" />
          ) : (
            <div
              data-job-fraction
              className="h-full bg-accent"
              style={{ width: `${text.fraction * 100}%` }}
            />
          )}
        </div>
      </>
    )
  } else if (hold) {
    body = (
      <span
        data-ui="label"
        data-job-message
        className="min-w-0 flex-1 truncate"
      >
        {fill(t(hold.key), hold.args)}
      </span>
    )
  }

  return (
    <div
      data-job-bar
      className="min-h-0 shrink-0 overflow-hidden bg-panel transition-[height] duration-[120ms] ease-linear"
      style={{ height }}
    >
      <div className="relative flex h-(--list-row) items-center gap-2 px-2 text-ui">
        {body}
      </div>
    </div>
  )
}
