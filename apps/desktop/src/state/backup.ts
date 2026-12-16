import type {
  BackupCommand,
  BackupDiff,
  BackupReply,
  BackupSectionInfo,
  BackupSectionPreview,
  EngineClient,
  ImportMode,
  SectionName,
} from "@/engine/client.ts"
import { holdLayoutForImport } from "./layout.ts"

/**
 * The Backup tab's side of `backup_command` (docs/STATE.md 3.5, P20): thin
 * wrappers around the five commands, and the pure rules the page follows
 * for its ticks, its plan and its messages.
 */

export type ExportedReply = Extract<BackupReply, { type: "exported" }>
export type PreviewReply = Extract<BackupReply, { type: "preview" }>
export type AppliedReply = Extract<BackupReply, { type: "applied" }>

/**
 * The problem codes of docs/SETTINGS_FORMAT.md section 8. Each has the
 * label `backup.problem.<code>`.
 */
export const PROBLEM_CODES = [
  "not_gzip_or_json",
  "corrupt_gzip",
  "invalid_json",
  "not_an_archive",
  "unsupported_version",
  "too_large",
  "missing_field",
  "newer_schema",
  "invalid_section",
  "invalid_value",
  "duplicate_key",
  "unknown_section",
  "dropped_reference",
  "applies_on_restart",
] as const

export type ProblemCode = (typeof PROBLEM_CODES)[number]

export function isProblemCode(code: string): code is ProblemCode {
  return (PROBLEM_CODES as readonly string[]).includes(code)
}

/** What a failed command said: a known code, or none, and the engine's text. */
export interface BackupFailure {
  /** A problem code, `expired` for a stale preview, or null. */
  code: ProblemCode | "expired" | null
  /** The engine's message, without a leading code. */
  detail: string
}

function messageOf(error: unknown): string {
  if (typeof error === "string") {
    return error
  }
  // Not `instanceof Error`: an error may come from another realm (a test's
  // second page shares the first page's engine).
  if (
    typeof error === "object" &&
    error !== null &&
    "message" in error &&
    typeof error.message === "string"
  ) {
    return error.message
  }
  return String(error)
}

/**
 * A command's error as the page names it. The engine starts a file-level
 * error with its problem code (`not_an_archive: …`); a stale preview token
 * has its own sentence.
 */
export function backupFailure(error: unknown): BackupFailure {
  const message = messageOf(error)
  const match = /^([a-z_]+): ([\s\S]*)$/.exec(message)
  if (match && isProblemCode(match[1])) {
    return { code: match[1], detail: match[2] }
  }
  if (message.startsWith("the preview was discarded or has expired")) {
    return { code: "expired", detail: message }
  }
  return { code: null, detail: message }
}

/** The export's default ticks: `default_export`, never a section it cannot write. */
export function defaultExportTicks(
  sections: readonly BackupSectionInfo[]
): Set<SectionName> {
  return new Set(
    sections
      .filter((info) => info.default_export && !info.read_only)
      .map((info) => info.section)
  )
}

/** The sections an export sends: the ticked ones it can write, in inventory order. */
export function exportSections(
  sections: readonly BackupSectionInfo[],
  ticks: ReadonlySet<SectionName>
): SectionName[] {
  return sections
    .filter((info) => ticks.has(info.section) && !info.read_only)
    .map((info) => info.section)
}

/** One preview row as the page holds it. */
export interface ImportChoice {
  selected: boolean
  mode: ImportMode
}

/**
 * The preview's defaults (format section 9): importable sections that
 * change something are ticked, each with its default mode.
 */
export function defaultImportChoices(
  sections: readonly BackupSectionPreview[]
): Record<string, ImportChoice> {
  const out: Record<string, ImportChoice> = {}
  for (const s of sections) {
    out[s.section] = {
      selected: s.importable && s.selected,
      mode: s.default_mode,
    }
  }
  return out
}

/**
 * The `apply` plan: each ticked, importable section with its mode. A row on
 * `skip`, unticked or disabled is left out, so it is never touched.
 */
export function importPlan(
  sections: readonly BackupSectionPreview[],
  choices: Readonly<Record<string, ImportChoice>>
): Partial<Record<SectionName, ImportMode>> {
  const plan: Partial<Record<SectionName, ImportMode>> = {}
  for (const s of sections) {
    const choice = choices[s.section]
    if (
      !s.known ||
      !s.importable ||
      !choice?.selected ||
      choice.mode === "skip" ||
      !s.modes.includes(choice.mode)
    ) {
      continue
    }
    plan[s.section as SectionName] = choice.mode
  }
  return plan
}

/** True when a diff says the default mode changes nothing. */
export function unchanged(diff: BackupDiff): boolean {
  return "fields" in diff
    ? diff.fields.length === 0
    : diff.added + diff.changed + diff.removed === 0
}

/** A size for people: `512 B`, `1.5 KB`, `12.0 MB`. */
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 1024) {
    return `${Math.max(0, Math.round(bytes || 0))} B`
  }
  if (bytes < 1024 * 1024) {
    return `${(bytes / 1024).toFixed(1)} KB`
  }
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`
}

export interface BackupActions {
  inventory(): Promise<BackupSectionInfo[]>
  /** Opens the save dialog; null when it was closed. */
  export(
    sections: SectionName[],
    includeDownloaded: boolean
  ): Promise<ExportedReply | null>
  /** Opens the file dialog; null when it was closed. */
  preview(): Promise<PreviewReply | null>
  /**
   * Imports the plan. One that writes `workspace` holds the main window's
   * layout saves in this webview until the reply, then has it load the
   * imported layout (`holdLayoutForImport`).
   */
  apply(
    token: string,
    plan: Partial<Record<SectionName, ImportMode>>
  ): Promise<AppliedReply>
  /** Drops the preview; always succeeds for a stale token. */
  discard(token: string): Promise<void>
}

function unexpected(cmd: BackupCommand, reply: BackupReply): Error {
  return new Error(`backup ${cmd.type}: unexpected reply ${reply.type}`)
}

export function backupActions(
  engine: Pick<EngineClient, "backup">,
  hold: () => (imported: boolean) => void = holdLayoutForImport
): BackupActions {
  return {
    async inventory() {
      const cmd: BackupCommand = { type: "inventory" }
      const reply = await engine.backup(cmd)
      if (reply.type !== "inventory") {
        throw unexpected(cmd, reply)
      }
      return reply.sections
    },
    async export(sections, includeDownloaded) {
      const cmd: BackupCommand = {
        type: "export",
        sections,
        include_downloaded_responses: includeDownloaded,
        path: null,
      }
      const reply = await engine.backup(cmd)
      if (reply.type === "cancelled") {
        return null
      }
      if (reply.type !== "exported") {
        throw unexpected(cmd, reply)
      }
      return reply
    },
    async preview() {
      const cmd: BackupCommand = { type: "preview", path: null }
      const reply = await engine.backup(cmd)
      if (reply.type === "cancelled") {
        return null
      }
      if (reply.type !== "preview") {
        throw unexpected(cmd, reply)
      }
      return reply
    },
    async apply(token, plan) {
      const cmd: BackupCommand = { type: "apply", token, plan }
      const workspace =
        plan.workspace !== undefined && plan.workspace !== "skip"
      const release = workspace ? hold() : null
      let imported = false
      try {
        const reply = await engine.backup(cmd)
        if (reply.type !== "applied") {
          throw unexpected(cmd, reply)
        }
        imported = reply.sections.some((s) => s.section === "workspace")
        return reply
      } finally {
        release?.(imported)
      }
    },
    async discard(token) {
      await engine.backup({ type: "discard", token })
    },
  }
}
