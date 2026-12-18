import { useEffect, useRef, useState, type RefObject } from "react"
import { ClockIcon, DatabaseIcon } from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { FOCUS_RING } from "@/components/ui/focus-ring.ts"
import { Spinner } from "@/components/ui/spinner.tsx"
import type { ResponseImportStats } from "@/engine/client.ts"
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

/**
 * `要如何使用這些儀器響應？`: response files dropped on the review desk.
 * 暫時使用 (focused, Enter) keeps them until QuakeNeko quits, never in the
 * response library; 保存到響應庫 imports them as Settings › Responses does.
 * Esc or 取消 imports nothing. The dialog then shows the import's counts
 * and errors, as the Settings panel shows its last import.
 */
export function ResponseImportModal({ paths }: { paths: string[] }) {
  const { t } = useLocale()
  const actions = useActions()
  const engine = useEngine()
  const first = useRef<HTMLButtonElement>(null)
  const close = useRef<HTMLButtonElement>(null)
  const [busy, setBusy] = useState<ResponseUse | null>(null)
  const [done, setDone] = useState<Done | null>(null)
  const [error, setError] = useState<string | null>(null)

  // The result replaces the options: its close button takes the focus.
  useEffect(() => {
    if (done !== null) {
      close.current?.focus()
    }
  }, [done])

  const choose = (use: ResponseUse) => {
    setBusy(use)
    setError(null)
    void importDroppedResponses(engine, paths, use)
      .then((stats) => setDone({ use, stats }))
      .catch((err: unknown) =>
        setError(err instanceof Error ? err.message : String(err))
      )
      .finally(() => setBusy(null))
  }

  const option = (use: ResponseUse) => {
    const Icon = use === "temporary" ? ClockIcon : DatabaseIcon
    return (
      <button
        type="button"
        tabIndex={0}
        ref={use === "temporary" ? first : undefined}
        data-response-use={use}
        disabled={busy !== null}
        onClick={() => choose(use)}
        className={cn(
          "flex w-full items-start gap-2 rounded-[3px] border px-2.5 py-2 text-left transition-colors disabled:opacity-50",
          use === "temporary"
            ? "border-accent/60 bg-accent/10 hover:bg-accent/15"
            : "border-border bg-raised/40 hover:bg-raised/70",
          FOCUS_RING
        )}
      >
        {busy === use ? (
          <Spinner />
        ) : (
          <Icon className="mt-px size-3.5 shrink-0 text-accent" />
        )}
        <span className="flex min-w-0 flex-col gap-0.5">
          <span className="text-ui font-medium text-foreground">
            {t(
              use === "temporary"
                ? "responses.use_temporary"
                : "responses.use_saved"
            )}
          </span>
          <span className="text-ui-sm text-muted-foreground">
            {t(
              use === "temporary"
                ? "responses.use_temporary_hint"
                : "responses.use_saved_hint"
            )}
          </span>
        </span>
      </button>
    )
  }

  return (
    <ModalShell
      kind="response_import"
      title={t("responses.use_title")}
      initialFocus={first}
    >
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
          <div className="mt-3 flex flex-col gap-1.5">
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
              data-ui="control"
              data-confirm="cancel"
              size="xs"
              variant="ghost"
              disabled={busy !== null}
              onClick={() => actions.closeModal()}
            >
              {t("confirm.cancel")}
            </Button>
          </div>
        </>
      ) : (
        <ImportDone
          done={done}
          onClose={() => actions.closeModal()}
          closeRef={close}
          t={t}
        />
      )}
    </ModalShell>
  )
}

/** The finished import: where it went, its counts and its errors. */
function ImportDone({
  done,
  onClose,
  closeRef,
  t,
}: {
  done: Done
  onClose: () => void
  closeRef: RefObject<HTMLButtonElement | null>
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
          ref={closeRef}
          data-ui="control"
          data-response-import-close
          size="xs"
          variant="default"
          onClick={onClose}
        >
          {t("action.close")}
        </Button>
      </div>
    </>
  )
}
