import { useEffect, useMemo, useRef, useState } from "react"
import { ContextMenu } from "@base-ui/react/context-menu"
import { ChevronDownIcon, ChevronRightIcon } from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { Input } from "@/components/ui/input.tsx"
import type { Station } from "@/engine/client.ts"
import { replaceRows } from "@/event/load.ts"
import { fill } from "@/i18n/index.ts"
import {
  useActions,
  useLocale,
  useSessionSelector,
  useWorkspace,
  useWorkspaceStore,
} from "@/state/provider.tsx"
import { cn } from "cn"
import {
  allChannelsOf,
  allChannelsShown,
  allVerticalsOf,
  channelsOf,
  filterStations,
  instrumentsOf,
  networksOf,
  stationId,
  verticalsOf,
} from "./channels.ts"
import { MENU_POPUP, MENU_POSITIONER } from "./menu.ts"
import { StationMenuItems } from "./StationMenu.tsx"

/**
 * Network → station → instrument tree. A component chip toggles that channel
 * as a wave row; a station double-click adds its vertical.
 */
export function ChannelsTab() {
  const { t } = useLocale()
  const actions = useActions()
  const store = useWorkspaceStore()
  const stations = useSessionSelector((state) => state.stations)
  const rows = useWorkspace((state) => state.rows)
  const [query, setQuery] = useState("")
  const allChannels = useMemo(() => allChannelsOf(stations), [stations])
  const allVerticals = useMemo(() => allVerticalsOf(stations), [stations])
  const allShown = useMemo(
    () => allChannelsShown(rows, stations),
    [rows, stations]
  )
  const canToggleAll =
    allChannels.length > 0 &&
    (!allShown || allVerticals.length < allChannels.length)
  const [expanded, setExpanded] = useState<Set<string>>(() => new Set())
  const [closedNets, setClosedNets] = useState<Set<string>>(() => new Set())
  const [menuStation, setMenuStation] = useState<Station | null>(null)
  const shown = useMemo(() => new Set(rows.map((row) => row.nslc)), [rows])
  const matches = useMemo(
    () => filterStations(stations, query),
    [stations, query]
  )
  const searching = query.trim() !== ""
  const withRows = useMemo(
    () =>
      new Set(
        stations
          .filter((station) =>
            channelsOf(station).some((nslc) => shown.has(nslc))
          )
          .map(stationId)
      ),
    [stations, shown]
  )
  // The stations that have wave rows when the list first arrives start open.
  // After that only the user opens or closes a station (DESIGN.md principle
  // 5): turning off its last chip keeps it open, so the chip does not vanish
  // from under the pointer, and adding a row does not unfold it either.
  const seeded = useRef(false)
  useEffect(() => {
    if (seeded.current || stations.length === 0) {
      return
    }
    seeded.current = true
    setExpanded(new Set(withRows))
  }, [stations.length, withRows])
  const open = expanded
  const byId = useMemo(
    () => new Map(stations.map((station) => [stationId(station), station])),
    [stations]
  )

  function toggleStation(id: string) {
    const next = new Set(open)
    if (next.has(id)) {
      next.delete(id)
    } else {
      next.add(id)
    }
    setExpanded(next)
  }

  function toggleNet(net: string) {
    setClosedNets((current) => {
      const next = new Set(current)
      if (next.has(net)) {
        next.delete(net)
      } else {
        next.add(net)
      }
      return next
    })
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 items-center gap-1 p-1.5">
        <Input
          data-ui="control"
          data-channel-search
          value={query}
          placeholder={t("sources.search_hint")}
          onChange={(change) => setQuery(change.target.value)}
        />
        <Button
          data-ui="control"
          data-channels-toggle-all
          size="xs"
          variant={allShown ? "secondary" : "outline"}
          aria-pressed={allShown}
          disabled={!canToggleAll}
          title={
            allChannels.length === 0
              ? t("wave.all_channels_empty")
              : allShown
                ? t("wave.all_channels_off_tip")
                : t("wave.all_channels_on_tip")
          }
          onClick={() => {
            if (allChannels.length === 0) {
              return
            }
            const target =
              allShown &&
              allVerticals.length > 0 &&
              allVerticals.length < allChannels.length
                ? allVerticals
                : allChannels
            store.update((state) => replaceRows(state, target))
          }}
        >
          {allShown ? t("wave.all_channels_only_z") : t("wave.all_channels")}
        </Button>
      </div>
      <ContextMenu.Root>
        <ContextMenu.Trigger
          data-scroll
          className="min-h-0 flex-1 overflow-y-auto"
          onContextMenu={(event) => {
            const target =
              event.target instanceof Element
                ? event.target.closest<HTMLElement>("[data-station]")
                : null
            const station = target
              ? byId.get(target.dataset.station ?? "")
              : undefined
            if (!station) {
              event.preventDefault()
              event.preventBaseUIHandler()
              return
            }
            setMenuStation(station)
          }}
        >
          {matches.length === 0 ? (
            <p className="flex h-full items-center justify-center px-3 text-center text-muted-foreground">
              {searching ? t("sources.no_match") : t("sources.no_stations")}
            </p>
          ) : (
            networksOf(matches).map((group) => {
              const netOpen = searching || !closedNets.has(group.net)
              return (
                <div key={group.net} data-network={group.net}>
                  <button
                    type="button"
                    data-ui="control"
                    className="flex h-6 w-full items-center gap-1 px-1.5 text-left hover:bg-raised"
                    onClick={() => toggleNet(group.net)}
                  >
                    {netOpen ? (
                      <ChevronDownIcon className="size-3 text-muted-foreground" />
                    ) : (
                      <ChevronRightIcon className="size-3 text-muted-foreground" />
                    )}
                    <span className="font-mono font-medium">{group.net}</span>
                    <span className="text-muted-foreground">
                      {fill(t("channels.station_count"), {
                        n: String(group.stations.length),
                      })}
                    </span>
                  </button>
                  {netOpen
                    ? group.stations.map((station) => (
                        <StationNode
                          key={stationId(station)}
                          station={station}
                          open={searching || open.has(stationId(station))}
                          shown={shown}
                          onToggle={() => toggleStation(stationId(station))}
                          onAddVertical={() =>
                            actions.addRows(verticalsOf(station))
                          }
                          onChip={(nslc) => actions.toggleRows([nslc])}
                          addLabel={t("sources.add_channel")}
                          removeLabel={t("sources.remove_channel")}
                        />
                      ))
                    : null}
                </div>
              )
            })
          )}
        </ContextMenu.Trigger>
        <ContextMenu.Portal>
          <ContextMenu.Positioner className={MENU_POSITIONER}>
            <ContextMenu.Popup data-station-menu className={MENU_POPUP}>
              {menuStation ? <StationMenuItems station={menuStation} /> : null}
            </ContextMenu.Popup>
          </ContextMenu.Positioner>
        </ContextMenu.Portal>
      </ContextMenu.Root>
    </div>
  )
}

function StationNode({
  station,
  open,
  shown,
  onToggle,
  onAddVertical,
  onChip,
  addLabel,
  removeLabel,
}: {
  station: Station
  open: boolean
  shown: Set<string>
  onToggle: () => void
  onAddVertical: () => void
  onChip: (nslc: string) => void
  addLabel: string
  removeLabel: string
}) {
  const id = stationId(station)
  const instruments = instrumentsOf(station)
  const inWaves = instruments.some((instrument) =>
    instrument.components.some((item) => shown.has(item.nslc))
  )
  return (
    <div data-station={id}>
      <div
        data-station-row
        className="flex h-6 min-w-0 cursor-default items-center gap-1 pr-2 pl-4 select-none hover:bg-raised"
        onClick={onToggle}
        onDoubleClick={(event) => {
          event.preventDefault()
          onAddVertical()
        }}
      >
        {open ? (
          <ChevronDownIcon className="size-3 shrink-0 text-muted-foreground" />
        ) : (
          <ChevronRightIcon className="size-3 shrink-0 text-muted-foreground" />
        )}
        <span className="shrink-0 font-mono">{station.id.sta}</span>
        <span className="min-w-0 flex-1 truncate text-muted-foreground">
          {station.name}
        </span>
        {inWaves ? (
          <span
            data-in-waves
            className="size-1.5 shrink-0 rounded-full bg-accent"
          />
        ) : null}
      </div>
      {open
        ? instruments.map((instrument) => (
            <div
              key={`${instrument.loc}.${instrument.band}`}
              data-instrument={`${id}.${instrument.loc}.${instrument.band}`}
              className="flex h-6 min-w-0 items-center gap-1.5 pr-2 pl-9"
            >
              <span className="w-12 shrink-0 font-mono text-muted-foreground">
                {instrument.label}
              </span>
              <span className="flex min-w-0 flex-wrap items-center gap-1">
                {instrument.components.map((item) => {
                  const on = shown.has(item.nslc)
                  return (
                    <button
                      key={item.nslc}
                      type="button"
                      data-ui="control"
                      data-channel={item.nslc}
                      title={item.nslc}
                      aria-pressed={on}
                      aria-label={`${on ? removeLabel : addLabel} ${item.nslc}`}
                      className={cn(
                        "inline-flex h-[18px] min-w-[18px] items-center justify-center rounded-[2px] px-1 font-mono text-[11px] leading-none transition-colors duration-[120ms]",
                        on
                          ? "bg-accent text-accent-foreground"
                          : "border border-border text-muted-foreground hover:bg-raised hover:text-foreground"
                      )}
                      onClick={() => onChip(item.nslc)}
                    >
                      {item.code}
                    </button>
                  )
                })}
              </span>
            </div>
          ))
        : null}
    </div>
  )
}
