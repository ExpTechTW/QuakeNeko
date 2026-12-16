import { useState } from "react"
import {
  FilePlus2Icon,
  FileUpIcon,
  FolderOpenIcon,
  HistoryIcon,
} from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { Tabs, TabsList, TabsPanel, TabsTab } from "@/components/ui/tabs.tsx"
import type { ReviewRef } from "@/engine/client.ts"
import { reportToEngine } from "@/engine/report.ts"
import { fill } from "@/i18n/index.ts"
import { useEngine, useLocale, useSessionSelector } from "@/state/provider.tsx"
import { parseReviewRef, useReviewRequest } from "@/state/review.ts"
import { HistoryQueryBar } from "./HistoryQueryBar.tsx"

interface InjectedWindowParams {
  mode?: string | null
  tab?: string | null
  t0?: number | null
  t1?: number | null
  /** The event to review (`open_manual_window{event}`, src/state/review.ts). */
  event?: unknown
}

function readInitialManualParams(): {
  tab: "history" | "file"
  t0: number | null
  t1: number | null
  event: ReviewRef | null
} {
  if (typeof window === "undefined") {
    return { tab: "history", t0: null, t1: null, event: null }
  }
  const injected = (
    window as Window & { __QN_WINDOW_PARAMS__?: InjectedWindowParams }
  ).__QN_WINDOW_PARAMS__
  const params = new URLSearchParams(window.location.search)
  const modeParam = injected?.mode ?? params.get("mode")
  const tabParam = injected?.tab ?? params.get("tab")
  const tab: "history" | "file" =
    tabParam === "file" || modeParam === "file" ? "file" : "history"
  const rawT0 =
    typeof injected?.t0 === "number" ? injected.t0 : Number(params.get("t0"))
  const rawT1 =
    typeof injected?.t1 === "number" ? injected.t1 : Number(params.get("t1"))
  const validRange =
    Number.isFinite(rawT0) && Number.isFinite(rawT1) && rawT1 > rawT0
  const event = parseReviewRef(injected?.event ?? null)
  return {
    // An event is reviewed on the history source.
    tab: event ? "history" : tab,
    t0: validRange ? rawT0 : null,
    t1: validRange ? rawT1 : null,
    event,
  }
}

/**
 * Unified Manual mode top bar: toggle between 歷史查詢 (FDSN/WaveServer) and
 * 匯入檔案 (MiniSEED/SAC/TXT). The tab changes only when the user picks it
 * (or the window opens on one): loading a file does not switch to 檔案.
 * An event to review (the review desk's hand-off, src/state/review.ts)
 * shows 歷史查詢, which loads its data scope.
 */
export function ManualSourceBar() {
  const { t } = useLocale()
  const engine = useEngine()
  const mseed = useSessionSelector((state) => state.mseed)
  const [initial] = useState(readInitialManualParams)
  const [sourceTab, setSourceTab] = useState<"history" | "file">(initial.tab)
  const { request: review, done: reviewed } = useReviewRequest(
    engine,
    initial.event
  )
  // A new request shows the history query that loads it.
  const [shownSeq, setShownSeq] = useState(review?.seq ?? 0)
  if (review !== null && review.seq !== shownSeq) {
    setShownSeq(review.seq)
    setSourceTab("history")
  }

  return (
    <Tabs
      value={sourceTab}
      onValueChange={(tab: "history" | "file") => setSourceTab(tab)}
      className="flex min-w-0 items-center gap-2"
    >
      <TabsList className="flex shrink-0 items-center rounded-[3px] border bg-raised/60 p-px">
        <TabsTab
          look="pill"
          value="history"
          data-ui="control"
          data-manual-source="history"
        >
          <HistoryIcon className="size-3" />
          <span>{t("mode.history")}</span>
        </TabsTab>
        <TabsTab
          look="pill"
          value="file"
          data-ui="control"
          data-manual-source="file"
        >
          <FolderOpenIcon className="size-3" />
          <span>{t("mode.file")}</span>
        </TabsTab>
      </TabsList>
      {/* Its first control is the next Tab stop: the panel itself is none. */}
      <TabsPanel
        value={sourceTab}
        tabIndex={-1}
        className="flex min-w-0 items-center gap-1.5"
      >
        {sourceTab === "history" ? (
          <HistoryQueryBar
            initialT0={initial.t0}
            initialT1={initial.t1}
            review={review}
            onReviewed={reviewed}
          />
        ) : mseed ? (
          <>
            <Button
              data-ui="control"
              data-append-mseed
              size="xs"
              variant="outline"
              className="shrink-0 gap-1"
              title={t("file.append_tip")}
              onClick={() => {
                void engine.pickMseedFiles(true).catch((error: unknown) => {
                  reportToEngine("error", `pickMseedFiles: ${String(error)}`)
                })
              }}
            >
              <FilePlus2Icon className="size-3" />
              {t("file.append")}
            </Button>
            <Button
              data-ui="control"
              data-import-mseed
              size="xs"
              variant="ghost"
              className="shrink-0 gap-1 text-muted-foreground hover:text-foreground"
              title={t("file.replace_tip")}
              onClick={() => {
                void engine.pickMseedFiles(false).catch((error: unknown) => {
                  reportToEngine("error", `pickMseedFiles: ${String(error)}`)
                })
              }}
            >
              <FileUpIcon className="size-3" />
              {t("file.replace")}
            </Button>
            <span
              data-ui="label"
              data-mseed-summary
              className="min-w-0 truncate font-mono text-[11px] text-muted-foreground"
              title={mseed.files.join(", ")}
            >
              {fill(t("file.loaded_summary"), {
                files: String(mseed.files.length),
                channels: String(mseed.channels.length),
              })}
            </span>
          </>
        ) : (
          <Button
            data-ui="control"
            data-import-mseed
            size="xs"
            variant="default"
            className="shrink-0 gap-1"
            title={t("file.import_tip")}
            onClick={() => {
              void engine.pickMseedFiles(false).catch(() => undefined)
            }}
          >
            <FileUpIcon className="size-3" />
            {t("file.import")}
          </Button>
        )}
      </TabsPanel>
    </Tabs>
  )
}
