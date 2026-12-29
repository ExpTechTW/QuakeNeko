import { useId, useMemo, useState } from "react"

import { Button } from "@/components/ui/button.tsx"
import { Dialog, DialogClose, DialogTitle } from "@/components/ui/dialog.tsx"
import { FOCUS_RING } from "@/components/ui/focus-ring.ts"
import {
  FAULT_REFERENCES,
  type FaultReference,
  type TsunamiFault,
} from "@/engine/tsunami.ts"
import { fill } from "@/i18n/index.ts"
import { useLocale } from "@/state/provider.tsx"
import { cn } from "cn"
import {
  FAULT_COLUMNS,
  faultsMw,
  parseFaults,
  type FaultTextError,
} from "./faults.ts"
import { parameterLabel } from "./text.ts"

/** A rigidity for the magnitude shown while pasting. */
const RIGIDITY_GPA = 40

function errorLine(error: FaultTextError, t: (key: string) => string): string {
  switch (error.kind) {
    case "empty":
      return t("tsunami.faults_empty")
    case "column":
      return fill(t("tsunami.faults_no_column"), {
        column: error.column,
        name: parameterLabel(error.column, t),
      })
    case "row":
      return fill(t("tsunami.faults_bad_row"), { line: String(error.line) })
    case "range":
      return fill(t("tsunami.faults_bad_value"), {
        line: String(error.line),
        column: error.column,
      })
  }
}

/** The table as text again, to look at it or change it. */
function tableText(faults: readonly TsunamiFault[]): string {
  return faults.length === 0
    ? ""
    : [
        FAULT_COLUMNS.join("\t"),
        ...faults.map((fault) =>
          FAULT_COLUMNS.map((column) => fault[column]).join("\t")
        ),
      ].join("\n")
}

/** A source model of several rectangles, pasted from a table or a file. */
export function FaultTableDialog({
  faults,
  onTake,
  onClose,
}: {
  faults: readonly TsunamiFault[]
  onTake: (faults: TsunamiFault[]) => void
  onClose: () => void
}) {
  const { t } = useLocale()
  const id = useId()
  const [text, setText] = useState(() => tableText(faults))
  const [reference, setReference] = useState<FaultReference>(
    faults[0]?.reference ?? "top_corner"
  )
  const parsed = useMemo(() => parseFaults(text, reference), [text, reference])
  const taken = "faults" in parsed ? parsed.faults : null
  return (
    <Dialog
      size="md"
      data-modal="tsunami_faults"
      className="flex flex-col gap-2.5"
      onOpenChange={(open) => {
        if (!open) {
          onClose()
        }
      }}
    >
      <DialogTitle className="text-ui-lg">
        {t("tsunami.faults_title")}
      </DialogTitle>
      <label htmlFor={id} className="text-ui-sm text-muted-foreground">
        {t("tsunami.faults_hint")}
      </label>
      <textarea
        id={id}
        data-fault-text
        value={text}
        rows={10}
        spellCheck={false}
        placeholder={FAULT_COLUMNS.join(", ")}
        className={cn(
          "w-full resize-y rounded-[3px] border border-input bg-background p-2 font-mono text-ui-sm whitespace-pre outline-none placeholder:text-muted-foreground",
          FOCUS_RING
        )}
        onChange={(event) => setText(event.target.value)}
      />
      <label className="flex items-center gap-2 text-ui-sm">
        <span className="shrink-0 text-muted-foreground">
          {parameterLabel("reference", t)}
        </span>
        <select
          value={reference}
          className={cn(
            "h-(--control-h) min-w-0 rounded-[3px] border border-input bg-background px-1.5 outline-none",
            FOCUS_RING
          )}
          onChange={(event) =>
            setReference(event.target.value as FaultReference)
          }
        >
          {FAULT_REFERENCES.map((value) => (
            <option key={value} value={value}>
              {t(`tsunami.word_${value}`)}
            </option>
          ))}
        </select>
      </label>
      <div className="flex items-center justify-between gap-3">
        <span
          role="status"
          data-fault-status
          className={cn(
            "min-w-0 text-ui-sm",
            taken === null && text.trim() !== ""
              ? "text-danger"
              : "text-muted-foreground"
          )}
        >
          {taken !== null
            ? fill(t("tsunami.faults_used"), {
                n: String(taken.length),
                mw: faultsMw(taken, RIGIDITY_GPA).toFixed(2),
              })
            : "error" in parsed
              ? errorLine(parsed.error, t)
              : null}
        </span>
        <div className="flex shrink-0 gap-2">
          <DialogClose render={<Button variant="outline" size="sm" />}>
            {t("tsunami.cancel")}
          </DialogClose>
          <Button
            size="sm"
            data-take-faults
            disabled={taken === null}
            onClick={() => {
              if (taken !== null) {
                onTake(taken)
              }
            }}
          >
            {t("tsunami.faults_take")}
          </Button>
        </div>
      </div>
    </Dialog>
  )
}
