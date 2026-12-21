/**
 * The `discord` settings section (`qn_engine::discord::settings`,
 * docs/SETTINGS_FORMAT.md section 4): the webhooks the live monitor's
 * automatic reports go to, and the engine's rules for them, which the
 * MockEngine applies as the engine does.
 *
 * A webhook URL carries its token, a secret that can post to the user's
 * channel. The settings view carries the URLs in full because the settings
 * page edits them; nothing else may show one unmasked.
 */

/** How the later reports of an event reach a webhook. */
export type UpdateMode = "new" | "edit"

/** The report image's look. */
export type ImageTheme = "dark" | "light"

/** One webhook (`WebhookConfig`). */
export interface WebhookConfig {
  /** The user's name for it; may be empty. */
  label: string
  /** `https://discord.com/api/webhooks/{id}/{token}`. */
  url: string
  enabled: boolean
  /** An automatic event is posted here once its headline magnitude reaches this. */
  min_magnitude: number
}

/** `ConfigView.discord` (`DiscordSettings`). */
export interface DiscordSettings {
  webhooks: WebhookConfig[]
  update_mode: UpdateMode
  image_theme: ImageTheme
}

/** `ConfigView.limits.discord` (`DiscordLimits`). */
export interface DiscordLimits {
  max_webhooks: number
  /** `[min, max]` of `webhooks[].min_magnitude`. */
  min_magnitude: [number, number]
  /** Longest `webhooks[].label`, in characters. */
  max_label_chars: number
}

/** Where a test message goes: a stored webhook by index, or a typed URL. */
export type DiscordTarget = { index: number } | { url: string }

/** A new webhook's `min_magnitude` (`DEFAULT_MIN_MAGNITUDE`). */
export const DEFAULT_WEBHOOK_MIN_MAGNITUDE = 3

/** The section of a new store. */
export function defaultDiscordSettings(): DiscordSettings {
  return { webhooks: [], update_mode: "new", image_theme: "dark" }
}

/** The engine's limits (`ConfigLimits::default`). */
export function defaultDiscordLimits(): DiscordLimits {
  return { max_webhooks: 5, min_magnitude: [-5, 10], max_label_chars: 100 }
}

/** The hosts a webhook URL may name. */
const HOSTS = new Set([
  "discord.com",
  "ptb.discord.com",
  "canary.discord.com",
  "discordapp.com",
  "ptb.discordapp.com",
  "canary.discordapp.com",
])

/** What the engine refuses a URL with (`URL_RULE`). It never repeats the URL. */
export const WEBHOOK_URL_RULE =
  "must be a Discord webhook URL, https://discord.com/api/webhooks/{id}/{token} (discordapp.com and the ptb. and canary. hosts too)"

const WEBHOOK_PATH = /^api\/webhooks\/(\d{1,25})\/([A-Za-z0-9_-]{1,200})$/

/**
 * The id and token of `https://{host}/api/webhooks/{id}/{token}`, `host`
 * one of Discord's; null for anything else (`parse_webhook_url`).
 */
export function parseWebhookUrl(
  url: string
): { id: string; token: string } | null {
  if (!url.startsWith("https://")) {
    return null
  }
  const rest = url.slice("https://".length)
  const slash = rest.indexOf("/")
  if (slash < 0 || !HOSTS.has(rest.slice(0, slash).toLowerCase())) {
    return null
  }
  const parts = WEBHOOK_PATH.exec(rest.slice(slash + 1))
  return parts ? { id: parts[1] ?? "", token: parts[2] ?? "" } : null
}

/** The URL as problems may show it: `…/webhooks/{id}/****`. */
export function maskWebhookUrl(url: string): string {
  const parts = parseWebhookUrl(url.trim())
  return parts ? `…/webhooks/${parts.id}/****` : "…/webhooks/****"
}

/** One broken rule: where (`webhooks[1].url`) and why, never the URL. */
export interface DiscordIssue {
  path: string
  message: string
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value)
}

/**
 * The section `data` would be, or its problems, as the engine checks it:
 * first the types (`discord_raw_rules`), then the rules
 * (`DiscordSettings::issues`) on the values with their defaults. The
 * settings returned are trimmed (`normalize`).
 */
export function checkDiscordSettings(
  data: Record<string, unknown>,
  limits: DiscordLimits
): { settings: DiscordSettings } | { issues: DiscordIssue[] } {
  const raw: DiscordIssue[] = []
  const list = data.webhooks ?? []
  if (!Array.isArray(list)) {
    raw.push({ path: "webhooks", message: "must be a list" })
  } else {
    list.forEach((item: unknown, i) => {
      if (!isRecord(item)) {
        raw.push({ path: `webhooks[${i}]`, message: "must be an object" })
        return
      }
      const checks: [string, (v: unknown) => boolean, string][] = [
        ["label", (v) => typeof v === "string", "must be a string"],
        ["url", (v) => typeof v === "string", "must be a string"],
        ["enabled", (v) => typeof v === "boolean", "must be true or false"],
        ["min_magnitude", (v) => typeof v === "number", "must be a number"],
      ]
      for (const [field, ok, message] of checks) {
        if (item[field] !== undefined && !ok(item[field])) {
          raw.push({ path: `webhooks[${i}].${field}`, message })
        }
      }
    })
  }
  const choices: [string, string[]][] = [
    ["update_mode", ["new", "edit"]],
    ["image_theme", ["dark", "light"]],
  ]
  for (const [field, allowed] of choices) {
    const value = data[field]
    if (value !== undefined && !allowed.includes(value as string)) {
      raw.push({
        path: field,
        message: `must be "${allowed[0]}" or "${allowed[1]}"`,
      })
    }
  }
  if (raw.length > 0) {
    return { issues: raw }
  }
  const defaults = defaultDiscordSettings()
  const settings: DiscordSettings = {
    webhooks: (list as Record<string, unknown>[]).map((item) => ({
      label: String(item.label ?? "").trim(),
      url: String(item.url ?? "").trim(),
      enabled: (item.enabled as boolean | undefined) ?? true,
      min_magnitude:
        (item.min_magnitude as number | undefined) ??
        DEFAULT_WEBHOOK_MIN_MAGNITUDE,
    })),
    update_mode:
      (data.update_mode as UpdateMode | undefined) ?? defaults.update_mode,
    image_theme:
      (data.image_theme as ImageTheme | undefined) ?? defaults.image_theme,
  }
  const issues: DiscordIssue[] = []
  if (settings.webhooks.length > limits.max_webhooks) {
    issues.push({
      path: "webhooks",
      message: `at most ${limits.max_webhooks} webhooks, got ${settings.webhooks.length}`,
    })
  }
  const seen = new Set<string>()
  const [lo, hi] = limits.min_magnitude
  settings.webhooks.forEach((hook, i) => {
    const parts = parseWebhookUrl(hook.url)
    if (!parts) {
      issues.push({ path: `webhooks[${i}].url`, message: WEBHOOK_URL_RULE })
    } else if (seen.has(parts.id)) {
      issues.push({
        path: `webhooks[${i}].url`,
        message: `webhook ${maskWebhookUrl(hook.url)} is listed twice`,
      })
    } else {
      seen.add(parts.id)
    }
    const chars = [...hook.label].length
    if (chars > limits.max_label_chars) {
      issues.push({
        path: `webhooks[${i}].label`,
        message: `must be at most ${limits.max_label_chars} characters, got ${chars}`,
      })
    }
    const m = hook.min_magnitude
    if (!(Number.isFinite(m) && m >= lo && m <= hi)) {
      issues.push({
        path: `webhooks[${i}].min_magnitude`,
        message: `must be between ${lo} and ${hi}, got ${m}`,
      })
    }
  })
  return issues.length > 0 ? { issues } : { settings }
}
