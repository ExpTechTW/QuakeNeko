import type { SavedEvent } from "@/engine/client.ts"

/**
 * Reviewed automatic events (docs/DESIGN.md, "事件 column"): an automatic event
 * is reviewed once the event folder holds a saved event reviewed from it, its
 * `source` naming that automatic id. The saved list refreshes in every
 * window after any save, so the live window's 自動 rows follow it.
 */

/** The automatic ids the saved events were reviewed from. */
export function reviewedAutoIds(
  items: readonly Pick<SavedEvent, "source">[] | null | undefined
): ReadonlySet<string> {
  const ids = new Set<string>()
  for (const item of items ?? []) {
    const source = item.source
    if (source?.kind === "auto" && source.id.trim() !== "") {
      ids.add(source.id)
    }
  }
  return ids
}

/** A saved event's epicentre, or null when it has none. */
export function savedEpicentre(
  item: Pick<SavedEvent, "lat" | "lon">
): { lat: number; lon: number } | null {
  const { lat, lon } = item
  if (lat == null || lon == null) {
    return null
  }
  return Number.isFinite(lat) && Number.isFinite(lon) ? { lat, lon } : null
}
