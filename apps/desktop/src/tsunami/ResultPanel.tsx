import { ChevronDownIcon, ChevronUpIcon } from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { Tabs, TabsList, TabsPanel, TabsTab } from "@/components/ui/tabs.tsx"
import type { TsunamiOutcome, TsunamiSetup } from "@/engine/tsunami.ts"
import type { ThemeName } from "@/lib/tokens.ts"
import { cn } from "cn"
import { Diagnostics } from "./Diagnostics.tsx"
import { GaugeCharts } from "./GaugeCharts.tsx"
import { ParameterList } from "./ParameterList.tsx"
import { PANELS, type Panel } from "./tabs.ts"
import { floodsLand, type TextContext } from "./text.ts"
import { ZonesTable } from "./ZonesTable.tsx"

/**
 * The tables under the map. Before there is a result it holds the parameters
 * only: what the run will be made with.
 */
export function ResultPanel({
  outcome,
  setup,
  panel,
  open,
  text,
  theme,
  onPanel,
  onOpen,
}: {
  outcome: TsunamiOutcome | null
  setup: TsunamiSetup | null
  panel: Panel
  open: boolean
  text: TextContext
  theme: ThemeName
  onPanel: (panel: Panel) => void
  onOpen: (open: boolean) => void
}) {
  const { t } = text
  const panels: readonly Panel[] = outcome === null ? ["parameters"] : PANELS
  const shown = panels.includes(panel) ? panel : "parameters"
  const Chevron = open ? ChevronDownIcon : ChevronUpIcon
  return (
    <Tabs
      value={shown}
      onValueChange={(value: Panel) => {
        onPanel(value)
        onOpen(true)
      }}
      data-tsunami-panel={shown}
      className={cn(
        "flex shrink-0 flex-col border-t",
        open && "h-[42%] min-h-40"
      )}
    >
      <div className="flex h-(--toolbar-h) shrink-0 items-center border-b bg-panel pr-1 pl-2">
        <TabsList className="flex h-full min-w-0 flex-1 items-stretch gap-1 overflow-x-auto">
          {panels.map((id) => (
            <TabsTab
              key={id}
              look="underline"
              value={id}
              data-panel={id}
              className="shrink-0 px-2 whitespace-nowrap"
            >
              {t(`tsunami.panel_${id}`)}
            </TabsTab>
          ))}
        </TabsList>
        <Button
          size="icon"
          variant="ghost"
          data-panel-toggle
          aria-expanded={open}
          aria-label={t(open ? "tsunami.panel_fold" : "tsunami.panel_unfold")}
          title={t(open ? "tsunami.panel_fold" : "tsunami.panel_unfold")}
          onClick={() => onOpen(!open)}
        >
          <Chevron />
        </Button>
      </div>
      {open ? (
        <TabsPanel value={shown} className="min-h-0 flex-1 overflow-y-auto">
          {shown === "parameters" || outcome === null ? (
            setup === null ? (
              <p className="p-3 text-ui-sm text-muted-foreground">
                {t("tsunami.parameters_none")}
              </p>
            ) : (
              <ParameterList setup={setup} text={text} />
            )
          ) : shown === "zones" ? (
            <ZonesTable
              zones={outcome.zones}
              origin={outcome.setup.time}
              offsetSeconds={text.offsetSeconds}
              floods={floodsLand(text.catalog, outcome.setup.model)}
              theme={theme}
            />
          ) : shown === "gauges" ? (
            <GaugeCharts
              gauges={outcome.gauges}
              duration={outcome.setup.duration_s}
            />
          ) : (
            <Diagnostics outcome={outcome} />
          )}
        </TabsPanel>
      ) : null}
    </Tabs>
  )
}
