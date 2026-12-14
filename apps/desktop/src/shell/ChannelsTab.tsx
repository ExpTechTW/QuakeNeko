import { useEffect, useMemo, useRef, useState } from "react"
import { ContextMenu } from "@base-ui/react/context-menu"
import { ChevronDownIcon, ChevronRightIcon, GlobeIcon, PlusIcon } from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { Input } from "@/components/ui/input.tsx"
import type { Station } from "@/engine/client.ts"
import { replaceRows } from "@/event/load.ts"
import { fill } from "@/i18n/index.ts"
import {
  useActions,
  useEngine,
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
  sourcesOf,
  stationId,
  verticalsOf,
} from "./channels.ts"
import { MENU_POPUP, MENU_POSITIONER } from "./menu.ts"
import { ServerStationsModal } from "./ServerStationsModal.tsx"
import { StationMenuItems } from "./StationMenu.tsx"

/**
 * Network → station → instrument tree. A component chip toggles that channel
 * as a wave row; a station double-click adds its vertical.
 */
export function ChannelsTab() {
  const { t } = useLocale()
  const actions = useActions()
  const engine = useEngine()
  const store = useWorkspaceStore()
  const stations = useSessionSelector((state) => state.stations)
  const sources = useSessionSelector((state) => state.sources)
  const rows = useWorkspace((state) => state.rows)
  const [query, setQuery] = useState("")
  const [serverStreams, setServerStreams] = useState<string[]>([])
  const [browserOpen, setBrowserOpen] = useState(false)
  const availableStationCount = useMemo(() => {
    let max = 0
    for (const src of sources) {
      if ((src.available_stations ?? 0) > max) {
        max = src.available_stations ?? 0
      }
    }
    return max
  }, [sources])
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
  const [closedSources, setClosedSources] = useState<Set<string>>(
    () => new Set()
  )
  const [closedNets, setClosedNets] = useState<Set<string>>(() => new Set())
  const [menuStation, setMenuStation] = useState<Station | null>(null)
  const shown = useMemo(() => new Set(rows.map((row) => row.nslc)), [rows])
  const matches = useMemo(
    () => filterStations(stations, query),
    [stations, query]
  )
  const rawSourceGroups = useMemo(
    () => sourcesOf(stations, sources),
    [stations, sources]
  )
  const searching = query.trim() !== ""
  const trimmedQuery = query.trim()
  const sourceGroups = useMemo(() => {
    if (rawSourceGroups.length === 0) {
      return []
    }
    if (!searching) {
      return rawSourceGroups
    }
    const needle = trimmedQuery.toLowerCase()
    return rawSourceGroups
      .map((group) => ({
        ...group,
        stations: group.name.toLowerCase().includes(needle)
          ? group.stations
          : filterStations(group.stations, trimmedQuery),
      }))
      .filter((group) => group.stations.length > 0)
  }, [rawSourceGroups, searching, trimmedQuery])

  useEffect(() => {
    if (trimmedQuery.length < 2) {
      setServerStreams([])
      return undefined
    }
    let cancelled = false
    const timer = window.setTimeout(() => {
      void engine
        .searchAvailableStreams(trimmedQuery, 60)
        .then((list) => {
          if (!cancelled) {
            setServerStreams(list)
          }
        })
        .catch(() => {
          if (!cancelled) {
            setServerStreams([])
          }
        })
    }, 120)
    return () => {
      cancelled = true
      window.clearTimeout(timer)
    }
  }, [engine, stations.length, trimmedQuery])

  const serverGroups = useMemo(() => {
    const map = new Map<
      string,
      { key: string; net: string; sta: string; items: { nslc: string; label: string }[] }
    >()
    for (const nslc of serverStreams) {
      const [net = "", sta = "", loc = "", cha = ""] = nslc.split(".")
      const key = `${net}.${sta}`
      let group = map.get(key)
      if (!group) {
        group = { key, net, sta, items: [] }
        map.set(key, group)
      }
      group.items.push({ nslc, label: loc ? `${loc}.${cha}` : cha })
    }
    return Array.from(map.values())
  }, [serverStreams])

  function subscribeAndShow(nslcs: string[], showNslcs: string[] = nslcs) {
    if (nslcs.length === 0) {
      return
    }
    const added = new Set(nslcs)
    setServerStreams((prev) => prev.filter((item) => !added.has(item)))
    void engine
      .subscribeChannels(nslcs)
      .then(() => {
        if (showNslcs.length > 0) {
          actions.addRows(showNslcs)
        }
      })
      .catch(() => undefined)
  }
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

  function toggleSource(id: string) {
    setClosedSources((current) => {
      const next = new Set(current)
      if (next.has(id)) {
        next.delete(id)
      } else {
        next.add(id)
      }
      return next
    })
  }

  function toggleNet(netKey: string) {
    setClosedNets((current) => {
      const next = new Set(current)
      if (next.has(netKey)) {
        next.delete(netKey)
      } else {
        next.add(netKey)
      }
      return next
    })
  }

  const useSourceTree = rawSourceGroups.length > 0
  const hasVisibleStations = useSourceTree
    ? sourceGroups.length > 0
    : matches.length > 0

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
      {availableStationCount > 0 ? (
        <div className="shrink-0 border-b border-border/60 px-1.5 pb-1.5">
          <Button
            type="button"
            data-ui="control"
            data-browse-server-stations
            size="xs"
            variant="outline"
            className="h-6 w-full justify-between gap-1.5 px-2 text-[11px]"
            onClick={() => setBrowserOpen(true)}
          >
            <span className="inline-flex min-w-0 items-center gap-1.5 truncate">
              <GlobeIcon className="size-3 shrink-0 text-accent" />
              <span className="truncate">{t("sources.browse_global")}</span>
            </span>
            <span className="shrink-0 font-mono text-[10px] text-muted-foreground">
              {fill(t("channels.station_count"), {
                n: String(availableStationCount),
              })}
            </span>
          </Button>
        </div>
      ) : null}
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
          {!hasVisibleStations && serverGroups.length === 0 ? (
            <p className="flex h-full items-center justify-center px-3 text-center text-muted-foreground">
              {searching ? t("sources.no_match") : t("sources.no_stations")}
            </p>
          ) : (
            <>
              {useSourceTree
                ? sourceGroups.map((srcGroup) => {
                    const srcOpen = searching || !closedSources.has(srcGroup.id)
                    const dotClass =
                      srcGroup.phase === "connected"
                        ? "bg-live"
                        : srcGroup.phase === "error"
                          ? "bg-danger"
                          : srcGroup.phase === "connecting" ||
                              srcGroup.phase === "reconnecting"
                            ? "bg-accent"
                            : "bg-dim"
                    return (
                      <div key={srcGroup.id} data-source-group={srcGroup.id}>
                        <button
                          type="button"
                          data-ui="control"
                          className="flex h-6 w-full items-center gap-1.5 border-b border-border/50 bg-panel/70 px-1.5 text-left hover:bg-raised"
                          onClick={() => toggleSource(srcGroup.id)}
                        >
                          {srcOpen ? (
                            <ChevronDownIcon className="size-3 shrink-0 text-muted-foreground" />
                          ) : (
                            <ChevronRightIcon className="size-3 shrink-0 text-muted-foreground" />
                          )}
                          <span
                            className={cn(
                              "size-1.5 shrink-0 rounded-full",
                              dotClass
                            )}
                          />
                          <span className="min-w-0 flex-1 truncate font-medium text-foreground">
                            {srcGroup.name}
                          </span>
                          <span className="shrink-0 font-mono text-[10px] text-muted-foreground">
                            {fill(t("channels.station_count"), {
                              n: String(srcGroup.stations.length),
                            })}
                          </span>
                        </button>
                        {srcOpen
                          ? networksOf(srcGroup.stations).map((group) => {
                              const netKey = `${srcGroup.id}/${group.net}`
                              const netOpen =
                                searching || !closedNets.has(netKey)
                              return (
                                <div key={netKey} data-network={group.net}>
                                  <button
                                    type="button"
                                    data-ui="control"
                                    className="flex h-6 w-full items-center gap-1 pr-1.5 pl-3 text-left hover:bg-raised"
                                    onClick={() => toggleNet(netKey)}
                                  >
                                    {netOpen ? (
                                      <ChevronDownIcon className="size-3 text-muted-foreground" />
                                    ) : (
                                      <ChevronRightIcon className="size-3 text-muted-foreground" />
                                    )}
                                    <span className="font-mono font-medium">
                                      {group.net}
                                    </span>
                                    <span className="text-muted-foreground">
                                      {fill(t("channels.station_count"), {
                                        n: String(group.stations.length),
                                      })}
                                    </span>
                                  </button>
                                  {netOpen
                                    ? group.stations.map((station) => {
                                        const sid = stationId(station)
                                        const stationKey = `${srcGroup.id}/${sid}`
                                        return (
                                          <StationNode
                                            key={stationKey}
                                            station={station}
                                            nested
                                            open={
                                              searching ||
                                              open.has(stationKey) ||
                                              open.has(sid)
                                            }
                                            shown={shown}
                                            onToggle={() => {
                                              const next = new Set(open)
                                              if (
                                                next.has(stationKey) ||
                                                next.has(sid)
                                              ) {
                                                next.delete(stationKey)
                                                next.delete(sid)
                                              } else {
                                                next.add(stationKey)
                                              }
                                              setExpanded(next)
                                            }}
                                            onAddVertical={() =>
                                              actions.addRows(
                                                verticalsOf(station)
                                              )
                                            }
                                            onChip={(nslc) =>
                                              actions.toggleRows([nslc])
                                            }
                                            addLabel={t("sources.add_channel")}
                                            removeLabel={t(
                                              "sources.remove_channel"
                                            )}
                                          />
                                        )
                                      })
                                    : null}
                                </div>
                              )
                            })
                          : null}
                      </div>
                    )
                  })
                : networksOf(matches).map((group) => {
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
                          <span className="font-mono font-medium">
                            {group.net}
                          </span>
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
                                onToggle={() =>
                                  toggleStation(stationId(station))
                                }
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
                  })}
              {searching && serverGroups.length > 0 ? (
                <div
                  data-server-stream-matches
                  className={cn(
                    "pb-2",
                    matches.length > 0 && "mt-1.5 border-t border-border/70 pt-1.5"
                  )}
                >
                  <div className="flex items-center justify-between px-2 py-1 text-[10px] font-medium tracking-wide text-muted-foreground uppercase">
                    <span>{t("sources.server_matches")}</span>
                    <span className="font-mono">{serverStreams.length}</span>
                  </div>
                  {serverGroups.map((group) => {
                    const allNslcs = group.items.map((item) => item.nslc)
                    const zNslcs = allNslcs.filter((n) =>
                      n.toUpperCase().endsWith("Z")
                    )
                    const showTargets =
                      zNslcs.length > 0 ? zNslcs : allNslcs.slice(0, 1)
                    return (
                      <div
                        key={group.key}
                        data-server-station={group.key}
                        className="px-2 py-1 hover:bg-raised/40"
                      >
                        <div className="flex items-center justify-between gap-1">
                          <span className="truncate font-mono text-[11px] font-medium text-foreground">
                            {group.net}.{group.sta}
                          </span>
                          <Button
                            type="button"
                            data-ui="control"
                            data-subscribe-station={group.key}
                            size="xs"
                            variant="ghost"
                            className="h-5 gap-0.5 px-1.5 text-[10px] text-accent hover:text-accent"
                            onClick={() =>
                              subscribeAndShow(allNslcs, showTargets)
                            }
                          >
                            <PlusIcon className="size-2.5" />
                            {t("sources.subscribe_station")}
                          </Button>
                        </div>
                        <div className="mt-1 flex flex-wrap gap-1">
                          {group.items.map((item) => (
                            <button
                              key={item.nslc}
                              type="button"
                              data-ui="control"
                              data-subscribe-channel={item.nslc}
                              title={item.nslc}
                              className="inline-flex h-[18px] items-center justify-center rounded-[2px] border border-border px-1 font-mono text-[10px] leading-none text-muted-foreground transition-colors hover:border-accent hover:bg-accent/15 hover:text-foreground"
                              onClick={() =>
                                subscribeAndShow([item.nslc], [item.nslc])
                              }
                            >
                              {item.label}
                            </button>
                          ))}
                        </div>
                      </div>
                    )
                  })}
                </div>
              ) : null}
            </>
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
      <ServerStationsModal open={browserOpen} onOpenChange={setBrowserOpen} />
    </div>
  )
}

function StationNode({
  station,
  nested = false,
  open,
  shown,
  onToggle,
  onAddVertical,
  onChip,
  addLabel,
  removeLabel,
}: {
  station: Station
  nested?: boolean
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
        className={cn(
          "flex h-6 min-w-0 cursor-default items-center gap-1 pr-2 select-none hover:bg-raised",
          nested ? "pl-6" : "pl-4"
        )}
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
              className={cn(
                "flex h-6 min-w-0 items-center gap-1.5 pr-2",
                nested ? "pl-11" : "pl-9"
              )}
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
