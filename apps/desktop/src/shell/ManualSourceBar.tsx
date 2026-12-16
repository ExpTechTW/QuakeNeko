import {
  FilePlus2Icon,
  FileUpIcon,
  FolderOpenIcon,
  HistoryIcon,
} from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { Tabs, TabsList, TabsPanel, TabsTab } from "@/components/ui/tabs.tsx"
import { reportToEngine } from "@/engine/report.ts"
import { fill } from "@/i18n/index.ts"
import { useEngine, useLocale, useSessionSelector } from "@/state/provider.tsx"
import {
  reviewDesk,
  useDesk,
  useReviewRequest,
  type DeskSource,
} from "@/state/review.ts"
import { HistoryQueryBar } from "./HistoryQueryBar.tsx"

/**
 * The review desk's 資料 tab: 歷史 (the history query, FDSN / WaveServer)
 * or 檔案 (MiniSEED / SAC / TXT import), one above the other. The source
 * changes only when the user picks it (or the window opens on one): loading
 * a file does not switch to 檔案. A hand-off (src/state/review.ts) shows
 * 歷史, which loads its data scope. The source, the opening range and the
 * hand-off are the desk's, so they outlive this tab.
 */
export function ManualSourceBar() {
  const { t } = useLocale()
  const engine = useEngine()
  const source = useDesk(engine, (state) => state.source)
  const range = useDesk(engine, (state) => state.range)
  const { request: review, done: reviewed } = useReviewRequest(engine)

  return (
    <Tabs
      value={source}
      onValueChange={(tab: DeskSource) => reviewDesk(engine).setSource(tab)}
      className="flex min-h-0 flex-1 flex-col"
    >
      <div className="shrink-0 border-b px-1.5 py-1.5">
        <TabsList className="grid grid-cols-2 rounded-[3px] border bg-raised/60 p-px">
          <TabsTab
            look="pill"
            value="history"
            data-ui="control"
            data-manual-source="history"
            className="justify-center"
          >
            <HistoryIcon className="size-3" />
            <span>{t("mode.history")}</span>
          </TabsTab>
          <TabsTab
            look="pill"
            value="file"
            data-ui="control"
            data-manual-source="file"
            className="justify-center"
          >
            <FolderOpenIcon className="size-3" />
            <span>{t("mode.file")}</span>
          </TabsTab>
        </TabsList>
      </div>
      {/* Its first control is the next Tab stop: the panel itself is none. */}
      <TabsPanel
        value={source}
        tabIndex={-1}
        data-manual-source-panel
        data-scroll
        className="min-h-0 flex-1 overflow-y-auto p-2"
      >
        {source === "history" ? (
          <HistoryQueryBar
            initialT0={range?.t0 ?? null}
            initialT1={range?.t1 ?? null}
            review={review}
            onReviewed={reviewed}
          />
        ) : (
          <FileSource />
        )}
      </TabsPanel>
    </Tabs>
  )
}

/** 檔案: 匯入波形; once loaded, 加入檔案, 取代波形 and what is loaded. */
function FileSource() {
  const { t } = useLocale()
  const engine = useEngine()
  const mseed = useSessionSelector((state) => state.mseed)
  const pick = (append: boolean) => {
    void engine.pickMseedFiles(append).catch((error: unknown) => {
      reportToEngine("error", `pickMseedFiles: ${String(error)}`)
    })
  }

  if (!mseed) {
    return (
      <div className="flex flex-col gap-2">
        <Button
          data-ui="control"
          data-import-mseed
          size="sm"
          variant="default"
          className="h-[calc(var(--control-h)+4px)] w-full gap-1.5 text-ui"
          title={t("file.import_tip")}
          onClick={() => pick(false)}
        >
          <FileUpIcon className="size-3.5" />
          {t("file.import")}
        </Button>
        <p className="text-ui-sm leading-snug text-muted-foreground">
          {t("file.empty_hint")}
        </p>
      </div>
    )
  }
  return (
    <div className="flex flex-col gap-1.5">
      <Button
        data-ui="control"
        data-append-mseed
        size="xs"
        variant="outline"
        className="h-[calc(var(--control-h)+4px)] w-full gap-1.5"
        title={t("file.append_tip")}
        onClick={() => pick(true)}
      >
        <FilePlus2Icon className="size-3" />
        {t("file.append")}
      </Button>
      <Button
        data-ui="control"
        data-import-mseed
        size="xs"
        variant="ghost"
        className="h-[calc(var(--control-h)+4px)] w-full gap-1.5 text-muted-foreground hover:text-foreground"
        title={t("file.replace_tip")}
        onClick={() => pick(false)}
      >
        <FileUpIcon className="size-3" />
        {t("file.replace")}
      </Button>
      <span
        data-ui="label"
        data-mseed-summary
        className="min-w-0 truncate font-mono text-ui-sm text-muted-foreground"
        title={mseed.files.join(", ")}
      >
        {fill(t("file.loaded_summary"), {
          files: String(mseed.files.length),
          channels: String(mseed.channels.length),
        })}
      </span>
    </div>
  )
}
