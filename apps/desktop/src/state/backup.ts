import type {
  BackupCommand,
  BackupDiff,
  BackupReply,
  BackupSectionInfo,
  BackupSectionPreview,
  BackupSummary,
  ConfigView,
  DisplaySettings,
  EngineClient,
  GeneralSettings,
  ImportMode,
  MapSettings,
  SectionName,
} from "@/engine/client.ts"
import { fill, type Locale } from "@/i18n/index.ts"
import type { SpectroPalette } from "@/wave/spectro.ts"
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

/**
 * The labels of the setting values a summary names, as the settings pages
 * show them. Listed literally so every key stays findable in the source.
 */
const SUMMARY_LABELS: {
  locale: Record<GeneralSettings["locale"], string>
  timezone: Record<GeneralSettings["timezone"], string>
  theme: Record<GeneralSettings["theme"], string>
  picker: Record<ConfigView["stations"]["picker_mode"], string>
  density: Record<DisplaySettings["density"], string>
  pick_display: Record<DisplaySettings["pick_display"], string>
  palette: Record<SpectroPalette, string>
  base: Record<MapSettings["base"], string>
} = {
  locale: {
    "zh-TW": "lang.zh-TW",
    "zh-CN": "lang.zh-CN",
    en: "lang.en",
    ja: "lang.ja",
  },
  timezone: {
    taipei: "settings.timezone_taipei",
    utc: "settings.timezone_utc",
  },
  theme: {
    system: "settings.theme_system",
    light: "settings.theme_light",
    dark: "settings.theme_dark",
  },
  picker: { map: "history.picker_map", list: "history.picker_list" },
  density: {
    compact: "settings.density_compact",
    standard: "settings.density_standard",
    spacious: "settings.density_spacious",
  },
  pick_display: { current: "wave.picks_current", all: "wave.picks_all" },
  palette: {
    inferno: "settings.palette_inferno",
    swarm: "settings.palette_swarm",
    viridis: "settings.palette_viridis",
    magma: "settings.palette_magma",
    plasma: "settings.palette_plasma",
    turbo: "settings.palette_turbo",
    grayscale: "settings.palette_grayscale",
  },
  base: {
    standard: "map.base_standard",
    terrain: "map.base_terrain",
    streets: "map.base_streets",
  },
}

/**
 * A section's summary in the page's words: `backup.summary.<kind>` filled
 * with the summary's counts and names. A kind whose noun follows a count
 * has `_one` / `_other` forms, picked by the locale's plural rules (only
 * English has a `one` form here). Setting values use their own labels; a
 * value this build does not know is shown as the engine spells it.
 */
/** The summaries with a count, each with `_one` / `_other` keys. */
export const COUNTED_SUMMARY_KINDS = [
  "sources",
  "stations",
  "channel_prefs",
  "keybindings",
  "workspace",
  "window",
  "responses",
] as const

export function formatBackupSummary(
  summary: BackupSummary,
  t: (key: string) => string,
  locale: Locale
): string {
  const label = <K extends string>(labels: Record<K, string>, value: K) => {
    const key = (labels as Record<string, string | undefined>)[value]
    return key === undefined ? String(value) : t(key)
  }
  const counted = (
    kind: (typeof COUNTED_SUMMARY_KINDS)[number],
    count: number,
    values: Record<string, string> = {}
  ) => {
    const form = new Intl.PluralRules(locale).select(count)
    const name = `${kind}_${form === "one" ? "one" : "other"}`
    return fill(t(`backup.summary.${name}`), {
      count: String(count),
      ...values,
    })
  }
  switch (summary.kind) {
    case "general":
      return fill(t("backup.summary.general"), {
        locale: label(SUMMARY_LABELS.locale, summary.locale),
        timezone: label(SUMMARY_LABELS.timezone, summary.timezone),
        theme: label(SUMMARY_LABELS.theme, summary.theme),
      })
    case "ntp_server":
      return fill(t("backup.summary.ntp_server"), { host: summary.host })
    case "ntp_built_in":
      return t("backup.summary.ntp_built_in")
    case "sources":
      return counted("sources", summary.count, {
        names: summary.names.join(t("backup.summary.separator")),
      })
    case "subscriptions":
      return fill(t("backup.summary.subscriptions"), {
        pinned: String(summary.pinned),
        unpinned: String(summary.unpinned),
      })
    case "stations":
      return counted("stations", summary.history_stations, {
        picker: label(SUMMARY_LABELS.picker, summary.picker),
      })
    case "monitor":
      return fill(t("backup.summary.monitor"), {
        step: String(summary.step_s),
        window: String(summary.window_s),
        magnitude: String(summary.notify_magnitude),
      })
    case "locate":
      return fill(t("backup.summary.locate"), {
        method: summary.method,
        model: summary.model,
        terms: summary.station_terms
          ? t("backup.summary.station_terms_on")
          : t("backup.summary.station_terms_off"),
      })
    case "display":
      return fill(t("backup.summary.display"), {
        density: label(SUMMARY_LABELS.density, summary.density),
        picks: label(SUMMARY_LABELS.pick_display, summary.pick_display),
        palette: label(SUMMARY_LABELS.palette, summary.palette),
        window: String(summary.spectro_window_s),
      })
    case "channel_prefs":
      return counted("channel_prefs", summary.channels)
    case "map":
      return fill(t("backup.summary.map"), {
        base: label(SUMMARY_LABELS.base, summary.base),
      })
    case "keybindings":
      return counted("keybindings", summary.overrides)
    case "workspace":
      return counted("workspace", summary.rows)
    case "window":
      return counted("window", summary.windows)
    case "responses":
      return counted("responses", summary.epochs, {
        imported: String(summary.imported),
        downloaded: String(summary.downloaded),
        stations: String(summary.stations),
      })
    case "newer_schema":
      return fill(t("backup.summary.newer_schema"), {
        schema: String(summary.schema),
      })
    case "empty":
      return t("backup.summary.empty")
  }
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
