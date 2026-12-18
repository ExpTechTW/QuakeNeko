import { useEffect, useRef, useState, type RefObject } from "react"
import { ClockIcon, DatabaseIcon } from "lucide-react"

import { Button, buttonVariants } from "@/components/ui/button.tsx"
import { Dialog, DialogClose, DialogTitle } from "@/components/ui/dialog.tsx"
import { FOCUS_RING } from "@/components/ui/focus-ring.ts"
import { Spinner } from "@/components/ui/spinner.tsx"
import type { EngineClient, ResponseImportStats } from "@/engine/client.ts"
import { fill } from "@/i18n/index.ts"
import { useActions, useEngine, useLocale } from "@/state/provider.tsx"
import {
  droppedFilesLabel,
  importDroppedResponses,
  type ResponseUse,
} from "@/state/responseDrops.ts"
import { cn } from "cn"
import { ModalShell } from "./ModalShell.tsx"

/** An import that finished: where the epochs went, and its counts. */
interface Done {
  use: ResponseUse
  stats: ResponseImportStats | null
}

type ImportEngine = Pick<
  EngineClient,
  "importTemporaryResponseFiles" | "importResponseFiles"
>

/**
 * `要如何使用這些儀器響應？` on the review desk: response files dropped on
 * the window. The workspace's modal slot holds it.
 */
export function ResponseImportModal({ paths }: { paths: string[] }) {
  const { t } = useLocale()
  const actions = useActions()
  const engine = useEngine()
  const next = useRef<HTMLButtonElement>(null)
  return (
    <ModalShell
      kind="response_import"
      title={t("responses.use_title")}
      initialFocus={next}
    >
      <ResponseImportBody
        paths={paths}
        engine={engine}
        t={t}
        onClose={() => actions.closeModal()}
        nextRef={next}
      />
    </ModalShell>
  )
}

/**
 * The same question in a window without the workspace (the analysis
 * window): its own dialog, closed through `onClose`.
 */
export function ResponseImportDialog({
  paths,
  engine,
  t,
  onClose,
}: {
  paths: string[]
  engine: ImportEngine
  t: (key: string) => string
  onClose: () => void
}) {
  const next = useRef<HTMLButtonElement>(null)
  return (
    <Dialog
      onOpenChange={(open) => {
        if (!open) {
          onClose()
        }
      }}
      size="sm"
      initialFocus={next}
      data-overlay="modal"
      data-modal="response_import"
    >
      <div className="mb-3 flex shrink-0 items-center justify-between gap-2">
        <DialogTitle>{t("responses.use_title")}</DialogTitle>
        <DialogClose
          data-ui="control"
          aria-label={t("action.close")}
          className={buttonVariants({ variant: "ghost", size: "xs" })}
        >
          {t("action.close")}
        </DialogClose>
      </div>
      <ResponseImportBody
        paths={paths}
        engine={engine}
        t={t}
        onClose={onClose}
        nextRef={next}
      />
    </Dialog>
  )
}

/**
 * The question's two steps. First the files and the choice: 暫時使用
 * (selected at first) keeps them until QuakeNeko quits, never in the
 * response library; 保存到響應庫 imports them as Settings › Responses does.
 * 下一步 (focused, so Enter takes the selected choice) imports. There is no
 * cancel button: the dialog's 關閉 imports nothing. Then the import's counts
 * and errors, and 完成.
 */
export function ResponseImportBody({
  paths,
  engine,
  t,
  onClose,
  nextRef,
}: {
  paths: string[]
  engine: ImportEngine
  t: (key: string) => string
  onClose: () => void
  nextRef: RefObject<HTMLButtonElement | null>
}) {
  const finish = useRef<HTMLButtonElement>(null)
  const [use, setUse] = useState<ResponseUse>("temporary")
  const [busy, setBusy] = useState(false)
  const [done, setDone] = useState<Done | null>(null)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    if (done !== null) {
      finish.current?.focus()
    }
  }, [done])

  const run = () => {
    setBusy(true)
    setError(null)
    void importDroppedResponses(engine, paths, use)
      .then((stats) => setDone({ use, stats }))
      .catch((err: unknown) =>
        setError(err instanceof Error ? err.message : String(err))
      )
      .finally(() => setBusy(false))
  }

  const option = (value: ResponseUse) => {
    const Icon = value === "temporary" ? ClockIcon : DatabaseIcon
    const selected = use === value
    return (
      <button
        type="button"
        tabIndex={0}
        role="radio"
        aria-checked={selected}
        data-response-use={value}
        disabled={busy}
        onClick={() => setUse(value)}
        className={cn(
          "flex w-full items-start gap-2 rounded-[3px] border px-2.5 py-2 text-left transition-colors disabled:opacity-50",
          selected
            ? "border-accent/70 bg-accent/10"
            : "border-border bg-raised/40 hover:bg-raised/70",
          FOCUS_RING
        )}
      >
        <span
          aria-hidden
          className={cn(
            "mt-0.5 flex size-3 shrink-0 items-center justify-center rounded-full border",
            selected ? "border-accent" : "border-muted-foreground"
          )}
        >
          {selected ? (
            <span className="size-1.5 rounded-full bg-accent" />
          ) : null}
        </span>
        <span className="flex min-w-0 flex-col gap-0.5">
          <span className="flex items-center gap-1.5 text-ui font-medium text-foreground">
            <Icon className="size-3.5 shrink-0 text-accent" />
            {t(
              value === "temporary"
                ? "responses.use_temporary"
                : "responses.use_saved"
            )}
          </span>
          <span className="text-ui-sm text-muted-foreground">
            {t(
              value === "temporary"
                ? "responses.use_temporary_hint"
                : "responses.use_saved_hint"
            )}
          </span>
        </span>
      </button>
    )
  }

  return (
    <>
      <p
        data-response-import-files
        className="text-ui-sm break-words text-muted-foreground"
      >
        {fill(
          t("responses.use_files"),
          droppedFilesLabel(paths, t("confirm.separator"))
        )}
      </p>
      {done === null ? (
        <>
          <div
            role="radiogroup"
            aria-label={t("responses.use_title")}
            className="mt-3 flex flex-col gap-1.5"
          >
            {option("temporary")}
            {option("saved")}
          </div>
          {error ? (
            <p
              data-response-import-error
              className="mt-2 text-ui-sm text-danger"
            >
              {error}
            </p>
          ) : null}
          <div className="mt-4 flex items-center justify-end gap-1">
            <Button
              ref={nextRef}
              data-ui="control"
              data-response-import-next
              size="xs"
              variant="default"
              disabled={busy}
              onClick={run}
              className="gap-1.5"
            >
              {busy ? <Spinner /> : null}
              {t("action.next")}
            </Button>
          </div>
        </>
      ) : (
        <ImportDone done={done} onClose={onClose} finishRef={finish} t={t} />
      )}
    </>
  )
}

/** The finished import: where it went, its counts and its errors. */
function ImportDone({
  done,
  onClose,
  finishRef,
  t,
}: {
  done: Done
  onClose: () => void
  finishRef: RefObject<HTMLButtonElement | null>
  t: (key: string) => string
}) {
  const stats = done.stats
  return (
    <>
      <p
        data-response-import-result={done.use}
        className="mt-3 rounded-[2px] border border-ok/40 bg-ok/10 px-2 py-1 font-mono text-micro text-foreground"
      >
        <span className="block font-sans text-ui-sm">
          {t(
            done.use === "temporary"
              ? "responses.temporary_title"
              : "responses.section_title"
          )}
        </span>
        {stats
          ? fill(t("responses.import_result"), {
              files: String(stats.files_scanned),
              added: String(stats.added),
              replaced: String(stats.replaced),
            })
          : null}
      </p>
      {stats && stats.errors.length > 0 ? (
        <ul
          data-response-import-errors
          className="mt-1.5 max-h-32 overflow-y-auto text-micro break-words text-warn"
        >
          {stats.errors.map((line, i) => (
            <li key={i}>{line}</li>
          ))}
        </ul>
      ) : null}
      <div className="mt-4 flex items-center justify-end gap-1">
        <Button
          ref={finishRef}
          data-ui="control"
          data-response-import-done
          size="xs"
          variant="default"
          onClick={onClose}
        >
          {t("action.done")}
        </Button>
      </div>
    </>
  )
}
