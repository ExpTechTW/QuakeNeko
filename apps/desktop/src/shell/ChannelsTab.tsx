import {
  memo,
  useCallback,
  useDeferredValue,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react"
import { ContextMenu } from "@base-ui/react/context-menu"
import {
  CheckIcon,
  ChevronDownIcon,
  ChevronRightIcon,
  GlobeIcon,
  MinusIcon,
  PlusIcon,
  TriangleAlertIcon,
  XIcon,
  type LucideIcon,
} from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { Input } from "@/components/ui/input.tsx"
import { Segmented, SegmentedItem } from "@/components/ui/segmented.tsx"
import type { Station } from "@/engine/client.ts"
import { stationNslcs } from "@/engine/nslc.ts"
import { fill } from "@/i18n/index.ts"
import {
  useActions,
  useAppMode,
  useEngine,
  useLocale,
  useSessionSelector,
  useWorkspace,
} from "@/state/provider.tsx"
import { useReferenceOrigin } from "@/state/review.ts"
import { cn } from "cn"
import { ChannelPresetMenu } from "./ChannelPresetMenu.tsx"
import {
  channelsOf,
  distanceText,
  filterStations,
  instrumentsOf,
  networksOf,
  sourcesOf,
  stationId,
  stationsByDistance,
  verticalsOf,
} from "./channels.ts"
import { MENU_POPUP, MENU_POSITIONER } from "./menu.ts"
import { ServerStationsModal } from "./ServerStationsModal.tsx"
import { StationMenuItems, type StationMenuTarget } from "./StationMenu.tsx"
import {
  filterByHealth,
  HEALTH_LEVELS,
  healthByStation,
  healthCounts,
  toggleHealthFilter,
  type HealthLevel,
  type StationHealth,
} from "./stationHealth.ts"

/** Each health level's mark: an icon and a status token, never colour alone. */
const HEALTH_MARK: Record<HealthLevel, { icon: LucideIcon; tone: string }> = {
  ok: { icon: CheckIcon, tone: "text-ok" },
  warn: { icon: TriangleAlertIcon, tone: "text-warn" },
  danger: { icon: XIcon, tone: "text-danger" },
  none: { icon: MinusIcon, tone: "text-muted-foreground" },
}

/**
 * Network → station → instrument tree. A component chip toggles that channel
 * as a wave row; a station double-click adds its vertical. Memoised: it has
 * no props, so a parent re-render (the side-panel resize) skips it.
 *
 * The live window also subscribes from the server (search matches and the
 * station browser); the engine pins what it subscribes (docs/STATE.md P10).
 * A manual window shows a loaded dataset and has no server to subscribe from.
 *
 * The live window marks each station's health (src/shell/stationHealth.ts)
 * and sums it up on top, `✓ n ⚠ n ✕ n` (and `– n` for stations without
 * data); a count filters the list to its stations until it is clicked again.
 *
 * The review desk lists its stations nearest the epicentre first, each with
 * its distance (`NACB 9 km`), once the current event has an origin or a
 * catalogue hand-off gave the desk its earthquake (`DeskReference`,
 * src/state/review.ts); by network otherwise.
 */
export const ChannelsTab = memo(function ChannelsTab() {
  const { t } = useLocale()
  const actions = useActions()
  const engine = useEngine()
  const appMode = useAppMode()
  const serverUi = appMode !== "manual"
  const liveUi = appMode === "live"
  const stations = useSessionSelector((state) => state.stations)
  const liveChannels = useSessionSelector((state) => state.liveChannels)
  const stationQc = useSessionSelector((state) => state.stationQc)
  const channelQc = useSessionSelector((state) => state.channelQc)
  const sources = useSessionSelector((state) => state.sources)
  const rows = useWorkspace((state) => state.rows)
  // The review desk's epicentre: the current event's origin, else the
  // catalogue earthquake a hand-off named, as a reference.
  const eventLat = useSessionSelector((state) =>
    appMode === "manual" ? (state.event?.origin?.lat ?? null) : null
  )
  const eventLon = useSessionSelector((state) =>
    appMode === "manual" ? (state.event?.origin?.lon ?? null) : null
  )
  const reference = useReferenceOrigin(engine, appMode === "manual")
  const located =
    eventLat !== null &&
    eventLon !== null &&
    Number.isFinite(eventLat) &&
    Number.isFinite(eventLon)
  const originLat = located ? eventLat : (reference?.lat ?? null)
  const originLon = located ? eventLon : (reference?.lon ?? null)
  const [query, setQuery] = useState("")
  // The input shows every keystroke at once; the tree filters behind it.
  const deferredQuery = useDeferredValue(query)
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
  const [expanded, setExpanded] = useState<Set<string>>(() => new Set())
  const [closedSources, setClosedSources] = useState<Set<string>>(
    () => new Set()
  )
  const [closedNets, setClosedNets] = useState<Set<string>>(() => new Set())
  const [menuTarget, setMenuTarget] = useState<StationMenuTarget | null>(null)
  const [healthFilter, setHealthFilter] = useState<HealthLevel | null>(null)
  const health = useMemo(
    () =>
      liveUi
        ? healthByStation(stations, { liveChannels, stationQc, channelQc })
        : null,
    [liveUi, stations, liveChannels, stationQc, channelQc]
  )
  const counts = useMemo(() => (health ? healthCounts(health) : null), [health])
  const shownFilter = health ? healthFilter : null
  const shown = useMemo(() => new Set(rows.map((row) => row.nslc)), [rows])
  // A station node gets the shown channels of its own station as one string,
  // so a chip toggle redraws only the stations it touches.
  const shownKeyOf = useMemo(() => {
    const cache = new WeakMap<Station, string>()
    return (station: Station): string => {
      let key = cache.get(station)
      if (key === undefined) {
        key = stationNslcs(station)
          .filter((nslc) => shown.has(nslc))
          .join("\n")
        cache.set(station, key)
      }
      return key
    }
  }, [shown])
  const matches = useMemo(() => {
    const found = filterStations(stations, deferredQuery)
    return health && shownFilter
      ? filterByHealth(found, health, shownFilter)
      : found
  }, [stations, deferredQuery, health, shownFilter])
  // The sources are the live engine's (a manual window mirrors their
  // status for its settings): a manual window's stations are its loaded
  // data, never one of those sources'.
  const rawSourceGroups = useMemo(
    () => sourcesOf(stations, serverUi ? sources : []),
    [stations, sources, serverUi]
  )
  const searching = deferredQuery.trim() !== ""
  const trimmedQuery = deferredQuery.trim()
  // A search or a health filter shows its stations with their groups open.
  const narrowing = searching || shownFilter !== null
  const sourceGroups = useMemo(() => {
    if (rawSourceGroups.length === 0) {
      return []
    }
    if (!searching && !(health && shownFilter)) {
      return rawSourceGroups
    }
    const needle = trimmedQuery.toLowerCase()
    return rawSourceGroups
      .map((group) => {
        const found =
          !searching || group.name.toLowerCase().includes(needle)
            ? group.stations
            : filterStations(group.stations, trimmedQuery)
        return {
          ...group,
          stations:
            health && shownFilter
              ? filterByHealth(found, health, shownFilter)
              : found,
        }
      })
      .filter((group) => group.stations.length > 0)
  }, [rawSourceGroups, searching, trimmedQuery, health, shownFilter])
  const sourceNetworks = useMemo(
    () =>
      sourceGroups.map((group) => ({
        group,
        networks: networksOf(group.stations),
      })),
    [sourceGroups]
  )
  const matchNetworks = useMemo(() => networksOf(matches), [matches])
  const byDistance = useMemo(
    () =>
      originLat !== null &&
      originLon !== null &&
      Number.isFinite(originLat) &&
      Number.isFinite(originLon)
        ? stationsByDistance(matches, { lat: originLat, lon: originLon })
        : null,
    [matches, originLat, originLon]
  )

  useEffect(() => {
    if (!serverUi || trimmedQuery.length < 2) {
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
  }, [engine, serverUi, stations.length, trimmedQuery])

  const serverGroups = useMemo(() => {
    const map = new Map<
      string,
      {
        key: string
        net: string
        sta: string
        items: { nslc: string; label: string }[]
      }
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

  // `key` is the station's key in the tree (`source/NET.STA` under a source,
  // else `NET.STA`); `sid` is `NET.STA`, which the first list seeds.
  const toggleStation = useCallback((key: string, sid: string) => {
    setExpanded((current) => {
      const next = new Set(current)
      if (next.has(key) || next.has(sid)) {
        next.delete(key)
        next.delete(sid)
      } else {
        next.add(key)
      }
      return next
    })
  }, [])
  const addVertical = useCallback(
    (station: Station) => actions.addRows(verticalsOf(station)),
    [actions]
  )
  const toggleChip = useCallback(
    (nslc: string) => actions.toggleRows([nslc]),
    [actions]
  )
  const chipLabel = t("sources.show_channel")
  // `正常：正常（就緒）`, `注意：缺少響應`: the level and the wave rows' state.
  const healthTip = (item: StationHealth | undefined) =>
    item
      ? fill(t("wave.status_line"), {
          status: t(`live.health.${item.level}`),
          detail: t(`wave.status_${item.status}`),
        })
      : ""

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
        <ChannelPresetMenu variant="outline" align="end" testId="sidebar" />
      </div>
      {counts ? (
        <Segmented
          value={shownFilter}
          data-health-summary
          aria-label={t("live.health.label")}
          className="flex shrink-0 flex-wrap items-center gap-1 px-1.5 pb-1.5"
        >
          {HEALTH_LEVELS.filter(
            // Stations without data only when there are some (or it filters).
            (level) =>
              level !== "none" || counts.none > 0 || shownFilter === "none"
          ).map((level) => {
            const { icon: Icon, tone } = HEALTH_MARK[level]
            const word = t(`live.health.${level}`)
            const tip =
              shownFilter === level
                ? t("live.health.clear_tip")
                : fill(t("live.health.filter_tip"), { state: word })
            return (
              <SegmentedItem
                key={level}
                value={level}
                data-ui="control"
                data-health-filter={level}
                data-count={counts[level]}
                aria-label={`${word} ${counts[level]}`}
                title={tip}
                className="gap-1 px-1.5 font-mono tabular-nums"
                onClick={() =>
                  setHealthFilter((current) =>
                    toggleHealthFilter(current, level)
                  )
                }
              >
                <Icon aria-hidden="true" className={cn("size-3", tone)} />
                {counts[level]}
              </SegmentedItem>
            )
          })}
        </Segmented>
      ) : null}
      {serverUi && availableStationCount > 0 ? (
        <div className="shrink-0 border-b border-border/60 px-1.5 pb-1.5">
          <Button
            type="button"
            data-ui="control"
            data-browse-server-stations
            size="xs"
            variant="outline"
            className="h-(--list-row) w-full justify-between gap-1.5 px-2 text-ui-sm"
            onClick={() => setBrowserOpen(true)}
          >
            <span className="inline-flex min-w-0 items-center gap-1.5 truncate">
              <GlobeIcon className="size-3 shrink-0 text-accent" />
              <span className="truncate">{t("sources.browse_global")}</span>
            </span>
            <span className="shrink-0 font-mono text-micro text-muted-foreground">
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
            const el = event.target instanceof Element ? event.target : null
            const stationEl = el?.closest<HTMLElement>("[data-station]") ?? null
            const station = stationEl
              ? byId.get(stationEl.dataset.station ?? "")
              : undefined
            if (!station) {
              event.preventDefault()
              event.preventBaseUIHandler()
              return
            }
            const instEl = el?.closest<HTMLElement>("[data-instrument]") ?? null
            const chEl = el?.closest<HTMLElement>("[data-channel]") ?? null
            const instKey = instEl?.dataset.instrument ?? null
            const instrument = instKey
              ? instrumentsOf(station).find(
                  (inst) =>
                    `${stationId(station)}.${inst.loc}.${inst.band}` === instKey
                )
              : undefined
            const channel = chEl?.dataset.channel ?? undefined
            setMenuTarget({ station, instrument, channel })
          }}
        >
          {!hasVisibleStations && serverGroups.length === 0 ? (
            <p className="flex h-full items-center justify-center px-3 text-center text-muted-foreground">
              {narrowing ? t("sources.no_match") : t("sources.no_stations")}
            </p>
          ) : (
            <>
              {byDistance !== null && !useSourceTree ? (
                <div data-station-sort="distance">
                  <p className="flex h-(--list-row) items-center px-1.5 text-micro font-medium text-muted-foreground">
                    {t("review.shell.by_distance")}
                  </p>
                  {byDistance.map(({ station, km }) => {
                    const sid = stationId(station)
                    return (
                      <StationNode
                        key={sid}
                        station={station}
                        treeKey={sid}
                        open={searching || open.has(sid)}
                        shownKey={shownKeyOf(station)}
                        health={health?.get(sid)?.level ?? null}
                        healthTip={healthTip(health?.get(sid))}
                        distanceKm={km}
                        onToggle={toggleStation}
                        onAddVertical={addVertical}
                        onChip={toggleChip}
                        chipLabel={chipLabel}
                      />
                    )
                  })}
                </div>
              ) : useSourceTree ? (
                sourceNetworks.map(({ group: srcGroup, networks }) => {
                  const srcOpen = narrowing || !closedSources.has(srcGroup.id)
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
                        tabIndex={0}
                        data-ui="control"
                        className="flex h-(--list-row) w-full items-center gap-1.5 border-b border-border/50 bg-panel/70 px-1.5 text-left hover:bg-raised"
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
                        <span className="shrink-0 font-mono text-micro text-muted-foreground">
                          {fill(t("channels.station_count"), {
                            n: String(srcGroup.stations.length),
                          })}
                        </span>
                      </button>
                      {srcOpen
                        ? networks.map((group) => {
                            const netKey = `${srcGroup.id}/${group.net}`
                            const netOpen = narrowing || !closedNets.has(netKey)
                            return (
                              <div key={netKey} data-network={group.net}>
                                <button
                                  type="button"
                                  tabIndex={0}
                                  data-ui="control"
                                  className="flex h-(--list-row) w-full items-center gap-1 pr-1.5 pl-3 text-left hover:bg-raised"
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
                                          treeKey={stationKey}
                                          nested
                                          open={
                                            searching ||
                                            open.has(stationKey) ||
                                            open.has(sid)
                                          }
                                          shownKey={shownKeyOf(station)}
                                          health={
                                            health?.get(sid)?.level ?? null
                                          }
                                          healthTip={healthTip(
                                            health?.get(sid)
                                          )}
                                          onToggle={toggleStation}
                                          onAddVertical={addVertical}
                                          onChip={toggleChip}
                                          chipLabel={chipLabel}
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
              ) : (
                matchNetworks.map((group) => {
                  const netOpen = narrowing || !closedNets.has(group.net)
                  return (
                    <div key={group.net} data-network={group.net}>
                      <button
                        type="button"
                        tabIndex={0}
                        data-ui="control"
                        className="flex h-(--list-row) w-full items-center gap-1 px-1.5 text-left hover:bg-raised"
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
                        ? group.stations.map((station) => {
                            const sid = stationId(station)
                            return (
                              <StationNode
                                key={sid}
                                station={station}
                                treeKey={sid}
                                open={searching || open.has(sid)}
                                shownKey={shownKeyOf(station)}
                                health={health?.get(sid)?.level ?? null}
                                healthTip={healthTip(health?.get(sid))}
                                onToggle={toggleStation}
                                onAddVertical={addVertical}
                                onChip={toggleChip}
                                chipLabel={chipLabel}
                              />
                            )
                          })
                        : null}
                    </div>
                  )
                })
              )}
              {searching && serverGroups.length > 0 ? (
                <div
                  data-server-stream-matches
                  className={cn(
                    "pb-2",
                    matches.length > 0 &&
                      "mt-1.5 border-t border-border/70 pt-1.5"
                  )}
                >
                  <div className="flex items-center justify-between px-2 py-1 text-micro font-medium tracking-wide text-muted-foreground uppercase">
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
                          <span className="truncate font-mono text-ui-sm font-medium text-foreground">
                            {group.net}.{group.sta}
                          </span>
                          <Button
                            type="button"
                            data-ui="control"
                            data-subscribe-station={group.key}
                            size="xs"
                            variant="ghost"
                            className="h-[calc(var(--control-h)-2px)] gap-0.5 px-1.5 text-micro text-accent hover:text-accent"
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
                              tabIndex={0}
                              data-ui="control"
                              data-subscribe-channel={item.nslc}
                              title={item.nslc}
                              className="inline-flex h-[calc(var(--list-row)-6px)] items-center justify-center rounded-[2px] border border-border px-1 font-mono text-micro leading-none text-muted-foreground transition-colors hover:border-accent hover:bg-accent/15 hover:text-foreground"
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
              {menuTarget ? (
                <StationMenuItems
                  station={menuTarget.station}
                  instrument={menuTarget.instrument}
                  channel={menuTarget.channel}
                />
              ) : null}
            </ContextMenu.Popup>
          </ContextMenu.Positioner>
        </ContextMenu.Portal>
      </ContextMenu.Root>
      {serverUi ? (
        <ServerStationsModal open={browserOpen} onOpenChange={setBrowserOpen} />
      ) : null}
    </div>
  )
})

interface StationNodeProps {
  station: Station
  /** The station's key in the tree; `onToggle` gets it with `NET.STA`. */
  treeKey: string
  nested?: boolean
  open: boolean
  /** The station's channels that are wave rows, newline-joined. */
  shownKey: string
  /** The station's health level in the live window, else null. */
  health: HealthLevel | null
  /** The level and state in words, the mark's tooltip. */
  healthTip: string
  /** The epicentral distance, km, when the list is sorted by it. */
  distanceKm?: number | null
  onToggle: (treeKey: string, sid: string) => void
  onAddVertical: (station: Station) => void
  onChip: (nslc: string) => void
  /** A component chip's name, before its NSLC; `aria-pressed` says if it is a row. */
  chipLabel: string
}

/**
 * Same drawn station: code, name and channel list. A refreshed list or a
 * source status update makes new station objects with the same content.
 */
function sameStation(a: Station, b: Station): boolean {
  if (a === b) {
    return true
  }
  if (
    a.id.net !== b.id.net ||
    a.id.sta !== b.id.sta ||
    a.name !== b.name ||
    a.channels.length !== b.channels.length
  ) {
    return false
  }
  return a.channels.every(
    (channel, i) =>
      channel.loc === b.channels[i]?.loc && channel.cha === b.channels[i]?.cha
  )
}

function sameStationNode(a: StationNodeProps, b: StationNodeProps): boolean {
  return (
    a.treeKey === b.treeKey &&
    a.nested === b.nested &&
    a.open === b.open &&
    a.shownKey === b.shownKey &&
    a.health === b.health &&
    a.healthTip === b.healthTip &&
    a.distanceKm === b.distanceKm &&
    a.onToggle === b.onToggle &&
    a.onAddVertical === b.onAddVertical &&
    a.onChip === b.onChip &&
    a.chipLabel === b.chipLabel &&
    sameStation(a.station, b.station)
  )
}

const StationNode = memo(function StationNode({
  station,
  treeKey,
  nested = false,
  open,
  shownKey,
  health,
  healthTip,
  distanceKm = null,
  onToggle,
  onAddVertical,
  onChip,
  chipLabel,
}: StationNodeProps) {
  const id = stationId(station)
  const instruments = useMemo(() => instrumentsOf(station), [station])
  const shown = useMemo(() => new Set(shownKey.split("\n")), [shownKey])
  const inWaves = shownKey !== ""
  return (
    <div data-station={id}>
      <div
        data-station-row
        className={cn(
          "flex h-(--list-row) min-w-0 cursor-default items-center gap-1 pr-2 select-none hover:bg-raised",
          nested ? "pl-6" : "pl-4"
        )}
        onClick={() => onToggle(treeKey, id)}
        onDoubleClick={(event) => {
          event.preventDefault()
          onAddVertical(station)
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
        {health ? <HealthMark level={health} tip={healthTip} /> : null}
        {distanceKm !== null ? (
          <span
            data-station-distance={Math.round(distanceKm)}
            className="shrink-0 font-mono text-ui-sm text-muted-foreground tabular-nums"
          >
            {distanceText(distanceKm)}
          </span>
        ) : null}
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
                "flex h-(--list-row) min-w-0 items-center gap-1.5 pr-2",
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
                      tabIndex={0}
                      data-ui="control"
                      data-channel={item.nslc}
                      title={item.nslc}
                      aria-pressed={on}
                      aria-label={`${chipLabel} ${item.nslc}`}
                      className={cn(
                        "inline-flex h-[calc(var(--list-row)-6px)] min-w-[calc(var(--list-row)-6px)] items-center justify-center rounded-[2px] px-1 font-mono text-ui-sm leading-none transition-colors duration-[120ms]",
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
}, sameStationNode)

/** A station's health: the level's icon in its status token, the words as its tooltip. */
function HealthMark({ level, tip }: { level: HealthLevel; tip: string }) {
  const { icon: Icon, tone } = HEALTH_MARK[level]
  return (
    <span
      role="img"
      data-station-health={level}
      aria-label={tip}
      title={tip}
      className="inline-flex shrink-0 items-center"
    >
      <Icon aria-hidden="true" className={cn("size-3", tone)} />
    </span>
  )
}
