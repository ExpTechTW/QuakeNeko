import { useCallback, useEffect, useState } from "react"
import { getCurrentWebview } from "@tauri-apps/api/webview"
import {
  DatabaseIcon,
  FolderInputIcon,
  FolderOpenIcon,
  SearchIcon,
  Trash2Icon,
  UploadIcon,
} from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import type {
  ResponseEpochEntry,
  ResponseInventorySummary,
} from "@/engine/client.ts"
import { localStamp } from "@/event/format.ts"
import { fill } from "@/i18n/index.ts"
import { useEngine, useLocale } from "@/state/provider.tsx"
import { cn } from "cn"

function formatDate(epochS: number): string {
  return localStamp(epochS, 0).slice(0, 10)
}

function nslcLabel(row: ResponseEpochEntry): string {
  return `${row.net}.${row.sta}.${row.loc || "--"}.${row.cha}`
}

/**
 * Settings section for the SQLite instrument response store (`<data_dir>/responses.db`):
 * import files or folders (or drag-and-drop) with automatic upsert/overwrite of duplicate
 * `(NSLC, start)` epochs, search stored channels/epochs, and remove individual or all entries.
 */
export function ResponsesSettingsSection() {
  const { t } = useLocale()
  const engine = useEngine()
  const [summary, setSummary] = useState<ResponseInventorySummary | null>(null)
  const [rows, setRows] = useState<ResponseEpochEntry[]>([])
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

  const refreshAll = useCallback(
    async (filterText: string) => {
      setBusy(true)
      setError(null)
      try {
        const next = await engine.getResponsesSummary()
        setSummary(next)
        if (next.epoch_count > 0) {
          const list = await engine.queryResponses(filterText, 80)
          setRows(list)
        } else {
          setRows([])
        }
      } catch (err: unknown) {
        setError(err instanceof Error ? err.message : String(err))
      } finally {
        setBusy(false)
      }
    },
    [engine]
  )

  useEffect(() => {
    void refreshAll("")
  }, [refreshAll])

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

  useEffect(() => {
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
            setBusy(true)
            setError(null)
            void engine
              .importResponseFiles(paths)
              .then((next) => setSummary(next))
              .catch((err: unknown) =>
                setError(err instanceof Error ? err.message : String(err))
              )
              .finally(() => setBusy(false))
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
  }, [engine])

  async function handleImportFiles() {
    setBusy(true)
    setError(null)
    try {
      const next = await engine.pickAndImportResponseFiles()
      if (next) {
        setSummary(next)
      }
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(false)
    }
  }

  async function handleImportFolders() {
    setBusy(true)
    setError(null)
    try {
      const next = await engine.pickAndImportResponseFolders()
      if (next) {
        setSummary(next)
      }
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(false)
    }
  }

  async function handleDeleteEpoch(row: ResponseEpochEntry) {
    setBusy(true)
    setError(null)
    try {
      const next = await engine.deleteResponseEpoch(
        row.net,
        row.sta,
        row.loc,
        row.cha,
        row.start_ms
      )
      setSummary(next)
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(false)
    }
  }

  async function handleClear() {
    setBusy(true)
    setError(null)
    setConfirmClear(false)
    try {
      const next = await engine.clearResponses()
      setSummary(next)
      setRows([])
      setQuery("")
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(false)
    }
  }

  const lastImport = summary?.last_import ?? null

  return (
    <div
      data-responses-settings
      className={cn(
        "mt-4 rounded-[3px] border border-border/80 bg-raised/30 p-2.5 transition-colors",
        dragging && "border-accent bg-accent/10"
      )}
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="inline-flex items-center gap-1.5 text-[11px] font-medium text-muted-foreground">
          <DatabaseIcon className="size-3.5 text-accent" />
          <span>{t("responses.section_title")}</span>
        </span>
        <div className="flex flex-wrap items-center gap-1">
          <Button
            type="button"
            data-ui="control"
            data-settings-open-responses-dir
            size="xs"
            variant="ghost"
            onClick={() =>
              void engine.openResponsesDir().catch(() => undefined)
            }
          >
            <FolderOpenIcon className="size-3.5" />
            <span>{t("responses.open_dir")}</span>
          </Button>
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

      <p className="mt-1 rounded-[2px] border bg-raised/50 px-2 py-1 font-mono text-[11px] break-all text-muted-foreground">
        {summary?.db_path || "—"}
      </p>

      <div className="mt-1.5 flex flex-wrap items-center justify-between gap-2 text-[11px] text-muted-foreground">
        <span>{t("responses.section_hint")}</span>
        {summary ? (
          <span className="shrink-0 font-mono text-[10px] text-foreground">
            {fill(t("responses.summary_counts"), {
              stations: String(summary.station_count),
              channels: String(summary.channel_count),
              epochs: String(summary.epoch_count),
            })}
          </span>
        ) : null}
      </div>

      {lastImport ? (
        <p className="mt-1.5 rounded-[2px] border border-emerald-500/30 bg-emerald-500/10 px-2 py-1 font-mono text-[10px] text-emerald-300">
          {fill(t("responses.last_import"), {
            files: String(lastImport.files_scanned),
            added: String(lastImport.added),
            replaced: String(lastImport.replaced),
          })}
        </p>
      ) : null}

      {error ? (
        <p className="mt-1 text-[11px] text-danger">{error}</p>
      ) : null}
      {lastImport && lastImport.errors.length > 0 ? (
        <p className="mt-1 text-[10px] text-amber-400">
          {lastImport.errors.slice(0, 2).join(" · ")}
        </p>
      ) : null}

      {summary && summary.epoch_count > 0 ? (
        <div className="mt-2.5 border-t border-border/70 pt-2">
          <div className="relative">
            <SearchIcon className="pointer-events-none absolute top-1/2 left-2 size-3 -translate-y-1/2 text-muted-foreground" />
            <input
              type="text"
              value={query}
              onChange={(ev) => setQuery(ev.target.value)}
              placeholder={t("responses.search_placeholder")}
              className="h-7 w-full rounded-[2px] border border-border bg-background pr-2 pl-7 font-mono text-[11px] text-foreground outline-none focus:border-accent"
            />
          </div>

          <div className="mt-1.5 max-h-44 overflow-y-auto rounded-[2px] border border-border/60 bg-background/60">
            {rows.length === 0 ? (
              <p className="px-2 py-3 text-center text-[11px] text-muted-foreground">
                {t("responses.search_empty")}
              </p>
            ) : (
              <div className="divide-y divide-border/50 font-mono text-[10px]">
                {rows.map((row) => {
                  const key = `${row.net}.${row.sta}.${row.loc}.${row.cha}.${row.start_ms}`
                  const endLabel =
                    row.end !== null
                      ? formatDate(row.end)
                      : t("responses.epoch_open")
                  return (
                    <div
                      key={key}
                      className="flex items-center justify-between gap-2 px-2 py-1 hover:bg-raised/40"
                    >
                      <div className="flex min-w-0 flex-1 items-center gap-2">
                        <span className="shrink-0 font-semibold text-foreground">
                          {nslcLabel(row)}
                        </span>
                        <span className="shrink-0 text-muted-foreground">
                          {formatDate(row.start)} ~ {endLabel}
                        </span>
                        <span className="shrink-0 rounded-[2px] border border-border/80 bg-raised/60 px-1 text-[9px] text-muted-foreground">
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
