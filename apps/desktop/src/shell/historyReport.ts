import type { HistoryAttemptView, HistoryReportView } from "@/engine/client.ts"
import { fill } from "@/i18n/index.ts"

/**
 * Text for the history fetch report: the counts after "歷史波形 · N 頻道" and
 * the popover rows (station → source → reason). Pure, so vitest covers it.
 */

/** Pieces shown after the loaded summary; `null` pieces are hidden. */
export interface HistoryReportSummary {
  /** Stations without samples from any source (shown in `--danger`). */
  missing: string | null
  /** Stations loaded from a fallback source (muted). */
  fallback: string | null
}

/** One source tried for a station that its chosen source left empty. */
export interface HistoryReportAttempt {
  source: string
  reason: string
  /** Server message or error text; empty when there is none. */
  detail: string
}

/** One popover row. */
export interface HistoryReportRow {
  /** `NET.STA`. */
  station: string
  /** `改由 <source> 取得`, or `無資料` when no source delivered. */
  verdict: string
  missing: boolean
  /** The sources that gave nothing, in the order tried. */
  attempts: HistoryReportAttempt[]
}

type T = (key: string) => string

export function historyReportSummary(
  report: HistoryReportView | null | undefined,
  t: T
): HistoryReportSummary | null {
  if (!report || (report.missing === 0 && report.via_fallback === 0)) {
    return null
  }
  return {
    missing:
      report.missing > 0
        ? fill(t("history.report_missing"), { n: String(report.missing) })
        : null,
    fallback:
      report.via_fallback > 0
        ? fill(t("history.report_fallback"), {
            n: String(report.via_fallback),
          })
        : null,
  }
}

/** The popover title: `撈取結果 · 26/41 站有資料`. */
export function historyReportTitle(report: HistoryReportView, t: T): string {
  return fill(t("history.report_title"), {
    loaded: String(report.loaded),
    requested: String(report.requested),
  })
}

/** Why one source gave a station nothing, in words. */
export function historyAttemptReason(
  attempt: Pick<HistoryAttemptView, "outcome" | "status">,
  t: T
): string {
  const status = attempt.status === null ? "" : String(attempt.status)
  switch (attempt.outcome) {
    case "ok":
      return t("history.reason_ok")
    case "no_data":
      return status
        ? fill(t("history.reason_no_data_status"), { status })
        : t("history.reason_no_data")
    case "http":
      return fill(t("history.reason_http"), { status })
    case "transport":
      return t("history.reason_transport")
    case "timeout":
      return t("history.reason_timeout")
    case "empty":
      return t("history.reason_empty")
    case "no_channels":
      return t("history.reason_no_channels")
    case "error":
      return t("history.reason_error")
  }
}

/** Popover rows: stations without data first, then those via fallback. */
export function historyReportRows(
  report: HistoryReportView,
  t: T
): HistoryReportRow[] {
  const rows = report.stations.map((st): HistoryReportRow => {
    const missing = st.loaded_from === null
    return {
      station: `${st.station.net}.${st.station.sta}`,
      verdict: missing
        ? t("history.report_none")
        : fill(t("history.report_via"), { source: st.loaded_from ?? "" }),
      missing,
      attempts: st.attempts
        .filter((a) => a.outcome !== "ok")
        .map((a) => ({
          source: a.source_name || a.source_id,
          reason: historyAttemptReason(a, t),
          detail: a.detail,
        })),
    }
  })
  return [...rows.filter((r) => r.missing), ...rows.filter((r) => !r.missing)]
}
