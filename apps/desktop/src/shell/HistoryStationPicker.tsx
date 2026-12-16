import { Popover } from "@base-ui/react/popover"
import {
  ChevronDownIcon,
  ListIcon,
  MapIcon,
  RadioIcon,
  RefreshCwIcon,
} from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { FOCUS_RING } from "@/components/ui/focus-ring.ts"
import { Segmented, SegmentedItem } from "@/components/ui/segmented.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type {
  GlobalStationEntry,
  HistorySourceCatalog,
  Station,
} from "@/engine/client.ts"
import { stationId } from "@/engine/nslc.ts"
import type { HistorySourceOption } from "@/engine/sources.ts"
import { fill } from "@/i18n/index.ts"
import { useLocale } from "@/state/provider.tsx"
import { cn } from "cn"
import { HistoryStationMap } from "./HistoryStationMap.tsx"
import { historyStationKey } from "./historyTargets.ts"
import { MENU_POSITIONER } from "./menu.ts"

/**
 * Step 2 of the History query bar: the station picker popover (Map or List)
 * over the stations probed for `[t0, t1]`. `HistoryQueryBar` owns the state.
 */
export function HistoryStationPicker({
  pickerOpen,
  setPickerOpen,
  pickerMode,
  switchPickerMode,
  listProbing,
  search,
  setSearch,
  searchJumpTargets,
  historySources,
  availableCatalogs,
  queryTimeRange,
  selectedKeys,
  probeRefreshToken,
  selectedStationCount,
  selectedSourceCount,
  onRefresh,
  selectAllAvailable,
  clearAllStations,
  toggleStation,
  batchSelectKeys,
  toggleSourceAll,
  mergeProbedResults,
}: {
  pickerOpen: boolean
  setPickerOpen: (open: boolean) => void
  pickerMode: "map" | "list"
  switchPickerMode: (next: "list" | "map") => void
  listProbing: boolean
  search: string
  setSearch: (search: string) => void
  searchJumpTargets: readonly GlobalStationEntry[]
  historySources: readonly HistorySourceOption[]
  availableCatalogs: ReadonlyMap<string, HistorySourceCatalog>
  queryTimeRange: { t0: number; t1: number } | null
  selectedKeys: ReadonlySet<string>
  probeRefreshToken: number
  selectedStationCount: number
  selectedSourceCount: number
  /** Drops the probed stations and probes the window again. */
  onRefresh: () => void
  selectAllAvailable: () => void
  clearAllStations: () => void
  toggleStation: (key: string) => void
  batchSelectKeys: (keys: string[]) => void
  toggleSourceAll: (sourceId: string, stations: Station[]) => void
  mergeProbedResults: (results: HistorySourceCatalog[]) => void
}) {
  const { t } = useLocale()
  const query = search.trim().toLowerCase()

  return (
    <Popover.Root
      open={pickerOpen}
      onOpenChange={(open) => {
        setPickerOpen(open)
      }}
    >
      <Popover.Trigger
        data-ui="control"
        data-history-stations-trigger
        className={cn(
          "flex h-[calc(var(--control-h)+4px)] w-full min-w-0 cursor-pointer items-center gap-1.5 rounded-[3px] border bg-panel px-2 text-ui transition-colors outline-none hover:bg-raised",
          FOCUS_RING,
          selectedStationCount > 0
            ? "border-input text-foreground"
            : "border-accent/60 text-accent"
        )}
      >
        {listProbing ? (
          <Spinner className="size-3 text-muted-foreground" />
        ) : (
          <RadioIcon className="size-3 text-muted-foreground" />
        )}
        <span className="min-w-0 flex-1 truncate text-left font-mono text-ui-sm">
          {selectedStationCount > 0
            ? fill(t("history.stations_btn"), {
                n: String(selectedStationCount),
              })
            : t("history.stations_none")}
        </span>
        <ChevronDownIcon className="size-3 shrink-0 text-muted-foreground" />
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Positioner
          className={MENU_POSITIONER}
          side="right"
          align="start"
          sideOffset={12}
        >
          <Popover.Popup
            data-history-stations-popover
            data-picker-mode={pickerMode}
            className={cn(
              "flex max-h-[82vh] flex-col rounded-[4px] border bg-panel p-2.5 text-foreground shadow-lg transition-[width] duration-150 outline-none",
              pickerMode === "map" ? "w-[min(44rem,92vw)]" : "w-[26rem]"
            )}
          >
            <div className="flex items-center gap-1.5">
              <Segmented<"map" | "list">
                aria-label={t("history.picker_mode")}
                value={pickerMode}
                className="inline-flex h-[calc(var(--control-h)+6px)] shrink-0 items-center rounded-[3px] border border-input bg-background p-0.5"
              >
                <SegmentedItem
                  value="map"
                  plain
                  data-ui="control"
                  data-history-picker-mode="map"
                  onClick={() => switchPickerMode("map")}
                  className={(pressed) =>
                    cn(
                      "inline-flex h-full cursor-pointer items-center gap-1 rounded-[2px] px-2 text-ui-sm transition-colors",
                      pressed
                        ? "bg-accent/20 font-medium text-accent shadow-xs"
                        : "text-muted-foreground hover:text-foreground"
                    )
                  }
                >
                  <MapIcon className="size-3" />
                  <span>{t("history.picker_map")}</span>
                </SegmentedItem>
                <SegmentedItem
                  value="list"
                  plain
                  data-ui="control"
                  data-history-picker-mode="list"
                  onClick={() => switchPickerMode("list")}
                  className={(pressed) =>
                    cn(
                      "inline-flex h-full cursor-pointer items-center gap-1 rounded-[2px] px-2 text-ui-sm transition-colors",
                      pressed
                        ? "bg-raised font-medium text-foreground shadow-xs"
                        : "text-muted-foreground hover:text-foreground"
                    )
                  }
                >
                  <ListIcon className="size-3" />
                  <span>{t("history.picker_list")}</span>
                </SegmentedItem>
              </Segmented>
              <input
                type="text"
                data-ui="control"
                data-history-stations-search
                value={search}
                placeholder={t("history.stations_search")}
                onChange={(ev) => setSearch(ev.target.value)}
                className={cn(
                  "h-[calc(var(--control-h)+6px)] min-w-0 flex-1 rounded-[3px] border border-input bg-background px-2 text-ui-sm text-foreground outline-none",
                  FOCUS_RING
                )}
              />
              <Button
                data-ui="control"
                size="icon-xs"
                variant="outline"
                disabled={listProbing}
                title={t("history.stations_refresh")}
                onClick={onRefresh}
              >
                {listProbing ? (
                  <Spinner className="size-3" />
                ) : (
                  <RefreshCwIcon className="size-3" />
                )}
              </Button>
              {pickerMode === "list" ? (
                <Button
                  data-ui="control"
                  size="xs"
                  variant="ghost"
                  className="h-[calc(var(--control-h)+6px)] px-1.5 text-ui-sm"
                  onClick={selectAllAvailable}
                >
                  {t("history.stations_select_all")}
                </Button>
              ) : null}
              <Button
                data-ui="control"
                size="xs"
                variant="ghost"
                className="h-[calc(var(--control-h)+6px)] px-1.5 text-ui-sm text-muted-foreground"
                onClick={clearAllStations}
              >
                {t("history.stations_clear")}
              </Button>
            </div>

            {pickerMode === "map" ? (
              <HistoryStationMap
                historySources={historySources}
                availableCatalogs={availableCatalogs}
                timeRange={queryTimeRange}
                selectedKeys={selectedKeys}
                search={search}
                searchJumpTargets={searchJumpTargets}
                probeRefreshToken={probeRefreshToken}
                onToggleStation={toggleStation}
                onBatchSelect={batchSelectKeys}
                onProbedRegion={mergeProbedResults}
              />
            ) : (
              <div className="mt-2 flex min-h-0 flex-1 flex-col gap-2.5 overflow-y-auto pr-0.5">
                {listProbing && availableCatalogs.size === 0 ? (
                  <div className="flex items-center gap-1.5 px-1 py-2 text-ui-sm text-muted-foreground">
                    <Spinner className="size-3" />
                    <span>{t("history.map_scanning")}</span>
                  </div>
                ) : (
                  historySources.map((src) => {
                    const cat = availableCatalogs.get(src.id)
                    const allStations = cat?.stations ?? []
                    const filtered =
                      query === ""
                        ? allStations
                        : allStations.filter((st) => {
                            const hay =
                              `${src.name} ${st.id.net}.${st.id.sta} ${st.name} ${st.channels.map((c) => c.cha).join(" ")}`.toLowerCase()
                            return hay.includes(query)
                          })
                    const chosenInSource = allStations.filter((st) =>
                      selectedKeys.has(historyStationKey(src.id, st))
                    ).length
                    const allInSourceChosen =
                      allStations.length > 0 &&
                      chosenInSource === allStations.length

                    return (
                      <div
                        key={src.id}
                        data-history-source-group={src.id}
                        className="flex flex-col gap-1"
                      >
                        <div className="flex items-center justify-between gap-2 border-b border-border/60 pb-1">
                          <div className="flex min-w-0 items-center gap-1.5">
                            <span className="truncate text-ui-sm font-medium text-foreground">
                              {src.name}
                            </span>
                            <span className="shrink-0 font-mono text-micro text-muted-foreground">
                              {chosenInSource}/{allStations.length}
                            </span>
                          </div>
                          {allStations.length > 0 ? (
                            <button
                              type="button"
                              tabIndex={0}
                              data-ui="control"
                              className="shrink-0 cursor-pointer text-micro text-accent hover:underline"
                              onClick={() =>
                                toggleSourceAll(src.id, allStations)
                              }
                            >
                              {allInSourceChosen
                                ? t("history.stations_clear")
                                : t("history.stations_select_all")}
                            </button>
                          ) : null}
                        </div>

                        {filtered.length === 0 ? (
                          <p className="px-1 text-micro text-muted-foreground">
                            {t("history.stations_empty")}
                          </p>
                        ) : (
                          <div className="grid grid-cols-2 gap-1">
                            {filtered.map((st) => {
                              const key = historyStationKey(src.id, st)
                              const checked = selectedKeys.has(key)
                              return (
                                <label
                                  key={key}
                                  data-history-station-item={key}
                                  className={cn(
                                    "flex cursor-pointer items-center gap-1.5 rounded-[3px] border px-1.5 py-1 text-ui-sm transition-colors",
                                    checked
                                      ? "border-accent/50 bg-accent/10 text-foreground"
                                      : "border-border/50 bg-raised/30 text-muted-foreground hover:bg-raised/60 hover:text-foreground"
                                  )}
                                >
                                  <input
                                    type="checkbox"
                                    data-ui="control"
                                    checked={checked}
                                    onChange={() => toggleStation(key)}
                                    className="size-3 shrink-0 accent-[var(--accent)]"
                                  />
                                  <span className="min-w-0 flex-1 truncate">
                                    <span className="font-mono font-medium text-foreground">
                                      {stationId(st)}
                                    </span>
                                    {st.name ? (
                                      <span className="ml-1 text-micro text-muted-foreground">
                                        {st.name}
                                      </span>
                                    ) : null}
                                  </span>
                                  <span className="shrink-0 font-mono text-micro text-muted-foreground">
                                    {st.channels.length}
                                  </span>
                                </label>
                              )
                            })}
                          </div>
                        )}
                      </div>
                    )
                  })
                )}
              </div>
            )}

            <div className="mt-2 flex items-center justify-between gap-2 border-t pt-2">
              <span className="text-micro text-muted-foreground">
                {fill(t("history.stations_selected_summary"), {
                  stations: String(selectedStationCount),
                  sources: String(selectedSourceCount),
                })}
              </span>
              <Button
                data-ui="control"
                size="xs"
                variant="default"
                onClick={() => setPickerOpen(false)}
              >
                {t("action.close")}
              </Button>
            </div>
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  )
}
