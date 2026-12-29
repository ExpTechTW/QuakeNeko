import { Share2Icon } from "lucide-react"

import { ProgressLabel, ProgressTrack } from "@/components/ProgressBar.tsx"
import { StatusIcon } from "@/components/StatusIcon.tsx"
import { Button } from "@/components/ui/button.tsx"
import type { TsunamiOutcome, TsunamiRunView } from "@/engine/tsunami.ts"
import { fill } from "@/i18n/index.ts"
import { progressFigures } from "@/shell/job.ts"
import { useLocale } from "@/state/provider.tsx"
import { heightText } from "./MapReadout.tsx"
import {
  afterText,
  countedText,
  durationText,
  errorText,
  etaText,
} from "./text.ts"

/** A run that goes on: its stage and figures as the engine counts them. */
function Going({
  run,
  duration,
  onCancel,
}: {
  run: TsunamiRunView
  /** The time to simulate, s; null when the page does not know it. */
  duration: number | null
  onCancel: () => void
}) {
  const { t } = useLocale()
  const queued = run.state === "queued"
  const stage = queued
    ? t("tsunami.state_queued")
    : run.stage === null
      ? t("tsunami.state_running")
      : t(`tsunami.stage_${run.stage}`)
  const figures = progressFigures(run.done, run.total, countedText(run, t))
  return (
    <div className="flex items-center gap-3 px-3 py-1.5">
      <div className="flex min-w-0 flex-1 flex-col gap-1">
        <div className="flex flex-wrap items-baseline justify-between gap-x-3 text-ui-sm">
          <ProgressLabel
            stage={stage}
            stageData={{ "data-tsunami-stage": run.stage ?? run.state }}
            figures={figures}
          />
          <span className="flex flex-wrap gap-x-3 text-muted-foreground">
            {run.stage === "solve" ? (
              <span data-tsunami-simulated>
                {fill(t("tsunami.simulated"), {
                  time:
                    duration === null
                      ? afterText(run.simulated_s)
                      : `${afterText(run.simulated_s)} / ${afterText(duration)}`,
                })}
              </span>
            ) : null}
            {queued ? null : (
              <span data-tsunami-eta className="text-foreground">
                {etaText(run, t)}
              </span>
            )}
          </span>
        </div>
        <ProgressTrack
          fraction={figures.fraction}
          label={stage}
          className="w-full"
        />
      </div>
      <Button
        size="sm"
        variant="outline"
        data-tsunami-cancel
        onClick={onCancel}
      >
        {t("tsunami.cancel")}
      </Button>
    </div>
  )
}

/** The line over the map: the progress of a run, how it ended, or what to do. */
export function RunStatus({
  run,
  outcome,
  duration,
  onCancel,
  onShare,
}: {
  run: TsunamiRunView | undefined
  outcome: TsunamiOutcome | null
  duration: number | null
  onCancel: () => void
  onShare: () => void
}) {
  const { t } = useLocale()
  if (run?.state === "queued" || run?.state === "running") {
    return (
      <div data-tsunami-status={run.state} className="border-b bg-panel">
        <Going run={run} duration={duration} onCancel={onCancel} />
      </div>
    )
  }
  return (
    <div
      data-tsunami-status={run?.state ?? "form"}
      className="flex min-h-[calc(var(--control-h)+12px)] items-center gap-2 border-b bg-panel px-3 py-1 text-ui-sm"
    >
      {run === undefined ? (
        <span className="text-muted-foreground">{t("tsunami.map_hint")}</span>
      ) : run.state === "done" && outcome !== null ? (
        <>
          <StatusIcon level="ok" />
          <span className="min-w-0 flex-1">
            {fill(t("tsunami.done_line"), {
              height: heightText(outcome.limits.max_eta),
              hours: afterText(outcome.setup.duration_s),
              elapsed: durationText(outcome.diagnostics.elapsed_s, t),
            })}
          </span>
          <Button
            size="sm"
            variant="outline"
            data-tsunami-share
            aria-haspopup="dialog"
            onClick={onShare}
          >
            <Share2Icon />
            {t("tsunami.share")}
          </Button>
        </>
      ) : run.state === "failed" ? (
        <>
          <StatusIcon level="danger" />
          <span role="alert" className="text-danger">
            {run.error === null
              ? t("tsunami.state_failed")
              : errorText(run.error, t)}
          </span>
        </>
      ) : (
        <>
          <StatusIcon level="none" />
          <span className="text-muted-foreground">
            {t(`tsunami.state_${run.state}`)}
          </span>
        </>
      )}
    </div>
  )
}
