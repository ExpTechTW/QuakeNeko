/**
 * The status levels (docs/DESIGN.md, "Status and channel health"): `ok`,
 * `warn`, `danger` and neutral `none`. Each has one token, and is never shown
 * by colour alone: always with its icon (✓ ⚠ ✕ –, `StatusIcon`) or its words.
 */
export type StatusLevel = "ok" | "warn" | "danger" | "none"

interface StatusLevelStyle {
  /** The token, for inline styles. */
  token: string
  /** The token's CSS variable name, for canvas and map colours. */
  name: `--${string}`
  /** Text and icon colour. */
  text: string
  /** A solid fill: a bar, a dot. */
  fill: string
  /** A chip: tinted, outlined, with readable text (foreground on the tint). */
  chip: string
}

export const STATUS_LEVEL_STYLE: Record<StatusLevel, StatusLevelStyle> = {
  ok: {
    token: "var(--ok)",
    name: "--ok",
    text: "text-ok",
    fill: "bg-ok",
    chip: "border-ok/50 bg-ok/10 text-foreground",
  },
  warn: {
    token: "var(--warn)",
    name: "--warn",
    text: "text-warn",
    fill: "bg-warn",
    chip: "border-warn/50 bg-warn/10 text-foreground",
  },
  danger: {
    token: "var(--danger)",
    name: "--danger",
    text: "text-danger",
    fill: "bg-danger",
    chip: "border-danger/50 bg-danger/10 text-foreground",
  },
  none: {
    token: "var(--muted-foreground)",
    name: "--muted-foreground",
    text: "text-muted-foreground",
    fill: "bg-muted-foreground",
    chip: "border-border bg-raised text-foreground",
  },
}
