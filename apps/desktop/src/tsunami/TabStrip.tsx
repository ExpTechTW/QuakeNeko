import { CheckIcon, ClockIcon, PlusIcon, XIcon } from "lucide-react"

import { StatusIcon } from "@/components/StatusIcon.tsx"
import { Button } from "@/components/ui/button.tsx"
import { TabsList, TabsTab } from "@/components/ui/tabs.tsx"
import type { TsunamiRunView } from "@/engine/tsunami.ts"
import { progressPercent } from "@/shell/job.ts"
import { useLocale } from "@/state/provider.tsx"
import { parseNumber } from "./form.ts"
import type { Tab } from "./tabs.ts"
import { latText, lonText } from "./text.ts"

/** What a tab is called: the event's name, else its place, else "new". */
export function tabName(tab: Tab, t: (key: string) => string): string {
  const name = (tab.outcome?.setup.name ?? tab.draft.name.text).trim()
  if (name !== "") {
    return name
  }
  const lat = tab.outcome?.setup.lat ?? parseNumber(tab.draft.numbers.lat.text)
  const lon = tab.outcome?.setup.lon ?? parseNumber(tab.draft.numbers.lon.text)
  return lat === null || lon === null
    ? t("tsunami.tab_new")
    : `${latText(lat)} ${lonText(lon)}`
}

function tabMw(tab: Tab): number | null {
  return tab.outcome?.setup.mw ?? parseNumber(tab.draft.numbers.mw.text)
}

/** How far a run is, as a mark with a word for a screen reader. */
function RunMark({ run }: { run: TsunamiRunView }) {
  const { t } = useLocale()
  const label = t(`tsunami.state_${run.state}`)
  if (run.state === "running") {
    const percent =
      run.stage === "solve" ? progressPercent(run.done, run.total) : null
    return (
      <span className="font-mono text-micro text-muted-foreground">
        {percent === null ? label : `${percent}%`}
      </span>
    )
  }
  return (
    <span className="inline-flex" title={label}>
      {run.state === "queued" ? (
        <ClockIcon
          aria-hidden="true"
          className="size-3 text-muted-foreground"
        />
      ) : run.state === "done" ? (
        <CheckIcon aria-hidden="true" className="size-3 text-ok" />
      ) : (
        <StatusIcon level={run.state === "failed" ? "danger" : "none"} />
      )}
      <span className="sr-only">{label}</span>
    </span>
  )
}

/**
 * The tabs of the window. The ✕ on a tab is for the pointer; from the keyboard
 * Delete closes the tab that has the focus, since a tab holds no other button.
 */
export function TabStrip({
  tabs,
  runs,
  onAdd,
  onClose,
}: {
  tabs: readonly Tab[]
  runs: ReadonlyMap<number, TsunamiRunView>
  onAdd: () => void
  onClose: (tab: Tab) => void
}) {
  const { t } = useLocale()
  return (
    <div className="flex h-[calc(var(--toolbar-h)+2px)] shrink-0 items-stretch border-b bg-panel">
      <TabsList
        aria-label={t("tsunami.tabs")}
        className="flex min-w-0 items-stretch overflow-x-auto"
      >
        {tabs.map((tab) => {
          const run = tab.run === null ? undefined : runs.get(tab.run)
          const mw = tabMw(tab)
          const name = tabName(tab, t)
          return (
            <TabsTab
              key={tab.key}
              look="underline"
              value={tab.key}
              data-tsunami-tab={tab.key}
              data-run-state={run?.state}
              title={`${name} · ${t("tsunami.tab_close_hint")}`}
              className="max-w-64 min-w-0 shrink-0 gap-1.5 border-r border-r-border pr-1 pl-3 data-active:bg-background"
              onKeyDown={(event) => {
                if (event.key === "Delete" || event.key === "Backspace") {
                  event.preventDefault()
                  onClose(tab)
                }
              }}
            >
              {run === undefined ? null : <RunMark run={run} />}
              <span className="min-w-0 truncate">{name}</span>
              {mw === null ? null : (
                <span className="shrink-0 font-mono text-micro text-muted-foreground">
                  {`Mw ${mw.toFixed(1)}`}
                </span>
              )}
              <span
                aria-hidden="true"
                data-tab-close={tab.key}
                className="inline-flex size-4 shrink-0 items-center justify-center rounded-[2px] hover:bg-raised"
                onClick={(event) => {
                  event.stopPropagation()
                  onClose(tab)
                }}
              >
                <XIcon className="size-3" />
              </span>
            </TabsTab>
          )
        })}
      </TabsList>
      <Button
        size="icon"
        variant="ghost"
        data-tsunami-add
        aria-label={t("tsunami.tab_add")}
        title={t("tsunami.tab_add")}
        className="mx-1 self-center"
        onClick={onAdd}
      >
        <PlusIcon />
      </Button>
    </div>
  )
}
