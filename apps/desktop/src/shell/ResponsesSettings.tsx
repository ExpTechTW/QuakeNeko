import { useCallback, useEffect, useMemo, useState } from "react"
import { isTauri } from "@tauri-apps/api/core"
import { getCurrentWebview } from "@tauri-apps/api/webview"
import {
  ClockIcon,
  DatabaseIcon,
  FolderInputIcon,
  SaveIcon,
  SearchIcon,
  Trash2Icon,
  UploadIcon,
} from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { FOCUS_RING } from "@/components/ui/focus-ring.ts"
import { SectionLabel } from "@/components/ui/section-label.tsx"
import type { EngineClient, ResponseEpochEntry } from "@/engine/client.ts"
import { localStamp } from "@/event/format.ts"
import { fill } from "@/i18n/index.ts"
import { useResponsesSummary } from "@/state/config.ts"
import {
  temporaryResponseActions,
  type TemporaryResponseActions,
} from "@/state/responseDrops.ts"
import { cn } from "cn"

function formatDate(epochS: number): string {
  return localStamp(epochS, 0).slice(0, 10)
}

function nslcLabel(row: ResponseEpochEntry): string {
  return `${row.net}.${row.sta}.${row.loc || "--"}.${row.cha}`
}

/** The most temporary epochs the section lists. */
const TEMPORARY_ROWS = 200

/**
 * `暫時使用中（關閉 QuakeNeko 後移除）`: the temporary epochs, each with a
 * 暫時 badge and 保存 / 移除, the section with 全部保存 / 全部移除.
 * Nothing when there are none.
 */
export function TemporaryResponsesSection({
  rows,
  busy,
  t,
  run,
  actions,
}: {
  rows: ResponseEpochEntry[]
  busy: boolean
  t: (key: string) => string
  /** Runs one change (the panel's busy and error handling). */
  run: (change: () => Promise<unknown>) => void
  actions: TemporaryResponseActions
}) {
  if (rows.length === 0) {
    return null
  }
  return (
    <div
      data-temporary-responses
      className="mt-2.5 rounded-[2px] border border-accent/40 bg-accent/5 p-2"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="inline-flex items-center gap-1.5 text-ui-sm font-medium text-foreground">
          <ClockIcon className="size-3.5 text-accent" />
          <span>{t("responses.temporary_title")}</span>
        </span>
        <div className="flex items-center gap-1">
          <Button
            type="button"
            data-ui="control"
            data-temporary-save-all
            size="xs"
            variant="ghost"
            disabled={busy}
            onClick={() => run(actions.saveAll)}
          >
            <SaveIcon className="size-3.5" />
            <span>{t("responses.temporary_save_all")}</span>
          </Button>
          <Button
            type="button"
            data-ui="control"
            data-temporary-remove-all
            size="xs"
            variant="ghost"
            disabled={busy}
            className="text-muted-foreground hover:text-danger"
            onClick={() => run(actions.removeAll)}
          >
            <Trash2Icon className="size-3.5" />
            <span>{t("responses.temporary_remove_all")}</span>
          </Button>
        </div>
      </div>
      <div className="mt-1.5 max-h-60 divide-y divide-border/50 overflow-y-auto rounded-[2px] border border-border/60 bg-background/60 font-mono text-micro">
        {rows.map((row) => {
          const key = `${row.net}.${row.sta}.${row.loc}.${row.cha}.${row.start_ms}`
          const endLabel =
            row.end !== null ? formatDate(row.end) : t("responses.epoch_open")
          return (
            <div
              key={key}
              data-temporary-response-row={nslcLabel(row)}
              className="flex items-center justify-between gap-2 px-2 py-1 hover:bg-raised/40"
            >
              <div className="flex min-w-0 flex-1 items-center gap-2">
                <span className="shrink-0 rounded-[2px] border border-accent/60 bg-accent/15 px-1 font-sans text-micro text-foreground">
                  {t("responses.temporary_badge")}
                </span>
                <span className="shrink-0 font-semibold text-foreground">
                  {nslcLabel(row)}
                </span>
                <span className="shrink-0 text-muted-foreground">
                  {formatDate(row.start)} ~ {endLabel}
                </span>
                <span
                  className="min-w-0 truncate text-muted-foreground/80"
                  title={row.source_file}
                >
                  {row.source_file}
                </span>
              </div>
              <div className="flex shrink-0 items-center gap-0.5">
                <Button
                  type="button"
                  data-ui="control"
                  data-temporary-save
                  size="xs"
                  variant="ghost"
                  disabled={busy}
                  onClick={() => run(() => actions.save(row))}
                >
                  {t("responses.temporary_save")}
                </Button>
                <Button
                  type="button"
                  data-ui="control"
                  data-temporary-remove
                  size="xs"
                  variant="ghost"
                  disabled={busy}
                  className="text-muted-foreground hover:text-danger"
                  onClick={() => run(() => actions.remove(row))}
                >
                  {t("responses.temporary_remove")}
                </Button>
              </div>
            </div>
          )
        })}
      </div>
    </div>
  )
}

/**
 * Settings → 儀器響應: the instrument response epochs in the settings store.
 * Import files or folders (or drop them on the window while this shows) with
 * automatic upsert/overwrite of duplicate `(NSLC, start)` epochs, search
 * stored channels/epochs, and remove individual or all entries. The one
 * response import in the frontend: the analysis window shows this section in
 * a dialog instead of importing on its own. The summary is the `responses`
 * notice every window gets after a change anywhere (docs/STATE.md,
 * "Responses"). `engine` and `t` are props because the analysis window has no
 * `WorkspaceProvider`.
 */
export function ResponsesSettingsSection({
  engine,
  t,
}: {
  engine: EngineClient
  t: (key: string) => string
}) {
  const summary = useResponsesSummary(engine)
  const [rows, setRows] = useState<ResponseEpochEntry[]>([])
  const [temporaryRows, setTemporaryRows] = useState<ResponseEpochEntry[]>([])
  const temporary = useMemo(() => temporaryResponseActions(engine), [engine])
  const [query, setQuery] = useState("")
  const [busy, setBusy] = useState(false)
  const [dragging, setDragging] = useState(false)
  const [confirmClear, setConfirmClear] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const refreshRows = useCallback(
    async (filterText: string) => {
      try {
        const list = await engine.queryResponses(filterText, 80)
        setRows(list)
      } catch (err: unknown) {
        setError(err instanceof Error ? err.message : String(err))
      }
    },
    [engine]
  )

  // The rows follow every new summary, from this window or another.
  useEffect(() => {
    if (!summary || summary.epoch_count === 0) {
      setRows([])
      return
    }
    const timer = window.setTimeout(() => {
      void refreshRows(query)
    }, 120)
    return () => window.clearTimeout(timer)
  }, [query, summary, refreshRows])

  // The temporary epochs follow every new summary too.
  useEffect(() => {
    if (!summary || summary.temporary_epoch_count === 0) {
      setTemporaryRows([])
      return
    }
    let live = true
    engine
      .queryTemporaryResponses("", TEMPORARY_ROWS)
      .then((list) => {
        if (live) {
          setTemporaryRows(list)
        }
      })
      .catch((err: unknown) => {
        if (live) {
          setError(err instanceof Error ? err.message : String(err))
        }
      })
    return () => {
      live = false
    }
  }, [engine, summary])

  /** Runs one change; the new summary arrives as a notice. */
  const run = useCallback(async (change: () => Promise<unknown>) => {
    setBusy(true)
    setError(null)
    try {
      await change()
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(false)
    }
  }, [])

  useEffect(() => {
    // Native file drops exist only in the desktop app.
    if (!isTauri()) {
      return
    }
    let unlisten: (() => void) | null = null
    let disposed = false
    void getCurrentWebview()
      .onDragDropEvent((event) => {
        if (event.payload.type === "enter" || event.payload.type === "over") {
          setDragging(true)
        } else if (event.payload.type === "leave") {
          setDragging(false)
        } else if (event.payload.type === "drop") {
          setDragging(false)
          const paths = event.payload.paths
          if (paths.length > 0) {
            void run(() => engine.importResponseFiles(paths))
          }
        }
      })
      .then((fn) => {
        if (disposed) {
          fn()
        } else {
          unlisten = fn
        }
      })
      .catch(() => undefined)
    return () => {
      disposed = true
      unlisten?.()
    }
  }, [engine, run])

  async function handleImportFiles() {
    await run(() => engine.pickAndImportResponseFiles())
  }

  async function handleImportFolders() {
    await run(() => engine.pickAndImportResponseFolders())
  }

  async function handleDeleteEpoch(row: ResponseEpochEntry) {
    await run(() =>
      engine.deleteResponseEpoch(
        row.net,
        row.sta,
        row.loc,
        row.cha,
        row.start_ms
      )
    )
  }

  async function handleClear() {
    setConfirmClear(false)
    await run(async () => {
      await engine.clearResponses()
      setRows([])
      setQuery("")
    })
  }

  const lastImport = summary?.last_import ?? null

  return (
    <div
      data-responses-settings
      className={cn(
        "rounded-[3px] border border-border/80 bg-raised/30 p-2.5 transition-colors",
        dragging && "border-accent bg-accent/10"
      )}
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <SectionLabel as="span" className="inline-flex items-center gap-1.5">
          <DatabaseIcon className="size-3.5 text-accent" />
          <span>{t("responses.section_title")}</span>
        </SectionLabel>
        <div className="flex flex-wrap items-center gap-1">
          <Button
            type="button"
            data-ui="control"
            data-settings-import-responses
            size="xs"
            variant="ghost"
            disabled={busy}
            onClick={() => void handleImportFiles()}
          >
            <UploadIcon className="size-3.5" />
            <span>{t("responses.import")}</span>
          </Button>
          <Button
            type="button"
            data-ui="control"
            data-settings-import-response-folders
            size="xs"
            variant="ghost"
            disabled={busy}
            onClick={() => void handleImportFolders()}
          >
            <FolderInputIcon className="size-3.5" />
            <span>{t("responses.import_folder")}</span>
          </Button>
          {summary && summary.epoch_count > 0 ? (
            confirmClear ? (
              <div className="flex items-center gap-1">
                <Button
                  type="button"
                  data-ui="control"
                  size="xs"
                  variant="destructive"
                  disabled={busy}
                  onClick={() => void handleClear()}
                >
                  {t("responses.clear_confirm")}
                </Button>
                <Button
                  type="button"
                  data-ui="control"
                  size="xs"
                  variant="ghost"
                  disabled={busy}
                  onClick={() => setConfirmClear(false)}
                >
                  {t("confirm.cancel")}
                </Button>
              </div>
            ) : (
              <Button
                type="button"
                data-ui="control"
                data-settings-clear-responses
                size="xs"
                variant="ghost"
                disabled={busy}
                className="text-muted-foreground hover:text-danger"
                onClick={() => setConfirmClear(true)}
              >
                <Trash2Icon className="size-3.5" />
                <span>{t("responses.clear")}</span>
              </Button>
            )
          ) : null}
        </div>
      </div>

      <div className="mt-1.5 flex flex-wrap items-center justify-between gap-2 text-ui-sm text-muted-foreground">
        <span data-responses-hint>
          {dragging ? t("responses.drop_hint") : t("responses.section_hint")}
        </span>
        {summary ? (
          <span
            data-responses-summary
            className="shrink-0 font-mono text-micro text-foreground"
          >
            {fill(t("responses.summary_counts"), {
              stations: String(summary.station_count),
              channels: String(summary.channel_count),
              epochs: String(summary.epoch_count),
            })}
            {summary.temporary_epoch_count > 0 ? (
              <span data-responses-temporary-counts className="text-accent">
                {" · "}
                {fill(t("responses.temporary_counts"), {
                  epochs: String(summary.temporary_epoch_count),
                })}
              </span>
            ) : null}
          </span>
        ) : null}
      </div>

      {lastImport ? (
        <p
          data-responses-last-import
          className="mt-1.5 rounded-[2px] border border-ok/40 bg-ok/10 px-2 py-1 font-mono text-micro text-foreground"
        >
          {fill(t("responses.last_import"), {
            files: String(lastImport.files_scanned),
            added: String(lastImport.added),
            replaced: String(lastImport.replaced),
          })}
        </p>
      ) : null}

      {error ? <p className="mt-1 text-ui-sm text-danger">{error}</p> : null}
      {lastImport && lastImport.errors.length > 0 ? (
        <p className="mt-1 text-micro text-warn">
          {lastImport.errors.slice(0, 2).join(" · ")}
        </p>
      ) : null}

      <TemporaryResponsesSection
        rows={temporaryRows}
        busy={busy}
        t={t}
        run={(change) => void run(change)}
        actions={temporary}
      />

      {summary && summary.epoch_count > 0 ? (
        <div className="mt-2.5 border-t border-border/70 pt-2">
          <div className="relative">
            <SearchIcon className="pointer-events-none absolute top-1/2 left-2 size-3 -translate-y-1/2 text-muted-foreground" />
            <input
              type="text"
              value={query}
              onChange={(ev) => setQuery(ev.target.value)}
              placeholder={t("responses.search_placeholder")}
              className={cn(
                "h-[calc(var(--control-h)+6px)] w-full rounded-[2px] border border-border bg-background pr-2 pl-7 font-mono text-ui-sm text-foreground outline-none",
                FOCUS_RING
              )}
            />
          </div>

          <div className="mt-1.5 max-h-96 overflow-y-auto rounded-[2px] border border-border/60 bg-background/60">
            {rows.length === 0 ? (
              <p className="px-2 py-3 text-center text-ui-sm text-muted-foreground">
                {t("responses.search_empty")}
              </p>
            ) : (
              <div className="divide-y divide-border/50 font-mono text-micro">
                {rows.map((row) => {
                  const key = `${row.net}.${row.sta}.${row.loc}.${row.cha}.${row.start_ms}`
                  const endLabel =
                    row.end !== null
                      ? formatDate(row.end)
                      : t("responses.epoch_open")
                  return (
                    <div
                      key={key}
                      data-response-row={nslcLabel(row)}
                      className="flex items-center justify-between gap-2 px-2 py-1 hover:bg-raised/40"
                    >
                      <div className="flex min-w-0 flex-1 items-center gap-2">
                        <span className="shrink-0 font-semibold text-foreground">
                          {nslcLabel(row)}
                        </span>
                        <span className="shrink-0 text-muted-foreground">
                          {formatDate(row.start)} ~ {endLabel}
                        </span>
                        <span className="shrink-0 rounded-[2px] border border-border/80 bg-raised/60 px-1 text-micro text-muted-foreground">
                          {row.format}
                        </span>
                        <span
                          className="min-w-0 truncate text-muted-foreground/80"
                          title={row.source_file}
                        >
                          {row.source_file}
                        </span>
                      </div>
                      <button
                        type="button"
                        tabIndex={0}
                        disabled={busy}
                        title={t("responses.delete_epoch")}
                        onClick={() => void handleDeleteEpoch(row)}
                        className="shrink-0 rounded p-0.5 text-muted-foreground hover:bg-danger/15 hover:text-danger disabled:opacity-40"
                      >
                        <Trash2Icon className="size-3" />
                      </button>
                    </div>
                  )
                })}
              </div>
            )}
          </div>
        </div>
      ) : null}
    </div>
  )
}
