/** The spans the history query lists, in seconds, with their label keys. */
export const HISTORY_SPANS: readonly { secs: number; key: string }[] = [
  { secs: 300, key: "history.span_5m" },
  { secs: 600, key: "history.span_10m" },
  { secs: 1800, key: "history.span_30m" },
  { secs: 3600, key: "history.span_1h" },
  { secs: 7200, key: "history.span_2h" },
  { secs: 21600, key: "history.span_6h" },
]

/** A window the session holds: imported files or the last history fetch. */
interface HeldWindow {
  t0: number | null | undefined
  t1: number | null | undefined
}

/** The window's bounds when it has finite, ordered ones. */
function bounds(window: HeldWindow | null): [number, number] | null {
  if (window === null) {
    return null
  }
  const { t0, t1 } = window
  if (
    t0 === null ||
    t0 === undefined ||
    t1 === null ||
    t1 === undefined ||
    !Number.isFinite(t0) ||
    !Number.isFinite(t1) ||
    t1 <= t0
  ) {
    return null
  }
  return [t0, t1]
}

/**
 * The start and span (whole seconds) the history query follows until the
 * user changes them, or undefined for each when nothing is held.
 *
 * Imported files come first: a fetch then fills their gaps, so the query
 * covers their whole span, rounded outward to whole seconds. Without files
 * it follows the last history fetch: its start, and its span only when it
 * is one of the listed spans (a fetch up to now ends early).
 */
export function historyQueryBase(
  files: HeldWindow | null,
  history: HeldWindow | null
): { start: number | undefined; span: number | undefined } {
  const held = bounds(files)
  if (held !== null) {
    const start = Math.floor(held[0])
    return { start, span: Math.max(1, Math.ceil(held[1]) - start) }
  }
  const t0 = history?.t0
  const start =
    t0 !== null && t0 !== undefined && Number.isFinite(t0)
      ? Math.floor(t0)
      : undefined
  const fetched = bounds(history)
  const diff = fetched === null ? NaN : Math.round(fetched[1] - fetched[0])
  return {
    start,
    span: HISTORY_SPANS.some((s) => s.secs === diff) ? diff : undefined,
  }
}
