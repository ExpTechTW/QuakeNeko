import { useCallback, useEffect, useMemo, useRef, useState } from "react"
import { DownloadIcon, UploadIcon, XIcon } from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type {
  BackupDiff,
  BackupProblem,
  BackupSectionInfo,
  BackupSectionPreview,
  ImportMode,
  SectionName,
} from "@/engine/client.ts"
import { localStamp } from "@/event/format.ts"
import { fill } from "@/i18n/index.ts"
import { restartApp } from "@/monitor/alert.ts"
import {
  backupActions,
  backupFailure,
  defaultExportTicks,
  defaultImportChoices,
  exportSections,
  formatBytes,
  importPlan,
  isProblemCode,
  unchanged,
  type AppliedReply,
  type ExportedReply,
  type ImportChoice,
  type PreviewReply,
} from "@/state/backup.ts"
import { useConfig, useConfigState } from "@/state/config.ts"
import { useEngine, useLocale } from "@/state/provider.tsx"
import { cn } from "cn"

type Translate = (key: string) => string

/** What the page waits for: the buttons are disabled until the reply. */
type Busy = "export" | "preview" | "apply" | "discard" | null

/** The message under the header: the last command's outcome. */
interface Toast {
  kind: "success" | "error"
  lines: string[]
  restart?: boolean
}

function sectionLabel(t: Translate, section: string, known = true): string {
  return known ? t(`backup.section.${section}`) : section
}

function problemLabel(t: Translate, code: string): string {
  return isProblemCode(code) ? t(`backup.problem.${code}`) : code
}

/** A failed command as the toast says it. */
function failureToast(t: Translate, error: unknown): Toast {
  const failure = backupFailure(error)
  if (failure.code === "expired") {
    return { kind: "error", lines: [t("backup.expired")] }
  }
  if (failure.code !== null) {
    return {
      kind: "error",
      lines: [problemLabel(t, failure.code), failure.detail],
    }
  }
  return {
    kind: "error",
    lines: [fill(t("backup.failed"), { detail: failure.detail })],
  }
}

function exportedToast(t: Translate, reply: ExportedReply): Toast {
  const lines = [
    fill(t("backup.exported"), {
      path: reply.path,
      size: formatBytes(reply.bytes),
    }),
  ]
  if (reply.redacted.length > 0) {
    lines.push(fill(t("backup.redacted"), { ids: reply.redacted.join(", ") }))
  }
  return { kind: "success", lines }
}

function appliedToast(t: Translate, reply: AppliedReply): Toast {
  const lines = [
    fill(t("backup.applied"), { n: String(reply.sections.length) }),
  ]
  for (const s of reply.sections) {
    lines.push(
      fill(t("backup.applied_counts"), {
        section: sectionLabel(t, s.section),
        added: String(s.added),
        changed: String(s.changed),
        removed: String(s.removed),
      })
    )
    for (const p of s.problems) {
      lines.push(`${sectionLabel(t, s.section)}: ${problemLabel(t, p.code)}`)
    }
  }
  if (reply.restart_needed) {
    lines.push(t("backup.restart_needed"))
  }
  return { kind: "success", lines, restart: reply.restart_needed }
}

/** `created` (RFC 3339 UTC) in the display zone, or as written. */
function createdText(created: string, offsetSeconds: number): string {
  const ms = Date.parse(created)
  if (!Number.isFinite(ms)) {
    return created
  }
  const zone =
    offsetSeconds === 0
      ? "UTC"
      : `UTC${offsetSeconds > 0 ? "+" : "−"}${Math.abs(offsetSeconds) / 3600}`
  return `${localStamp(ms / 1000, offsetSeconds)} ${zone}`
}

/**
 * Settings → Backup (docs/STATE.md P20): export the settings to a
 * `.json.gz` archive, and import one after a preview. The page keeps only
 * drafts: the export's ticks and the preview's choices. Everything else is
 * the engine's reply; the page is busy while it waits for one, with no
 * motion of its own.
 */
export function BackupSettingsSection() {
  const { t } = useLocale()
  const engine = useEngine()
  const actions = useMemo(() => backupActions(engine), [engine])
  // A change of the store anywhere, settings or responses, refreshes the
  // export list.
  const revision = useConfig((view) => view.revision)
  const responsesRevision = useConfigState(
    (state) => state.responses?.revision ?? null
  )
  const [inventory, setInventory] = useState<BackupSectionInfo[] | null>(null)
  const [ticks, setTicks] = useState<Set<SectionName> | null>(null)
  const [includeDownloaded, setIncludeDownloaded] = useState(false)
  const [preview, setPreview] = useState<PreviewReply | null>(null)
  const [choices, setChoices] = useState<Record<string, ImportChoice>>({})
  const [busy, setBusy] = useState<Busy>(null)
  const [toast, setToast] = useState<Toast | null>(null)

  useEffect(() => {
    let live = true
    actions.inventory().then(
      (sections) => {
        if (!live) {
          return
        }
        setInventory(sections)
        setTicks((old) => old ?? defaultExportTicks(sections))
      },
      (error: unknown) => {
        if (live) {
          setToast(failureToast(t, error))
        }
      }
    )
    return () => {
      live = false
    }
  }, [actions, revision, responsesRevision, t])

  // A preview still open when the page goes away is dropped.
  const token = useRef<string | null>(null)
  useEffect(() => {
    token.current = preview?.token ?? null
  }, [preview])
  useEffect(
    () => () => {
      if (token.current !== null) {
        void actions.discard(token.current).catch(() => undefined)
      }
    },
    [actions]
  )

  const run = useCallback(
    async (what: Exclude<Busy, null>, work: () => Promise<void>) => {
      setBusy(what)
      try {
        await work()
      } catch (error: unknown) {
        setToast(failureToast(t, error))
      } finally {
        setBusy(null)
      }
    },
    [t]
  )

  const chosen = inventory && ticks ? exportSections(inventory, ticks) : []
  const responsesTicked = chosen.includes("responses")

  const onExport = () =>
    void run("export", async () => {
      const reply = await actions.export(
        chosen,
        responsesTicked && includeDownloaded
      )
      if (reply) {
        setToast(exportedToast(t, reply))
      }
    })

  const onImport = () =>
    void run("preview", async () => {
      const reply = await actions.preview()
      if (reply) {
        setToast(null)
        setPreview(reply)
        setChoices(defaultImportChoices(reply.sections))
      }
    })

  const plan = preview ? importPlan(preview.sections, choices) : {}
  const planned = Object.keys(plan).length

  const onApply = () => {
    if (!preview) {
      return
    }
    const current = preview
    void run("apply", async () => {
      try {
        const reply = await actions.apply(current.token, plan)
        setPreview(null)
        setToast(appliedToast(t, reply))
      } catch (error: unknown) {
        // A preview that is gone cannot be applied again.
        if (backupFailure(error).code === "expired") {
          setPreview(null)
        }
        throw error
      }
    })
  }

  const onCancel = () => {
    if (!preview) {
      return
    }
    const current = preview
    void run("discard", async () => {
      try {
        await actions.discard(current.token)
      } finally {
        setPreview(null)
      }
    })
  }

  return (
    <div data-backup-settings data-busy={busy ?? undefined}>
      {toast ? (
        <div
          role="status"
          data-backup-toast={toast.kind}
          className={cn(
            "mb-3 flex items-start gap-2 rounded-[3px] border px-2 py-1.5 text-[11px]",
            toast.kind === "success"
              ? "border-emerald-500/30 bg-emerald-500/10 text-foreground"
              : "border-danger/40 bg-danger/10 text-foreground"
          )}
        >
          <div className="min-w-0 flex-1">
            {toast.lines.map((line, i) => (
              <p
                key={i}
                data-backup-toast-line
                className={cn(
                  "break-all",
                  i > 0 && "mt-0.5 font-mono text-[10px] text-muted-foreground"
                )}
              >
                {line}
              </p>
            ))}
            {toast.restart ? (
              <Button
                data-ui="control"
                data-backup-restart
                size="xs"
                variant="default"
                className="mt-1.5"
                onClick={restartApp}
              >
                {t("action.restart")}
              </Button>
            ) : null}
          </div>
          <button
            type="button"
            data-ui="control"
            data-backup-toast-close
            aria-label={t("action.close")}
            title={t("action.close")}
            onClick={() => setToast(null)}
            className="shrink-0 rounded p-0.5 text-muted-foreground hover:bg-raised hover:text-foreground"
          >
            <XIcon className="size-3" />
          </button>
        </div>
      ) : null}

      {preview ? (
        <ImportPreview
          preview={preview}
          choices={choices}
          planned={planned}
          busy={busy}
          onChoice={(section, choice) =>
            setChoices((old) => ({ ...old, [section]: choice }))
          }
          onApply={onApply}
          onCancel={onCancel}
        />
      ) : (
        <>
          <section data-backup-export-block>
            <div className="flex items-center justify-between gap-2">
              <p
                data-ui="label"
                className="text-[11px] font-medium text-muted-foreground"
              >
                {t("backup.export_title")}
              </p>
              <Button
                data-ui="control"
                data-backup-export
                size="xs"
                variant="outline"
                disabled={busy !== null || chosen.length === 0}
                onClick={onExport}
              >
                {busy === "export" ? <Spinner /> : <DownloadIcon />}
                <span>{t("backup.export")}</span>
              </Button>
            </div>
            <p className="mt-0.5 text-[11px] text-muted-foreground">
              {t("backup.export_hint")}
            </p>
            {inventory === null ? (
              <p
                data-backup-loading
                className="mt-2 text-[11px] text-muted-foreground"
              >
                {t("backup.loading")}
              </p>
            ) : (
              <ul
                data-backup-export-list
                className="mt-1.5 divide-y divide-border/50 rounded-[2px] border border-border/60 bg-background/40"
              >
                {inventory.map((info) => {
                  const ticked = ticks?.has(info.section) ?? false
                  return (
                    <li
                      key={info.section}
                      data-backup-export-row={info.section}
                      data-read-only={info.read_only || undefined}
                      className="px-2 py-1"
                    >
                      <label
                        className={cn(
                          "flex items-center gap-2 text-[12px]",
                          info.read_only ? "opacity-60" : "cursor-pointer"
                        )}
                      >
                        <input
                          type="checkbox"
                          data-ui="control"
                          data-backup-export-tick
                          checked={ticked && !info.read_only}
                          disabled={info.read_only || busy !== null}
                          onChange={(ev) => {
                            const on = ev.target.checked
                            setTicks((old) => {
                              const next = new Set(old ?? [])
                              if (on) {
                                next.add(info.section)
                              } else {
                                next.delete(info.section)
                              }
                              return next
                            })
                          }}
                          className="size-3.5 shrink-0 accent-accent"
                        />
                        <span className="shrink-0">
                          {sectionLabel(t, info.section)}
                        </span>
                        <span
                          data-backup-summary
                          title={info.summary}
                          className="min-w-0 flex-1 truncate text-[11px] text-muted-foreground"
                        >
                          {info.read_only
                            ? t("backup.read_only")
                            : info.summary}
                        </span>
                        <span
                          data-backup-size
                          className="shrink-0 font-mono text-[10px] text-muted-foreground"
                        >
                          {formatBytes(info.bytes)}
                        </span>
                      </label>
                      {info.section === "responses" && !info.read_only ? (
                        <label
                          data-backup-include-downloaded
                          className={cn(
                            "mt-1 flex items-center gap-2 pl-5.5 text-[11px]",
                            ticked ? "cursor-pointer" : "opacity-60"
                          )}
                        >
                          <input
                            type="checkbox"
                            data-ui="control"
                            checked={ticked && includeDownloaded}
                            disabled={!ticked || busy !== null}
                            onChange={(ev) =>
                              setIncludeDownloaded(ev.target.checked)
                            }
                            className="size-3.5 shrink-0 accent-accent"
                          />
                          <span className="min-w-0 flex-1">
                            {t("backup.include_downloaded")}
                          </span>
                          <span className="shrink-0 font-mono text-[10px] text-muted-foreground">
                            {fill(t("backup.include_downloaded_count"), {
                              items: String(info.downloaded?.items ?? 0),
                              size: formatBytes(info.downloaded?.bytes ?? 0),
                            })}
                          </span>
                        </label>
                      ) : null}
                    </li>
                  )
                })}
              </ul>
            )}
          </section>

          <section data-backup-import-block className="mt-4 border-t pt-3">
            <div className="flex items-center justify-between gap-2">
              <p
                data-ui="label"
                className="text-[11px] font-medium text-muted-foreground"
              >
                {t("backup.import_title")}
              </p>
              <Button
                data-ui="control"
                data-backup-import
                size="xs"
                variant="outline"
                disabled={busy !== null}
                onClick={onImport}
              >
                {busy === "preview" ? <Spinner /> : <UploadIcon />}
                <span>{t("backup.import")}</span>
              </Button>
            </div>
            <p className="mt-0.5 text-[11px] text-muted-foreground">
              {t("backup.import_hint")}
            </p>
          </section>
        </>
      )}
    </div>
  )
}

/** The changes a section's default mode would make, as chips. */
function DiffChips({ diff, mode }: { diff: BackupDiff; mode: string }) {
  const { t } = useLocale()
  if (unchanged(diff)) {
    return (
      <span
        data-backup-diff="none"
        className="shrink-0 rounded-[2px] border border-border/70 px-1 text-[10px] text-muted-foreground"
      >
        {t("backup.no_change")}
      </span>
    )
  }
  const chip = "shrink-0 rounded-[2px] border px-1 font-mono text-[10px]"
  if ("fields" in diff) {
    return (
      <span
        data-backup-diff="fields"
        title={fill(t("backup.changes_for"), { mode })}
        className="flex min-w-0 flex-wrap justify-end gap-0.5"
      >
        {diff.fields.map((field) => (
          <span
            key={field}
            data-backup-field={field}
            className={cn(chip, "border-amber-500/40 text-amber-400")}
          >
            {field}
          </span>
        ))}
      </span>
    )
  }
  return (
    <span
      data-backup-diff="counts"
      title={fill(t("backup.changes_for"), { mode })}
      className="flex shrink-0 gap-0.5"
    >
      {diff.added > 0 ? (
        <span
          data-backup-diff-added={diff.added}
          className={cn(chip, "border-emerald-500/40 text-emerald-400")}
        >
          +{diff.added}
        </span>
      ) : null}
      {diff.changed > 0 ? (
        <span
          data-backup-diff-changed={diff.changed}
          className={cn(chip, "border-amber-500/40 text-amber-400")}
        >
          ~{diff.changed}
        </span>
      ) : null}
      {diff.removed > 0 ? (
        <span
          data-backup-diff-removed={diff.removed}
          className={cn(chip, "border-danger/40 text-danger")}
        >
          −{diff.removed}
        </span>
      ) : null}
    </span>
  )
}

function ProblemLine({ problem }: { problem: BackupProblem }) {
  const { t } = useLocale()
  return (
    <p
      data-backup-problem={problem.code}
      data-severity={problem.severity}
      className={cn(
        "mt-0.5 pl-5.5 text-[10px] break-all",
        problem.severity === "error" ? "text-danger" : "text-amber-400"
      )}
    >
      <span className="font-medium">{problemLabel(t, problem.code)}</span>
      {problem.path ? (
        <span className="font-mono"> · {problem.path}</span>
      ) : null}
      <span className="text-muted-foreground"> — {problem.message}</span>
    </p>
  )
}

function PreviewRow({
  section,
  choice,
  busy,
  onChoice,
}: {
  section: BackupSectionPreview
  choice: ImportChoice
  busy: boolean
  onChoice: (choice: ImportChoice) => void
}) {
  const { t } = useLocale()
  const enabled = section.known && section.importable
  const firstError = section.problems.find((p) => p.severity === "error")
  const why = !section.known
    ? t("backup.why_unknown")
    : firstError
      ? fill(t("backup.why_error"), {
          reason: problemLabel(t, firstError.code),
        })
      : null
  const ticked = enabled && choice.selected
  const defaultMode = t(`backup.mode_${section.default_mode}`)
  return (
    <li
      data-backup-row={section.section}
      data-disabled={!enabled || undefined}
      className="px-2 py-1"
    >
      <div className="flex items-center gap-2 text-[12px]">
        <input
          type="checkbox"
          data-ui="control"
          data-backup-tick
          aria-label={sectionLabel(t, section.section, section.known)}
          checked={ticked}
          disabled={!enabled || busy}
          onChange={(ev) =>
            onChoice({ ...choice, selected: ev.target.checked })
          }
          className="size-3.5 shrink-0 accent-accent"
        />
        <span className={cn("shrink-0", !enabled && "text-muted-foreground")}>
          {sectionLabel(t, section.section, section.known)}
        </span>
        <span
          data-backup-summary
          title={section.summary}
          className="min-w-0 flex-1 truncate text-[11px] text-muted-foreground"
        >
          {section.summary}
        </span>
        {enabled ? <DiffChips diff={section.diff} mode={defaultMode} /> : null}
        {enabled && section.modes.length > 0 ? (
          <select
            data-ui="control"
            data-backup-mode
            aria-label={t("backup.mode")}
            value={choice.mode}
            disabled={!ticked || busy}
            onChange={(ev) =>
              onChoice({ ...choice, mode: ev.target.value as ImportMode })
            }
            className="h-[22px] shrink-0 rounded-[3px] border border-input bg-panel px-1 text-[11px] text-foreground outline-none focus-visible:border-accent disabled:opacity-50"
          >
            {section.modes.map((mode) => (
              <option key={mode} value={mode}>
                {t(`backup.mode_${mode}`)}
              </option>
            ))}
          </select>
        ) : null}
      </div>
      {enabled && ticked && choice.mode !== section.default_mode ? (
        <p
          data-backup-mode-note
          className="mt-0.5 pl-5.5 text-[10px] text-muted-foreground"
        >
          {fill(t("backup.changes_for"), { mode: defaultMode })}
        </p>
      ) : null}
      {why ? (
        <p
          data-backup-why
          className="mt-0.5 pl-5.5 text-[11px] text-muted-foreground"
        >
          {why}
        </p>
      ) : null}
      {section.problems
        .filter((p) => p.code !== "unknown_section")
        .map((p, i) => (
          <ProblemLine key={`${p.code}-${i}`} problem={p} />
        ))}
    </li>
  )
}

function ImportPreview({
  preview,
  choices,
  planned,
  busy,
  onChoice,
  onApply,
  onCancel,
}: {
  preview: PreviewReply
  choices: Record<string, ImportChoice>
  planned: number
  busy: Busy
  onChoice: (section: string, choice: ImportChoice) => void
  onApply: () => void
  onCancel: () => void
}) {
  const { t } = useLocale()
  const { offsetSeconds } = useTimeZone()
  return (
    <section data-backup-preview>
      <p
        data-ui="label"
        className="text-[11px] font-medium text-muted-foreground"
      >
        {t("backup.import_title")}
      </p>
      <div
        data-backup-file
        className="mt-1 rounded-[2px] border bg-raised/50 px-2 py-1"
      >
        <p className="font-mono text-[11px] break-all text-foreground">
          {preview.file.name}
        </p>
        <p
          data-backup-file-meta
          className="mt-0.5 text-[11px] text-muted-foreground"
        >
          {fill(t("backup.file_meta"), {
            version: preview.file.app_version,
            created: createdText(preview.file.created, offsetSeconds),
          })}
        </p>
      </div>
      {preview.problems.map((p, i) => (
        <ProblemLine key={`${p.code}-${i}`} problem={p} />
      ))}
      <ul
        data-backup-rows
        className="mt-1.5 divide-y divide-border/50 rounded-[2px] border border-border/60 bg-background/40"
      >
        {preview.sections.map((section) => (
          <PreviewRow
            key={section.section}
            section={section}
            choice={
              choices[section.section] ?? {
                selected: false,
                mode: section.default_mode,
              }
            }
            busy={busy !== null}
            onChoice={(choice) => onChoice(section.section, choice)}
          />
        ))}
      </ul>
      <div className="mt-2 flex items-center justify-end gap-1">
        <Button
          data-ui="control"
          data-backup-cancel
          size="xs"
          variant="ghost"
          disabled={busy !== null}
          onClick={onCancel}
        >
          {busy === "discard" ? <Spinner /> : null}
          <span>{t("backup.cancel")}</span>
        </Button>
        <Button
          data-ui="control"
          data-backup-apply={planned}
          size="xs"
          variant="default"
          disabled={busy !== null || planned === 0}
          onClick={onApply}
        >
          {busy === "apply" ? <Spinner /> : null}
          <span>{fill(t("backup.apply"), { n: String(planned) })}</span>
        </Button>
      </div>
    </section>
  )
}
