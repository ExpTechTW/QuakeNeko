import {
  DEFAULT_WEBHOOK_MIN_MAGNITUDE,
  type WebhookConfig,
} from "@/engine/discord.ts"

/**
 * The Discord settings page's draft of the webhook list (Settings →
 * Discord 通知). The engine owns `discord.webhooks`; the page edits rows
 * and saves the whole list with `set{discord, {webhooks}}`, which the
 * engine validates as one section. A row the engine refuses keeps its
 * draft and shows the error at the field the error's path names, while
 * the rest of the list still saves: the refused row is sent as the store
 * holds it (or left out when it was never saved) in a second try.
 */

/** The fields of a webhook the engine checks and the page shows errors at. */
export type WebhookField = "label" | "url" | "min_magnitude"

/** One webhook row as the page edits it. */
export interface WebhookDraft {
  /** The page's key for the row; never sent. */
  id: string
  label: string
  url: string
  enabled: boolean
  /** The threshold as typed. */
  magnitude: string
  /** What the store holds for this row; null until it is first saved. */
  saved: WebhookConfig | null
}

let rowSeq = 0

/** A key for a new row. */
export function newRowId(): string {
  rowSeq += 1
  return `webhook-${rowSeq}`
}

/** A threshold as the field shows it: one decimal at least (`3.0`, `2.75`). */
export function magnitudeText(magnitude: number): string {
  return Number.isInteger(magnitude) ? magnitude.toFixed(1) : String(magnitude)
}

/** The typed threshold as a number; null when it is not one. */
export function parseMagnitude(text: string): number | null {
  const trimmed = text.trim()
  if (trimmed === "") {
    return null
  }
  const value = Number(trimmed)
  return Number.isFinite(value) ? value : null
}

/** The row of a stored webhook. */
export function rowOf(hook: WebhookConfig, id: string): WebhookDraft {
  return {
    id,
    label: hook.label,
    url: hook.url,
    enabled: hook.enabled,
    magnitude: magnitudeText(hook.min_magnitude),
    saved: hook,
  }
}

/** A new row with the engine's defaults; it is not saved until it has a URL. */
export function newRow(id: string = newRowId()): WebhookDraft {
  return {
    id,
    label: "",
    url: "",
    enabled: true,
    magnitude: magnitudeText(DEFAULT_WEBHOOK_MIN_MAGNITUDE),
    saved: null,
  }
}

/** The rows of the stored list. */
export function rowsOf(
  stored: readonly WebhookConfig[],
  makeId: () => string = newRowId
): WebhookDraft[] {
  return stored.map((hook) => rowOf(hook, makeId()))
}

/** A row never saved and still without a URL: there is nothing to send. */
export function isUnstarted(row: WebhookDraft): boolean {
  return row.saved === null && row.url.trim() === ""
}

/** Whether another row may be added: the list holds fewer than `max`. */
export function canAddWebhook(rows: readonly unknown[], max: number): boolean {
  return rows.length < max
}

export function sameWebhooks(
  a: readonly WebhookConfig[],
  b: readonly WebhookConfig[]
): boolean {
  return (
    a.length === b.length &&
    a.every((hook, i) => {
      const other = b[i]
      return (
        other !== undefined &&
        hook.label === other.label &&
        hook.url === other.url &&
        hook.enabled === other.enabled &&
        hook.min_magnitude === other.min_magnitude
      )
    })
  )
}

/** A `webhooks` list to send, and the row each of its entries came from. */
export interface WebhooksPatch {
  webhooks: WebhookConfig[]
  /** `ids[i]` is the row of `webhooks[i]`: an error at `webhooks[i]` is its. */
  ids: string[]
}

/**
 * The `webhooks` list `rows` make, label and URL trimmed (as the engine
 * stores them). A row not started is left out. A row in `hold` (the engine
 * refused its draft) or whose threshold is not a number sends what the
 * store holds for it, or is left out when it was never saved.
 */
export function webhooksPatch(
  rows: readonly WebhookDraft[],
  hold: ReadonlySet<string> = new Set()
): WebhooksPatch {
  const webhooks: WebhookConfig[] = []
  const ids: string[] = []
  for (const row of rows) {
    const magnitude = parseMagnitude(row.magnitude)
    if (hold.has(row.id) || magnitude === null || isUnstarted(row)) {
      if (row.saved) {
        webhooks.push(row.saved)
        ids.push(row.id)
      }
      continue
    }
    webhooks.push({
      label: row.label.trim(),
      url: row.url.trim(),
      enabled: row.enabled,
      min_magnitude: magnitude,
    })
    ids.push(row.id)
  }
  return { webhooks, ids }
}

/**
 * The rows once the store's list is `stored`. When it is what the rows
 * think the store holds, nothing changes. When it is `sent`, the page's own
 * save came back: each sent row now holds what was stored for it, and the
 * drafts stay as typed. Otherwise another window changed the list: the
 * rows become the stored list (keeping their keys in order, so no field
 * loses focus), followed by the rows not saved yet.
 */
export function syncRows(
  rows: readonly WebhookDraft[],
  stored: readonly WebhookConfig[],
  sent: WebhooksPatch | null,
  makeId: () => string = newRowId
): readonly WebhookDraft[] {
  const believed = rows.flatMap((row) => (row.saved ? [row.saved] : []))
  if (sameWebhooks(believed, stored)) {
    return rows
  }
  if (sent && sameWebhooks(sent.webhooks, stored)) {
    return rows.map((row) => {
      const at = sent.ids.indexOf(row.id)
      const saved = at < 0 ? null : (stored[at] ?? null)
      const kept =
        saved === null
          ? row.saved === null
          : row.saved !== null && sameWebhooks([saved], [row.saved])
      return kept ? row : { ...row, saved }
    })
  }
  const savedRows = rows.filter((row) => row.saved !== null)
  return [
    ...stored.map((hook, i) => rowOf(hook, savedRows[i]?.id ?? makeId())),
    ...rows.filter((row) => row.saved === null),
  ]
}

/** One problem of a refused `set`: its path in the section, and why. */
export interface SettingsProblem {
  /** `webhooks[1].url`; null for a problem of the whole section or no path. */
  path: string | null
  message: string
}

/** The text of an engine error (Tauri rejects with a string, the mock with an `Error`). */
export function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

const INVALID = "invalid settings: "

/**
 * The problems of a `set` the engine refused: `invalid settings:
 * <section>.<path>: <message>; …` (`ConfigError::Invalid`). Any other
 * error is one problem without a path.
 */
export function settingsProblems(
  error: unknown,
  section: string
): SettingsProblem[] {
  const text = errorText(error)
  if (!text.startsWith(INVALID)) {
    return [{ path: null, message: text }]
  }
  const body = text.slice(INVALID.length)
  const starts = [
    ...body.matchAll(
      new RegExp(`(?:^|; )${section}(?:\\.([^\\s:;]+))?: `, "g")
    ),
  ]
  if (starts.length === 0) {
    return [{ path: null, message: body }]
  }
  return starts.map((match, i) => {
    const from = match.index + match[0].length
    const to = starts[i + 1]?.index ?? body.length
    return { path: match[1] ?? null, message: body.slice(from, to) }
  })
}

/** What is wrong with a field, which the page words in its locale. */
export type FieldErrorKind = "url" | "duplicate" | "label" | "magnitude"

export interface FieldError {
  kind: FieldErrorKind
  /** The engine's words (never the token); empty for the page's own check. */
  detail: string
}

export type RowErrors = Partial<Record<WebhookField, FieldError>>

export type DiscordOption = "update_mode" | "image_theme"

/** The errors the section shows, each where its path points. */
export interface DiscordErrors {
  /** By row key. */
  rows: Record<string, RowErrors>
  /** At the update mode or image theme control: the engine's words. */
  options: Partial<Record<DiscordOption, string>>
  /** Anything else (the list as a whole, the store), as the engine said it. */
  other: string[]
}

export const NO_DISCORD_ERRORS: DiscordErrors = {
  rows: {},
  options: {},
  other: [],
}

const ROW_PATH = /^webhooks\[(\d+)\]\.(label|url|min_magnitude)$/

/** The `{id}` of a webhook URL, which the engine keys webhooks by; null without one. */
function webhookKey(url: string): string | null {
  return /\/api\/webhooks\/(\d+)\//.exec(url)?.[1] ?? null
}

/**
 * The problems of a refused `webhooks` list placed at the rows they name.
 * The error text carries no problem code, so a URL refused as a duplicate
 * (`duplicate_key`) is told by the engine's wording ("is listed twice") or
 * by an earlier entry of `sent` with the same webhook id.
 */
export function discordErrors(
  problems: readonly SettingsProblem[],
  sent: WebhooksPatch
): DiscordErrors {
  const out: DiscordErrors = { rows: {}, options: {}, other: [] }
  for (const problem of problems) {
    const match = problem.path === null ? null : ROW_PATH.exec(problem.path)
    const index = match ? Number(match[1]) : -1
    const id = sent.ids[index]
    const field = match?.[2] as WebhookField | undefined
    if (id !== undefined && field !== undefined) {
      const row = out.rows[id] ?? {}
      if (!row[field]) {
        row[field] = {
          kind: kindOf(field, problem.message, sent, index),
          detail: problem.message,
        }
      }
      out.rows[id] = row
    } else if (
      problem.path === "update_mode" ||
      problem.path === "image_theme"
    ) {
      out.options[problem.path] = problem.message
    } else {
      out.other.push(
        problem.path === null
          ? problem.message
          : `${problem.path}: ${problem.message}`
      )
    }
  }
  return out
}

function kindOf(
  field: WebhookField,
  message: string,
  sent: WebhooksPatch,
  index: number
): FieldErrorKind {
  switch (field) {
    case "label":
      return "label"
    case "min_magnitude":
      return "magnitude"
    case "url": {
      const url = sent.webhooks[index]?.url ?? ""
      const key = webhookKey(url)
      const listed =
        key !== null &&
        sent.webhooks
          .slice(0, index)
          .some((hook) => webhookKey(hook.url) === key)
      return /listed twice/.test(message) || listed ? "duplicate" : "url"
    }
  }
}

/** The page's own check: a threshold that is not a number is never sent. */
export function localDiscordErrors(
  rows: readonly WebhookDraft[]
): DiscordErrors {
  const out: DiscordErrors = { rows: {}, options: {}, other: [] }
  for (const row of rows) {
    if (!isUnstarted(row) && parseMagnitude(row.magnitude) === null) {
      out.rows[row.id] = { min_magnitude: { kind: "magnitude", detail: "" } }
    }
  }
  return out
}

/** `a` and `b` together; for a field in both, `a`'s error. */
export function mergeDiscordErrors(
  a: DiscordErrors,
  b: DiscordErrors
): DiscordErrors {
  const rows: Record<string, RowErrors> = { ...b.rows }
  for (const [id, errors] of Object.entries(a.rows)) {
    rows[id] = { ...b.rows[id], ...errors }
  }
  return {
    rows,
    options: { ...b.options, ...a.options },
    other: [...new Set([...a.other, ...b.other])],
  }
}

/** Sends one `webhooks` list; rejects with the engine's error. */
export type SendWebhooks = (webhooks: WebhookConfig[]) => Promise<unknown>

/**
 * Saves `rows`: sends the list they make unless the store already holds it
 * (`stored()` is read before each try). When the engine refuses rows, it
 * sends the list again with those rows held as stored, so every other
 * change still saves. `onSend` sees each list just before it goes out.
 * Resolves with the errors to show; never rejects.
 */
export async function saveWebhooks(
  rows: readonly WebhookDraft[],
  stored: () => readonly WebhookConfig[],
  send: SendWebhooks,
  onSend: (patch: WebhooksPatch) => void = () => undefined
): Promise<DiscordErrors> {
  let errors = localDiscordErrors(rows)
  const hold = new Set(Object.keys(errors.rows))
  let patch = webhooksPatch(rows, hold)
  for (let attempt = 0; attempt < 2; attempt += 1) {
    if (sameWebhooks(patch.webhooks, stored())) {
      break
    }
    onSend(patch)
    try {
      await send(patch.webhooks)
      break
    } catch (error) {
      const found = discordErrors(settingsProblems(error, "discord"), patch)
      errors = mergeDiscordErrors(errors, found)
      const refused = Object.keys(found.rows).filter((id) => !hold.has(id))
      if (refused.length === 0) {
        break
      }
      for (const id of refused) {
        hold.add(id)
      }
      patch = webhooksPatch(rows, hold)
    }
  }
  return errors
}

/**
 * Where a test message for `row` goes: the stored webhook with the row's
 * URL (by index, as the engine tests a saved webhook), else the typed URL;
 * null when the row has no URL.
 */
export function testTarget(
  row: Pick<WebhookDraft, "url">,
  stored: readonly WebhookConfig[]
): { index: number } | { url: string } | null {
  const url = row.url.trim()
  if (url === "") {
    return null
  }
  const index = stored.findIndex((hook) => hook.url === url)
  return index >= 0 ? { index } : { url }
}
