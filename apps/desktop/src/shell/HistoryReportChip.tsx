import { Popover } from "@base-ui/react/popover"

import { FOCUS_RING } from "@/components/ui/focus-ring.ts"
import type { HistoryReportView } from "@/engine/client.ts"
import {
  historyReportRows,
  historyReportSummary,
  historyReportTitle,
} from "@/shell/historyReport.ts"
import { useLocale } from "@/state/provider.tsx"
import { cn } from "cn"
import { MENU_POSITIONER } from "./menu.ts"

/**
 * `· 15 站無資料` / `· 12 站改由其他來源取得` after the history summary. Opens
 * a list of station → source → reason for every station its chosen source
 * left empty. Hidden when every station loaded from its own source.
 */
export function HistoryReportChip({
  report,
}: {
  report: HistoryReportView | null
}) {
  const { t } = useLocale()
  const summary = historyReportSummary(report, t)
  if (!report || !summary) {
    return null
  }
  const rows = historyReportRows(report, t)
  return (
    <Popover.Root>
      <Popover.Trigger
        data-ui="control"
        data-history-report
        title={t("history.report_tip")}
        className={cn(
          "inline-flex h-(--control-h) min-w-0 shrink cursor-pointer items-center gap-1 truncate rounded-[3px] px-1 font-mono text-ui-sm outline-none hover:bg-raised",
          FOCUS_RING
        )}
      >
        {summary.missing ? (
          <span data-history-report-missing className="truncate text-danger">
            · {summary.missing}
          </span>
        ) : null}
        {summary.fallback ? (
          <span
            data-history-report-fallback
            className="truncate text-muted-foreground"
          >
            · {summary.fallback}
          </span>
        ) : null}
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Positioner
          className={MENU_POSITIONER}
          align="start"
          sideOffset={4}
        >
          <Popover.Popup
            data-overlay="popover"
            data-history-report-popover
            className="flex max-h-[70vh] w-[28rem] flex-col rounded-[4px] border bg-panel p-2.5 text-ui text-foreground shadow-lg outline-none"
          >
            <div className="mb-1.5 text-ui-sm font-medium">
              {historyReportTitle(report, t)}
            </div>
            <ul className="min-h-0 overflow-y-auto">
              {rows.map((row) => (
                <li
                  key={row.station}
                  data-history-report-row={row.station}
                  className="border-t py-1 first:border-t-0"
                >
                  <div className="flex items-baseline gap-2">
                    <span className="w-[5.5rem] shrink-0 font-mono">
                      {row.station}
                    </span>
                    <span
                      className={cn(
                        "min-w-0 truncate",
                        row.missing ? "text-danger" : "text-foreground"
                      )}
                    >
                      {row.verdict}
                    </span>
                  </div>
                  {row.attempts.map((attempt, i) => (
                    <div
                      key={`${attempt.source}-${i}`}
                      className="flex items-baseline gap-2 pl-[6rem] text-ui-sm text-muted-foreground"
                      title={attempt.detail || undefined}
                    >
                      <span className="max-w-[50%] shrink-0 truncate">
                        {attempt.source}
                      </span>
                      <span className="shrink-0">·</span>
                      <span className="shrink-0 font-mono">
                        {attempt.reason}
                      </span>
                      {attempt.detail ? (
                        <span className="min-w-0 truncate text-muted-foreground">
                          {attempt.detail}
                        </span>
                      ) : null}
                    </div>
                  ))}
                </li>
              ))}
            </ul>
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  )
}
