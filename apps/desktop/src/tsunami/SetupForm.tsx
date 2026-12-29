import { useMemo } from "react"
import { CopyIcon, PlayIcon, TriangleAlertIcon } from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type {
  TsunamiCatalog,
  TsunamiError,
  TsunamiResolution,
  TsunamiSetup,
} from "@/engine/tsunami.ts"
import { fill } from "@/i18n/index.ts"
import { FaultPart } from "./FaultPart.tsx"
import type { Form } from "./Field.tsx"
import type { Draft, InvalidField } from "./form.ts"
import { GridPart } from "./GridPart.tsx"
import { ModelPart } from "./ModelPart.tsx"
import { SourcePart } from "./SourcePart.tsx"
import {
  countText,
  durationText,
  errorText,
  megabytes,
  parameterLabel,
  type TextContext,
} from "./text.ts"

/** What the run will cost; the time only once the model's speed is measured. */
function Cost({
  resolution,
  t,
}: {
  resolution: TsunamiResolution
  t: (key: string) => string
}) {
  const {
    cells,
    steps,
    estimate_s: seconds,
    download_bytes: download,
  } = resolution
  return (
    <dl
      data-tsunami-cost
      className="flex flex-wrap gap-x-3 gap-y-0.5 text-micro text-muted-foreground"
    >
      <div className="flex gap-1">
        <dt>{t("tsunami.cost_cells")}</dt>
        <dd className="font-mono text-foreground">{countText(cells)}</dd>
      </div>
      {steps === null ? null : (
        <div className="flex gap-1">
          <dt>{t("tsunami.cost_steps")}</dt>
          <dd className="font-mono text-foreground">{countText(steps)}</dd>
        </div>
      )}
      <div className="flex gap-1">
        <dt>{t("tsunami.cost_time")}</dt>
        <dd className="text-foreground">
          {seconds === null
            ? t("tsunami.cost_unknown")
            : fill(t("tsunami.about"), { time: durationText(seconds, t) })}
        </dd>
      </div>
      {download === null || download <= 0 ? null : (
        <div className="flex gap-1">
          <dt>{t("tsunami.cost_download")}</dt>
          <dd className="font-mono text-foreground">{megabytes(download)}</dd>
        </div>
      )}
    </dl>
  )
}

/** Why the run cannot start, or null. */
function obstacle(
  resolution: TsunamiResolution | null,
  invalid: ReadonlySet<InvalidField>,
  t: (key: string) => string
): string | null {
  const [first] = invalid
  if (first !== undefined) {
    return fill(t("tsunami.fix_value"), { name: parameterLabel(first, t) })
  }
  if (resolution === null) {
    return t("tsunami.resolving")
  }
  return resolution.error === null ? null : errorText(resolution.error, t)
}

/**
 * The left side: the form of a simulation, or the form a run was started with,
 * which then stays as it is (a copy in a new tab can be changed).
 */
export function SetupForm({
  draft,
  setup,
  resolution,
  invalid,
  catalog,
  text,
  locked,
  starting,
  failure,
  noData,
  onEdit,
  onStart,
  onCopy,
}: {
  draft: Draft
  /** The settled values that are shown: the run's own once it is done. */
  setup: TsunamiSetup | null
  resolution: TsunamiResolution | null
  invalid: ReadonlySet<InvalidField>
  catalog: TsunamiCatalog | null
  text: TextContext
  locked: boolean
  starting: boolean
  failure: TsunamiError | null
  /** The data that every simulation needs could not be loaded. */
  noData: boolean
  onEdit: (draft: Draft) => void
  onStart: () => void
  onCopy: () => void
}) {
  const { t } = text
  const settled = useMemo(
    () => new Map((setup?.parameters ?? []).map((p) => [p.key, p])),
    [setup]
  )
  const form: Form = {
    draft,
    edit: onEdit,
    settled,
    cautions: setup?.cautions ?? [],
    error: locked ? null : (resolution?.error ?? null),
    invalid,
    text,
  }
  const why = locked ? null : obstacle(resolution, invalid, t)
  return (
    <div data-tsunami-form className="flex min-h-0 flex-1 flex-col">
      <fieldset
        disabled={locked || starting}
        className="min-h-0 min-w-0 flex-1 overflow-y-auto"
      >
        <SourcePart form={form} />
        <FaultPart form={form} locked={locked} />
        <ModelPart
          form={form}
          recommended={resolution?.recommended ?? null}
          reason={resolution?.recommended_reason ?? ""}
        />
        <GridPart form={form} locked={locked} />
      </fieldset>
      <div className="flex shrink-0 flex-col gap-1.5 border-t bg-panel px-3 py-2">
        {locked ? (
          <>
            <p className="text-ui-sm text-muted-foreground">
              {t("tsunami.locked")}
            </p>
            <Button
              variant="outline"
              data-tsunami-copy
              disabled={catalog === null}
              onClick={onCopy}
            >
              <CopyIcon />
              {t("tsunami.copy")}
            </Button>
          </>
        ) : (
          <>
            {resolution?.setup != null ? (
              <Cost resolution={resolution} t={t} />
            ) : null}
            {failure !== null ? (
              <p
                role="alert"
                data-tsunami-failure
                className="text-ui-sm text-danger"
              >
                {errorText(failure, t)}
              </p>
            ) : why !== null ? (
              <p
                data-tsunami-obstacle
                className="flex items-start gap-1.5 text-ui-sm text-muted-foreground"
              >
                <TriangleAlertIcon
                  aria-hidden="true"
                  className="mt-[0.15em] size-3 shrink-0 text-warn"
                />
                {why}
              </p>
            ) : noData ? (
              <p
                data-tsunami-retry
                className="text-ui-sm text-muted-foreground"
              >
                {t("tsunami.data_retry")}
              </p>
            ) : null}
            <Button
              data-tsunami-start
              disabled={why !== null || starting}
              onClick={onStart}
            >
              {starting ? <Spinner className="size-3" /> : <PlayIcon />}
              {t("tsunami.start")}
            </Button>
          </>
        )}
      </div>
    </div>
  )
}
