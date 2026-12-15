import { useCallback, useEffect, useMemo, useRef, useState } from "react"
import { Dialog } from "@base-ui/react/dialog"
import {
  CheckIcon,
  ChevronDownIcon,
  ChevronRightIcon,
  GlobeIcon,
  ListIcon,
  MapIcon,
  SearchIcon,
  SquareDashedMousePointerIcon,
  XIcon,
} from "lucide-react"
import {
  GeoJSONSource,
  Map as MaplibreMap,
  setWorkerUrl,
  type MapMouseEvent,
  type PointLike,
} from "maplibre-gl"
import maplibreWorkerUrl from "maplibre-gl/dist/maplibre-gl-worker.mjs?url"
import "maplibre-gl/dist/maplibre-gl.css"

setWorkerUrl(maplibreWorkerUrl)

import { useTheme } from "@/components/theme-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { Input } from "@/components/ui/input.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type { AvailableServerStation } from "@/engine/client.ts"
import {
  addSavedSubscriptions,
  removeSavedSubscriptions,
} from "@/engine/sources.ts"
import { fill } from "@/i18n/index.ts"
import { mapStyle, type MapTheme } from "@/map/style.ts"
import { useActions, useEngine, useLocale } from "@/state/provider.tsx"
import { cn } from "cn"

const SOURCE_ID = "server-picker-stations"
const HIT_LAYERS = ["server-picker-selected", "server-picker-available"]
const MAX_VISIBLE_SEARCH_STATIONS = 250

const TAIWAN_BOUNDS: [[number, number], [number, number]] = [
  [118.2, 21.0],
  [126.2, 26.2],
]
const JAPAN_BOUNDS: [[number, number], [number, number]] = [
  [128.0, 29.5],
  [146.5, 43.0],
]

function stationKey(st: Pick<AvailableServerStation, "net" | "sta">): string {
  return `${st.net}.${st.sta}`
}

/** Prefer broadband / short-period seismic channels when subscribing a whole station. */
export function preferredChannelsForStation(channels: readonly string[]): string[] {
  const seismic = channels.filter((nslc) => {
    const cha = (nslc.split(".")[3] ?? "").toUpperCase()
    return (
      cha.length === 3 &&
      (cha[0] === "B" || cha[0] === "H" || cha[0] === "E" || cha[0] === "S") &&
      (cha[1] === "H" || cha[1] === "L" || cha[1] === "N")
    )
  })
  return seismic.length > 0 ? seismic : [...channels]
}

function verticalChannelsOf(channels: readonly string[]): string[] {
  const zs = channels.filter((n) => n.toUpperCase().endsWith("Z"))
  return zs.length > 0 ? zs : channels.slice(0, 1)
}

function useMapTheme(): MapTheme {
  const { theme } = useTheme()
  const [systemDark, setSystemDark] = useState(
    () => window.matchMedia("(prefers-color-scheme: dark)").matches
  )
  useEffect(() => {
    const media = window.matchMedia("(prefers-color-scheme: dark)")
    const onChange = () => setSystemDark(media.matches)
    media.addEventListener("change", onChange)
    return () => media.removeEventListener("change", onChange)
  }, [])
  if (theme === "light") {
    return "light"
  }
  if (theme === "dark") {
    return "dark"
  }
  return systemDark ? "dark" : "light"
}

function addLayers(map: MaplibreMap, theme: MapTheme) {
  if (!map.getSource(SOURCE_ID)) {
    map.addSource(SOURCE_ID, {
      type: "geojson",
      data: { type: "FeatureCollection", features: [] },
    })
  }
  if (!map.getLayer("server-picker-available")) {
    map.addLayer({
      id: "server-picker-available",
      type: "circle",
      source: SOURCE_ID,
      filter: ["==", ["get", "selected"], false],
      paint: {
        "circle-radius": ["interpolate", ["linear"], ["zoom"], 1, 3, 5, 5, 9, 7],
        "circle-color": theme === "dark" ? "#22c55e" : "#16a34a",
        "circle-opacity": 0.9,
        "circle-stroke-width": 1,
        "circle-stroke-color": theme === "dark" ? "#0b1a10" : "#ffffff",
      },
    })
  }
  if (!map.getLayer("server-picker-selected")) {
    map.addLayer({
      id: "server-picker-selected",
      type: "circle",
      source: SOURCE_ID,
      filter: ["==", ["get", "selected"], true],
      paint: {
        "circle-radius": ["interpolate", ["linear"], ["zoom"], 1, 5, 5, 7, 9, 8.5],
        "circle-color": "#f59e0b",
        "circle-opacity": 1,
        "circle-stroke-width": 1.8,
        "circle-stroke-color": theme === "dark" ? "#fef3c7" : "#ffffff",
      },
    })
  }
}

function toGeoJson(
  stations: readonly AvailableServerStation[],
  selected: ReadonlySet<string>
): GeoJSON.FeatureCollection<GeoJSON.Point> {
  const features: GeoJSON.Feature<GeoJSON.Point>[] = []
  for (const st of stations) {
    if (st.lat === null || st.lon === null) {
      continue
    }
    const key = stationKey(st)
    features.push({
      type: "Feature",
      geometry: { type: "Point", coordinates: [st.lon, st.lat] },
      properties: {
        key,
        name: st.name,
        channels: st.channels.length,
        selected: selected.has(key),
      },
    })
  }
  return { type: "FeatureCollection", features }
}

interface ServerStationsMapProps {
  stations: readonly AvailableServerStation[]
  selected: ReadonlySet<string>
  onToggleKey: (key: string) => void
  onSelectMany: (keys: readonly string[]) => void
}

function ServerStationsMap({
  stations,
  selected,
  onToggleKey,
  onSelectMany,
}: ServerStationsMapProps) {
  const { t } = useLocale()
  const theme = useMapTheme()
  const containerRef = useRef<HTMLDivElement | null>(null)
  const mapRef = useRef<MaplibreMap | null>(null)
  const readyRef = useRef(false)
  const [boxMode, setBoxMode] = useState(false)
  const boxModeRef = useRef(false)
  boxModeRef.current = boxMode
  const [dragBox, setDragBox] = useState<{
    x0: number
    y0: number
    x1: number
    y1: number
  } | null>(null)
  const [hovered, setHovered] = useState<{
    key: string
    name: string
    channels: number
    selected: boolean
  } | null>(null)

  const onToggleRef = useRef(onToggleKey)
  onToggleRef.current = onToggleKey
  const onSelectManyRef = useRef(onSelectMany)
  onSelectManyRef.current = onSelectMany
  const stationsRef = useRef(stations)
  stationsRef.current = stations
  const selectedRef = useRef(selected)
  selectedRef.current = selected

  const pushGeoJson = useCallback(() => {
    const map = mapRef.current
    if (!map || !readyRef.current) {
      return
    }
    const src = map.getSource(SOURCE_ID) as GeoJSONSource | undefined
    if (src) {
      src.setData(toGeoJson(stationsRef.current, selectedRef.current))
    }
  }, [])

  useEffect(() => {
    const el = containerRef.current
    if (!el) {
      return undefined
    }
    const map = new MaplibreMap({
      container: el,
      style: mapStyle("standard", theme),
      center: [121.5, 24.0],
      zoom: 3.5,
      attributionControl: false,
      dragRotate: false,
      pitchWithRotate: false,
      boxZoom: false,
    })
    mapRef.current = map
    readyRef.current = false

    const handleLoad = () => {
      readyRef.current = true
      addLayers(map, theme)
      pushGeoJson()
    }
    map.on("load", handleLoad)

    const handleClick = (event: MapMouseEvent) => {
      if (boxModeRef.current) {
        return
      }
      const hits = map.queryRenderedFeatures(event.point, {
        layers: HIT_LAYERS.filter((id) => Boolean(map.getLayer(id))),
      })
      const key = hits[0]?.properties?.key
      if (typeof key === "string") {
        onToggleRef.current(key)
      }
    }
    const handleMove = (event: MapMouseEvent) => {
      const layers = HIT_LAYERS.filter((id) => Boolean(map.getLayer(id)))
      if (layers.length === 0) {
        return
      }
      const hits = map.queryRenderedFeatures(event.point, { layers })
      const props = hits[0]?.properties
      if (props && typeof props.key === "string") {
        map.getCanvas().style.cursor = "pointer"
        setHovered({
          key: props.key,
          name: typeof props.name === "string" ? props.name : "",
          channels: Number(props.channels ?? 0),
          selected: Boolean(props.selected),
        })
      } else {
        map.getCanvas().style.cursor = boxModeRef.current ? "crosshair" : ""
        setHovered(null)
      }
    }
    map.on("click", handleClick)
    map.on("mousemove", handleMove)

    const ro = new ResizeObserver(() => map.resize())
    ro.observe(el)

    return () => {
      ro.disconnect()
      readyRef.current = false
      mapRef.current = null
      map.remove()
    }
  }, [theme, pushGeoJson])

  useEffect(() => {
    pushGeoJson()
  }, [stations, selected, pushGeoJson])

  // Box-select interaction (either via toggle button or Shift+drag).
  useEffect(() => {
    const el = containerRef.current
    if (!el) {
      return undefined
    }
    let start: { x: number; y: number } | null = null
    const onDown = (event: MouseEvent) => {
      if (event.button !== 0) {
        return
      }
      if (!boxModeRef.current && !event.shiftKey) {
        return
      }
      const map = mapRef.current
      if (!map) {
        return
      }
      event.preventDefault()
      map.dragPan.disable()
      const rect = el.getBoundingClientRect()
      start = { x: event.clientX - rect.left, y: event.clientY - rect.top }
      setDragBox({ x0: start.x, y0: start.y, x1: start.x, y1: start.y })
    }
    const onMove = (event: MouseEvent) => {
      if (!start) {
        return
      }
      const rect = el.getBoundingClientRect()
      const x1 = event.clientX - rect.left
      const y1 = event.clientY - rect.top
      setDragBox({ x0: start.x, y0: start.y, x1, y1 })
    }
    const onUp = (event: MouseEvent) => {
      if (!start) {
        return
      }
      const map = mapRef.current
      const rect = el.getBoundingClientRect()
      const x1 = event.clientX - rect.left
      const y1 = event.clientY - rect.top
      const p0: PointLike = [Math.min(start.x, x1), Math.min(start.y, y1)]
      const p1: PointLike = [Math.max(start.x, x1), Math.max(start.y, y1)]
      start = null
      setDragBox(null)
      if (map) {
        map.dragPan.enable()
        if (Math.abs(p1[0] - p0[0]) > 4 && Math.abs(p1[1] - p0[1]) > 4) {
          const layers = HIT_LAYERS.filter((id) => Boolean(map.getLayer(id)))
          const hits = map.queryRenderedFeatures([p0, p1], { layers })
          const keys = Array.from(
            new Set(
              hits
                .map((f) => f.properties?.key)
                .filter((k): k is string => typeof k === "string")
            )
          )
          if (keys.length > 0) {
            onSelectManyRef.current(keys)
          }
        }
      }
    }
    el.addEventListener("mousedown", onDown)
    window.addEventListener("mousemove", onMove)
    window.addEventListener("mouseup", onUp)
    return () => {
      el.removeEventListener("mousedown", onDown)
      window.removeEventListener("mousemove", onMove)
      window.removeEventListener("mouseup", onUp)
    }
  }, [])

  const mappedCount = useMemo(
    () => stations.filter((s) => s.lat !== null && s.lon !== null).length,
    [stations]
  )

  return (
    <div className="relative flex min-h-0 flex-1 flex-col overflow-hidden rounded-[3px] border border-border">
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-1.5 border-b border-border bg-panel px-2 py-1 text-[11px]">
        <div className="flex items-center gap-1.5">
          <Button
            type="button"
            size="xs"
            variant={boxMode ? "secondary" : "outline"}
            className="h-6 gap-1 px-2 text-[11px]"
            onClick={() => setBoxMode((v) => !v)}
          >
            <SquareDashedMousePointerIcon className="size-3" />
            {t("history.map_box_select")}
          </Button>
          <span className="text-[10px] text-muted-foreground">
            {fill(t("sources.browser_map_hint"), { n: String(mappedCount) })}
          </span>
        </div>
        <div className="flex items-center gap-1">
          <Button
            type="button"
            size="xs"
            variant="ghost"
            className="h-6 px-2 text-[11px]"
            onClick={() =>
              mapRef.current?.fitBounds(TAIWAN_BOUNDS, { padding: 24, duration: 350 })
            }
          >
            {t("history.map_reset_view")}
          </Button>
          <Button
            type="button"
            size="xs"
            variant="ghost"
            className="h-6 px-2 text-[11px]"
            onClick={() =>
              mapRef.current?.fitBounds(JAPAN_BOUNDS, { padding: 24, duration: 350 })
            }
          >
            {t("history.map_view_japan")}
          </Button>
          <Button
            type="button"
            size="xs"
            variant="ghost"
            className="h-6 px-2 text-[11px]"
            onClick={() =>
              mapRef.current?.easeTo({ center: [125, 20], zoom: 1.4, duration: 350 })
            }
          >
            {t("sources.browser_focus_world")}
          </Button>
        </div>
      </div>

      <div className="relative min-h-0 flex-1">
        <div ref={containerRef} className="h-full w-full" />
        {dragBox ? (
          <div
            className="pointer-events-none absolute border border-accent bg-accent/15"
            style={{
              left: Math.min(dragBox.x0, dragBox.x1),
              top: Math.min(dragBox.y0, dragBox.y1),
              width: Math.abs(dragBox.x1 - dragBox.x0),
              height: Math.abs(dragBox.y1 - dragBox.y0),
            }}
          />
        ) : null}
        <div className="pointer-events-none absolute top-2 left-2 flex items-center gap-2.5 rounded-[3px] border border-border bg-panel/90 px-2 py-1 text-[10px] text-muted-foreground backdrop-blur-sm">
          <span className="inline-flex items-center gap-1">
            <span className="size-2 rounded-full bg-amber-500" />
            {t("sources.browser_subscribed")}
          </span>
          <span className="inline-flex items-center gap-1">
            <span className="size-2 rounded-full bg-emerald-500" />
            {t("sources.browser_available")}
          </span>
        </div>
        {hovered ? (
          <div className="pointer-events-none absolute bottom-2 left-2 max-w-[320px] rounded-[3px] border border-border bg-panel/95 px-2.5 py-1.5 text-[11px] shadow-md backdrop-blur-sm">
            <div className="flex items-center gap-2">
              <span className="font-mono font-medium text-foreground">
                {hovered.key}
              </span>
              <span className="font-mono text-[10px] text-muted-foreground">
                {hovered.channels} ch
              </span>
              {hovered.selected ? (
                <span className="rounded-[2px] bg-amber-500/20 px-1 text-[10px] text-amber-400">
                  {t("sources.browser_subscribed")}
                </span>
              ) : null}
            </div>
            {hovered.name ? (
              <div className="truncate text-[10px] text-muted-foreground">
                {hovered.name}
              </div>
            ) : null}
          </div>
        ) : null}
      </div>
    </div>
  )
}

export function ServerStationsModal({
  open,
  onOpenChange,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
}) {
  const { t } = useLocale()
  const engine = useEngine()
  const actions = useActions()

  const [loading, setLoading] = useState(false)
  const [applying, setApplying] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [stations, setStations] = useState<AvailableServerStation[]>([])
  const [initialSelected, setInitialSelected] = useState<Set<string>>(
    () => new Set()
  )
  const [draftSelected, setDraftSelected] = useState<Set<string>>(
    () => new Set()
  )
  const [mode, setMode] = useState<"list" | "map">("list")
  const [filterMode, setFilterMode] = useState<"all" | "subscribed" | "unsubscribed">("all")
  const [query, setQuery] = useState("")
  const [openNets, setOpenNets] = useState<Set<string>>(() => new Set())

  useEffect(() => {
    if (!open) {
      return undefined
    }
    let cancelled = false
    setLoading(true)
    setError(null)
    void engine
      .listAvailableStations()
      .then((list) => {
        if (cancelled) {
          return
        }
        setStations(list)
        const sub = new Set<string>()
        for (const st of list) {
          if (st.subscribed) {
            sub.add(stationKey(st))
          }
        }
        setInitialSelected(sub)
        setDraftSelected(new Set(sub))
        setLoading(false)
      })
      .catch((err: unknown) => {
        if (cancelled) {
          return
        }
        setError(err instanceof Error ? err.message : String(err))
        setLoading(false)
      })
    return () => {
      cancelled = true
    }
  }, [open, engine])

  const byKey = useMemo(() => {
    const map = new Map<string, AvailableServerStation>()
    for (const st of stations) {
      map.set(stationKey(st), st)
    }
    return map
  }, [stations])

  const filtered = useMemo(() => {
    const needle = query.trim().toLowerCase()
    return stations.filter((st) => {
      const key = stationKey(st)
      const isSub = draftSelected.has(key)
      if (filterMode === "subscribed" && !isSub) {
        return false
      }
      if (filterMode === "unsubscribed" && isSub) {
        return false
      }
      if (!needle) {
        return true
      }
      return (
        key.toLowerCase().includes(needle) ||
        st.net.toLowerCase().includes(needle) ||
        st.sta.toLowerCase().includes(needle) ||
        st.name.toLowerCase().includes(needle)
      )
    })
  }, [stations, draftSelected, filterMode, query])

  const networkGroups = useMemo(() => {
    const map = new Map<string, AvailableServerStation[]>()
    for (const st of filtered) {
      let arr = map.get(st.net)
      if (!arr) {
        arr = []
        map.set(st.net, arr)
      }
      arr.push(st)
    }
    return Array.from(map.entries()).map(([net, list]) => {
      let subCount = 0
      for (const st of list) {
        if (draftSelected.has(stationKey(st))) {
          subCount += 1
        }
      }
      return { net, stations: list, subCount }
    })
  }, [filtered, draftSelected])

  const totalNetworks = useMemo(() => {
    const nets = new Set<string>()
    for (const st of stations) {
      nets.add(st.net)
    }
    return nets.size
  }, [stations])

  const delta = useMemo(() => {
    const added: AvailableServerStation[] = []
    const removed: AvailableServerStation[] = []
    for (const key of draftSelected) {
      if (!initialSelected.has(key)) {
        const st = byKey.get(key)
        if (st) {
          added.push(st)
        }
      }
    }
    for (const key of initialSelected) {
      if (!draftSelected.has(key)) {
        const st = byKey.get(key)
        if (st) {
          removed.push(st)
        }
      }
    }
    return { added, removed }
  }, [draftSelected, initialSelected, byKey])

  const toggleKey = useCallback((key: string) => {
    setDraftSelected((prev) => {
      const next = new Set(prev)
      if (next.has(key)) {
        next.delete(key)
      } else {
        next.add(key)
      }
      return next
    })
  }, [])

  const selectMany = useCallback((keys: readonly string[]) => {
    setDraftSelected((prev) => {
      const next = new Set(prev)
      for (const key of keys) {
        next.add(key)
      }
      return next
    })
  }, [])

  function toggleNet(net: string) {
    setOpenNets((prev) => {
      const next = new Set(prev)
      if (next.has(net)) {
        next.delete(net)
      } else {
        next.add(net)
      }
      return next
    })
  }

  async function applyChanges() {
    if (applying || (delta.added.length === 0 && delta.removed.length === 0)) {
      onOpenChange(false)
      return
    }
    setApplying(true)
    try {
      const toSubscribe: string[] = []
      const toShowRows: string[] = []
      for (const st of delta.added) {
        const chans = preferredChannelsForStation(st.channels)
        toSubscribe.push(...chans)
        toShowRows.push(...verticalChannelsOf(chans))
      }
      const toUnsubscribe: string[] = []
      for (const st of delta.removed) {
        toUnsubscribe.push(...st.channels)
      }
      if (toUnsubscribe.length > 0) {
        await engine.unsubscribeChannels(toUnsubscribe)
        removeSavedSubscriptions(toUnsubscribe)
        actions.removeRows(toUnsubscribe)
      }
      if (toSubscribe.length > 0) {
        await engine.subscribeChannels(toSubscribe)
        addSavedSubscriptions(toSubscribe)
        if (toShowRows.length > 0) {
          actions.addRows(toShowRows)
        }
      }
      onOpenChange(false)
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setApplying(false)
    }
  }

  const autoExpandNets = query.trim() !== "" || filterMode === "subscribed"
  const hasChanges = delta.added.length > 0 || delta.removed.length > 0

  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange}>
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-50 bg-black/60 backdrop-blur-[1px]" />
        <Dialog.Popup
          data-server-stations-modal
          className="fixed top-1/2 left-1/2 z-50 flex h-[min(82vh,680px)] w-[min(92vw,860px)] -translate-x-1/2 -translate-y-1/2 flex-col rounded-[5px] border border-border bg-panel text-foreground shadow-2xl"
        >
          <div className="flex shrink-0 items-center justify-between gap-2 border-b border-border px-3 py-2">
            <div className="flex min-w-0 items-center gap-2">
              <GlobeIcon className="size-4 shrink-0 text-accent" />
              <Dialog.Title className="truncate text-[13px] font-medium">
                {t("sources.browser_title")}
              </Dialog.Title>
              {!loading && stations.length > 0 ? (
                <span className="shrink-0 font-mono text-[11px] text-muted-foreground">
                  {fill(t("sources.browser_summary"), {
                    stations: String(stations.length),
                    nets: String(totalNetworks),
                  })}
                </span>
              ) : null}
            </div>
            <div className="flex items-center gap-1.5">
              <div className="inline-flex rounded-[3px] border border-border bg-background p-0.5">
                <button
                  type="button"
                  data-ui="control"
                  data-browser-mode="list"
                  className={cn(
                    "inline-flex h-6 items-center gap-1 rounded-[2px] px-2 text-[11px] transition-colors",
                    mode === "list"
                      ? "bg-accent/20 text-accent"
                      : "text-muted-foreground hover:text-foreground"
                  )}
                  onClick={() => setMode("list")}
                >
                  <ListIcon className="size-3" />
                  {t("history.picker_list")}
                </button>
                <button
                  type="button"
                  data-ui="control"
                  data-browser-mode="map"
                  className={cn(
                    "inline-flex h-6 items-center gap-1 rounded-[2px] px-2 text-[11px] transition-colors",
                    mode === "map"
                      ? "bg-accent/20 text-accent"
                      : "text-muted-foreground hover:text-foreground"
                  )}
                  onClick={() => setMode("map")}
                >
                  <MapIcon className="size-3" />
                  {t("history.picker_map")}
                </button>
              </div>
              <Dialog.Close
                className="inline-flex size-6 items-center justify-center rounded-[3px] text-muted-foreground hover:bg-raised hover:text-foreground"
                aria-label={t("action.close")}
              >
                <XIcon className="size-3.5" />
              </Dialog.Close>
            </div>
          </div>

          <div className="flex shrink-0 flex-wrap items-center gap-1.5 border-b border-border/70 px-3 py-2">
            <div className="relative min-w-[200px] flex-1">
              <SearchIcon className="pointer-events-none absolute top-1/2 left-2 size-3.5 -translate-y-1/2 text-muted-foreground" />
              <Input
                data-ui="control"
                data-server-browser-search
                className="h-7 pl-7 text-[12px]"
                value={query}
                placeholder={t("sources.browser_search_hint")}
                onChange={(e) => setQuery(e.target.value)}
              />
            </div>
            <div className="inline-flex rounded-[3px] border border-border bg-background p-0.5 text-[11px]">
              {(
                [
                  ["all", t("sources.browser_filter_all")],
                  [
                    "subscribed",
                    `${t("sources.browser_subscribed")} (${draftSelected.size})`,
                  ],
                  ["unsubscribed", t("sources.browser_filter_unsubscribed")],
                ] as const
              ).map(([id, label]) => (
                <button
                  key={id}
                  type="button"
                  data-ui="control"
                  className={cn(
                    "h-6 rounded-[2px] px-2 transition-colors",
                    filterMode === id
                      ? "bg-raised font-medium text-foreground"
                      : "text-muted-foreground hover:text-foreground"
                  )}
                  onClick={() => setFilterMode(id)}
                >
                  {label}
                </button>
              ))}
            </div>
          </div>

          <div className="flex min-h-0 flex-1 flex-col p-3">
            {loading ? (
              <div className="flex flex-1 items-center justify-center gap-2 text-muted-foreground">
                <Spinner className="size-4" />
                <span>{t("sources.browser_loading")}</span>
              </div>
            ) : error ? (
              <div className="flex flex-1 items-center justify-center text-danger">
                {error}
              </div>
            ) : stations.length === 0 ? (
              <div className="flex flex-1 items-center justify-center text-muted-foreground">
                {t("sources.browser_empty")}
              </div>
            ) : mode === "map" ? (
              <ServerStationsMap
                stations={filtered}
                selected={draftSelected}
                onToggleKey={toggleKey}
                onSelectMany={selectMany}
              />
            ) : (
              <div
                data-scroll
                className="min-h-0 flex-1 overflow-y-auto rounded-[3px] border border-border bg-background/40"
              >
                {networkGroups.length === 0 ? (
                  <p className="flex h-full items-center justify-center text-muted-foreground">
                    {t("sources.no_match")}
                  </p>
                ) : (
                  (() => {
                    let renderedStations = 0
                    let truncated = 0
                    return (
                      <>
                        {networkGroups.map((group) => {
                          const isOpen =
                            autoExpandNets || openNets.has(group.net)
                          let visibleList: AvailableServerStation[] = []
                          if (isOpen) {
                            if (autoExpandNets) {
                              const room = Math.max(
                                0,
                                MAX_VISIBLE_SEARCH_STATIONS - renderedStations
                              )
                              visibleList = group.stations.slice(0, room)
                              truncated +=
                                group.stations.length - visibleList.length
                              renderedStations += visibleList.length
                            } else {
                              visibleList = group.stations
                            }
                          }
                          return (
                            <div
                              key={group.net}
                              className="border-b border-border/50 last:border-b-0"
                            >
                              <button
                                type="button"
                                data-ui="control"
                                className="flex h-7 w-full items-center gap-1.5 bg-panel/60 px-2 text-left hover:bg-raised"
                                onClick={() => toggleNet(group.net)}
                              >
                                {isOpen ? (
                                  <ChevronDownIcon className="size-3.5 text-muted-foreground" />
                                ) : (
                                  <ChevronRightIcon className="size-3.5 text-muted-foreground" />
                                )}
                                <span className="font-mono text-[12px] font-semibold">
                                  {group.net}
                                </span>
                                <span className="text-[11px] text-muted-foreground">
                                  {fill(t("channels.station_count"), {
                                    n: String(group.stations.length),
                                  })}
                                </span>
                                {group.subCount > 0 ? (
                                  <span className="ml-auto rounded-[2px] bg-amber-500/20 px-1.5 py-0.5 font-mono text-[10px] text-amber-400">
                                    {group.subCount}
                                  </span>
                                ) : null}
                              </button>
                              {isOpen && visibleList.length > 0 ? (
                                <div className="grid grid-cols-1 gap-px bg-border/30 sm:grid-cols-2">
                                  {visibleList.map((st) => {
                                    const key = stationKey(st)
                                    const checked = draftSelected.has(key)
                                    const located =
                                      st.lat !== null && st.lon !== null
                                    return (
                                      <button
                                        key={key}
                                        type="button"
                                        data-ui="control"
                                        data-browser-station={key}
                                        className={cn(
                                          "flex items-center gap-2 bg-background px-2.5 py-1.5 text-left transition-colors hover:bg-raised/70",
                                          checked && "bg-amber-500/10"
                                        )}
                                        onClick={() => toggleKey(key)}
                                      >
                                        <span
                                          className={cn(
                                            "inline-flex size-3.5 shrink-0 items-center justify-center rounded-[2px] border",
                                            checked
                                              ? "border-amber-500 bg-amber-500 text-black"
                                              : "border-border bg-panel"
                                          )}
                                        >
                                          {checked ? (
                                            <CheckIcon className="size-2.5 stroke-[3]" />
                                          ) : null}
                                        </span>
                                        <span
                                          className={cn(
                                            "h-3 w-0.5 shrink-0 rounded-full",
                                            located
                                              ? "bg-emerald-500"
                                              : "bg-orange-400"
                                          )}
                                        />
                                        <span className="shrink-0 font-mono text-[11px] font-medium">
                                          {key}
                                        </span>
                                        <span className="min-w-0 flex-1 truncate text-[11px] text-muted-foreground">
                                          {st.name}
                                        </span>
                                        <span className="shrink-0 font-mono text-[10px] text-muted-foreground">
                                          {st.channels.length}
                                        </span>
                                      </button>
                                    )
                                  })}
                                </div>
                              ) : null}
                            </div>
                          )
                        })}
                        {truncated > 0 ? (
                          <div className="px-3 py-2 text-center text-[11px] text-muted-foreground">
                            {fill(t("sources.browser_truncated"), {
                              n: String(truncated),
                            })}
                          </div>
                        ) : null}
                      </>
                    )
                  })()
                )}
              </div>
            )}
          </div>

          <div className="flex shrink-0 items-center justify-between gap-2 border-t border-border px-3 py-2">
            <div className="flex items-center gap-2 text-[11px]">
              <span className="text-muted-foreground">
                {fill(t("sources.browser_selected_count"), {
                  n: String(draftSelected.size),
                })}
              </span>
              {delta.added.length > 0 ? (
                <span className="rounded-[2px] bg-emerald-500/15 px-1.5 py-0.5 font-mono text-[10px] text-emerald-400">
                  +{delta.added.length}
                </span>
              ) : null}
              {delta.removed.length > 0 ? (
                <span className="rounded-[2px] bg-rose-500/15 px-1.5 py-0.5 font-mono text-[10px] text-rose-400">
                  -{delta.removed.length}
                </span>
              ) : null}
            </div>
            <div className="flex items-center gap-1.5">
              <Button
                type="button"
                size="xs"
                variant="outline"
                onClick={() => onOpenChange(false)}
              >
                {t("action.close")}
              </Button>
              <Button
                type="button"
                size="xs"
                data-browser-apply
                disabled={!hasChanges || applying}
                onClick={() => void applyChanges()}
              >
                {applying ? <Spinner className="mr-1 size-3" /> : null}
                {t("sources.browser_apply")}
              </Button>
            </div>
          </div>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  )
}
