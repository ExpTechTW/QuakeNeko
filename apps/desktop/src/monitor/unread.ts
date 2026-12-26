import type { AutoEventItem } from "@/engine/client.ts"

/**
 * Unread automatic events (docs/DESIGN.md, "事件 column"): the revision of each
 * event as it was when the 自動 group was last viewed. A row is unread when it
 * arrived since (unknown id) or changed since (a higher revision). A withdrawn
 * event is never unread: the monitor does not notify it.
 */
export type AutoSeen = Readonly<Record<string, number>>

/** Ids kept when the map grows past this (replays bring their own ids). */
export const SEEN_MAX = 1000

export function isUnread(
  item: Pick<AutoEventItem, "id" | "revision" | "status">,
  seen: AutoSeen
): boolean {
  if (item.status === "withdrawn") {
    return false
  }
  const revision = seen[item.id]
  return revision === undefined || item.revision > revision
}

/** The 事件 tab's badge count. */
export function unreadAutoCount(
  items: Pick<AutoEventItem, "id" | "revision" | "status">[],
  seen: AutoSeen
): number {
  return items.reduce(
    (count, item) => count + (isUnread(item, seen) ? 1 : 0),
    0
  )
}

/**
 * `seen` with every item marked as viewed. Returns `seen` itself when
 * nothing changes. Other ids are kept (a replay's list must not make the
 * live list unread again) until the map passes `SEEN_MAX`.
 */
export function markSeen(
  seen: AutoSeen,
  items: Pick<AutoEventItem, "id" | "revision">[]
): AutoSeen {
  let changed = false
  const next: Record<string, number> = { ...seen }
  for (const item of items) {
    const before = next[item.id]
    if (before === undefined || item.revision > before) {
      next[item.id] = item.revision
      changed = true
    }
  }
  if (!changed) {
    return seen
  }
  if (Object.keys(next).length > SEEN_MAX) {
    return Object.fromEntries(
      items.map((item) => [item.id, next[item.id] ?? item.revision])
    )
  }
  return next
}

/** Reads a persisted map; anything that is not `{ id: revision }` is dropped. */
export function readSeen(value: unknown): AutoSeen {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return {}
  }
  const out: Record<string, number> = {}
  for (const [id, revision] of Object.entries(value)) {
    if (typeof revision === "number" && Number.isFinite(revision)) {
      out[id] = revision
    }
  }
  return out
}
