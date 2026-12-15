import { useCallback, useEffect, useMemo, useRef, useState } from "react"
import {
  CheckCircle2Icon,
  CrosshairIcon,
  LocateFixedIcon,
  SquareDashedMousePointerIcon,
  XIcon,
} from "lucide-react"
import {
  GeoJSONSource,
  Map as MaplibreMap,
  Marker,
  setWorkerUrl,
  type MapMouseEvent,
  type PointLike,
} from "maplibre-gl"
import maplibreWorkerUrl from "maplibre-gl/dist/maplibre-gl-worker.mjs?url"
import "maplibre-gl/dist/maplibre-gl.css"

setWorkerUrl(maplibreWorkerUrl)

import { useTheme } from "@/components/theme-provider.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type {
  GlobalStationEntry,
  HistorySourceCatalog,
  HistorySourceOption,
} from "@/engine/client.ts"
import { fill } from "@/i18n/index.ts"
import { mapStyle, type MapTheme } from "@/map/style.ts"
import { useEngine, useLocale } from "@/state/provider.tsx"
import { cn } from "cn"

const SOURCE_ID = "picker-stations"
const HIT_LAYERS = ["picker-selected", "picker-available"]
const MIN_PROBE_ZOOM = 3.2
const TAIWAN_BOUNDS: [[number, number], [number, number]] = [
  [118.2, 21.0],
  [126.2, 26.2],
]
const JAPAN_BOUNDS: [[number, number], [number, number]] = [
  [128.0, 29.5],
  [146.5, 43.0],
]
const MAX_LABEL_MARKERS = 40

export interface MapStationPoint {
  key: string
  code: string
  sta: string
  name: string
  lat: number
  lon: number
  sourceName: string
  channels: number
  selected: boolean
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

function addPickerLayers(map: MaplibreMap, theme: MapTheme) {
  if (!map.getSource(SOURCE_ID)) {
    map.addSource(SOURCE_ID, {
      type: "geojson",
      data: { type: "FeatureCollection", features: [] },
    })
  }
  if (!map.getLayer("picker-available")) {
    map.addLayer({
      id: "picker-available",
      type: "circle",
      source: SOURCE_ID,
      filter: ["==", ["get", "selected"], false],
      paint: {
        "circle-radius": 6,
        "circle-color": theme === "dark" ? "#22c55e" : "#16a34a",
        "circle-opacity": 0.96,
        "circle-stroke-width": 1.5,
        "circle-stroke-color": theme === "dark" ? "#0b1a10" : "#ffffff",
      },
    })
  }
  if (!map.getLayer("picker-selected")) {
    map.addLayer({
      id: "picker-selected",
      type: "circle",
      source: SOURCE_ID,
      filter: ["==", ["get", "selected"], true],
      paint: {
        "circle-radius": 7.5,
        "circle-color": "#f59e0b",
        "circle-opacity": 1,
        "circle-stroke-width": 2,
        "circle-stroke-color": theme === "dark" ? "#fef3c7" : "#ffffff",
      },
    })
  }
}

function toGeoJson(
  points: readonly MapStationPoint[]
): GeoJSON.FeatureCollection<GeoJSON.Point> {
  return {
    type: "FeatureCollection",
    features: points.map((pt) => ({
      type: "Feature",
      geometry: { type: "Point", coordinates: [pt.lon, pt.lat] },
      properties: {
        key: pt.key,
        code: pt.code,
        selected: pt.selected,
      },
    })),
  }
}

function formatCoord(lat: number, lon: number): string {
  const ns = lat >= 0 ? "N" : "S"
  const ew = lon >= 0 ? "E" : "W"
  return `${Math.abs(lat).toFixed(2)}°${ns} ${Math.abs(lon).toFixed(2)}°${ew}`
}

/**
 * Time-driven interactive MapLibre station picker for History mode.
 *
 * Automatically probes configured FDSN / WaveServer sources for the visible
 * viewport and chosen `[t0, t1]` time range, displaying ONLY stations verified
 * to have actual waveform data (green) and currently selected stations (amber).
 */
export function HistoryStationMap({
  historySources,
  availableCatalogs,
  timeRange,
  selectedKeys,
  search,
  searchJumpTargets,
  probeRefreshToken,
  onToggleStation,
  onBatchSelect,
  onProbedRegion,
}: {
  historySources: readonly HistorySourceOption[]
  availableCatalogs: ReadonlyMap<string, HistorySourceCatalog>
  timeRange: { t0: number; t1: number } | null
  selectedKeys: ReadonlySet<string>
  search: string
  searchJumpTargets: readonly GlobalStationEntry[]
  probeRefreshToken: number
  onToggleStation: (key: string) => void
  onBatchSelect: (keys: string[]) => void
  onProbedRegion: (results: HistorySourceCatalog[]) => void
}) {
  const { t } = useLocale()
  const engine = useEngine()
  const theme = useMapTheme()

  const containerRef = useRef<HTMLDivElement>(null)
  const mapRef = useRef<MaplibreMap | null>(null)
  const mapReadyRef = useRef(false)
  const markersRef = useRef<Marker[]>([])

  const [probing, setProbing] = useState(false)
  const [zoomTooWide, setZoomTooWide] = useState(false)
  const [probedOnce, setProbedOnce] = useState(false)
  const [boxMode, setBoxMode] = useState(false)
  const [hovered, setHovered] = useState<MapStationPoint | null>(null)
  const [dragBox, setDragBox] = useState<{
    x0: number
    y0: number
    x1: number
    y1: number
  } | null>(null)

  const query = search.trim().toLowerCase()

  // Cache completed region probes for the current `[t0, t1]` so small pans or
  // reopening the popover don't redundantly re-query FDSN.
  const probeCacheRef = useRef<Map<string, HistorySourceCatalog[]>>(new Map())

  const timeKey = timeRange ? `${timeRange.t0}:${timeRange.t1}` : "invalid"
  useEffect(() => {
    probeCacheRef.current.clear()
    setProbedOnce(false)
  }, [timeKey, probeRefreshToken])

  // Build deduplicated available-only station points.
  const { points, byKey } = useMemo(() => {
    const byCode = new Map<string, MapStationPoint>()
    for (const src of historySources) {
      const cat = availableCatalogs.get(src.id)
      if (!cat) {
        continue
      }
      for (const st of cat.stations) {
        if (
          typeof st.lat !== "number" ||
          typeof st.lon !== "number" ||
          !Number.isFinite(st.lat) ||
          !Number.isFinite(st.lon)
        ) {
          continue
        }
        const code = `${st.id.net}.${st.id.sta}`
        const key = `${src.id}|${code}`
        const selected = selectedKeys.has(key)
        if (
          query !== "" &&
          !selected &&
          !`${src.name} ${code} ${st.name}`.toLowerCase().includes(query)
        ) {
          continue
        }
        const existing = byCode.get(code)
        if (!existing || (selected && !existing.selected)) {
          byCode.set(code, {
            key,
            code,
            sta: st.id.sta,
            name: st.name,
            lat: st.lat,
            lon: st.lon,
            sourceName: src.name,
            channels: st.channels.length,
            selected,
          })
        }
      }
    }
    const list = [...byCode.values()]
    const keyMap = new Map<string, MapStationPoint>()
    for (const pt of list) {
      keyMap.set(pt.key, pt)
    }
    return { points: list, byKey: keyMap }
  }, [availableCatalogs, historySources, query, selectedKeys])

  const byKeyRef = useRef(byKey)
  byKeyRef.current = byKey
  const onToggleRef = useRef(onToggleStation)
  onToggleRef.current = onToggleStation
  const onBatchSelectRef = useRef(onBatchSelect)
  onBatchSelectRef.current = onBatchSelect
  const onProbedRegionRef = useRef(onProbedRegion)
  onProbedRegionRef.current = onProbedRegion
  const boxModeRef = useRef(boxMode)
  boxModeRef.current = boxMode
  const timeRangeRef = useRef(timeRange)
  timeRangeRef.current = timeRange
  const sourcesRef = useRef(historySources)
  sourcesRef.current = historySources

  const probeSeqRef = useRef(0)
  const probeTimerRef = useRef<number | null>(null)

  const scheduleRegionProbe = useCallback(
    (force = false) => {
      if (probeTimerRef.current !== null) {
        window.clearTimeout(probeTimerRef.current)
        probeTimerRef.current = null
      }
      const map = mapRef.current
      const tr = timeRangeRef.current
      const srcs = sourcesRef.current
      if (!map || !mapReadyRef.current || !tr || srcs.length === 0) {
        setProbing(false)
        return
      }
      if (map.getZoom() < MIN_PROBE_ZOOM) {
        setZoomTooWide(true)
        setProbing(false)
        return
      }
      setZoomTooWide(false)

      const bounds = map.getBounds()
      const minLat = Math.max(-90, bounds.getSouth())
      const maxLat = Math.min(90, bounds.getNorth())
      const west = bounds.getWest()
      const east = bounds.getEast()
      const fullWorld = east - west >= 359.5
      const normLon = (lon: number) => ((((lon + 180) % 360) + 360) % 360) - 180
      const minLon = fullWorld ? -180 : normLon(west)
      const maxLon = fullWorld ? 180 : normLon(east)

      const cacheKey = `${tr.t0}:${tr.t1}:${minLat.toFixed(1)},${maxLat.toFixed(1)},${minLon.toFixed(1)},${maxLon.toFixed(1)}`
      if (!force) {
        const cached = probeCacheRef.current.get(cacheKey)
        if (cached) {
          onProbedRegionRef.current(cached)
          setProbedOnce(true)
          setProbing(false)
          return
        }
      }

      const seq = probeSeqRef.current + 1
      probeSeqRef.current = seq
      setProbing(true)
      probeTimerRef.current = window.setTimeout(() => {
        probeTimerRef.current = null
        void engine
          .probeHistoryRegion({
            sourceIds: srcs.map((s) => s.id),
            minLat,
            maxLat,
            minLon,
            maxLon,
            t0: tr.t0,
            t1: tr.t1,
          })
          .then((results) => {
            if (probeSeqRef.current !== seq) {
              return
            }
            probeCacheRef.current.set(cacheKey, results)
            onProbedRegionRef.current(results)
            setProbedOnce(true)
            setProbing(false)
          })
          .catch(() => {
            if (probeSeqRef.current === seq) {
              setProbedOnce(true)
              setProbing(false)
            }
          })
      }, force ? 0 : 320)
    },
    [engine]
  )

  const scheduleRegionProbeRef = useRef(scheduleRegionProbe)
  scheduleRegionProbeRef.current = scheduleRegionProbe

  // Initialize MapLibre once on mount.
  useEffect(() => {
    const container = containerRef.current
    if (!container) {
      return undefined
    }
    const map = new MaplibreMap({
      container,
      style: mapStyle("standard", theme),
      center: [122.0, 23.8],
      zoom: 5.8,
      attributionControl: false,
      dragRotate: false,
      pitchWithRotate: false,
      boxZoom: false,
    })
    mapRef.current = map
    mapReadyRef.current = false

    const onLoad = () => {
      mapReadyRef.current = true
      addPickerLayers(map, theme)
      const src = map.getSource(SOURCE_ID)
      if (src instanceof GeoJSONSource) {
        src.setData(toGeoJson([...byKeyRef.current.values()]))
      }
      map.resize()
      scheduleRegionProbeRef.current(false)
    }

    const hitAt = (point: PointLike): MapStationPoint | null => {
      if (!mapReadyRef.current) {
        return null
      }
      const existingLayers = HIT_LAYERS.filter((id) => map.getLayer(id))
      if (existingLayers.length === 0) {
        return null
      }
      const box: [PointLike, PointLike] = [
        [(point as { x: number }).x - 8, (point as { y: number }).y - 8],
        [(point as { x: number }).x + 8, (point as { y: number }).y + 8],
      ]
      const hits = map.queryRenderedFeatures(box, { layers: existingLayers })
      for (const feat of hits) {
        const key = feat.properties?.key
        if (typeof key === "string") {
          const pt = byKeyRef.current.get(key)
          if (pt) {
            return pt
          }
        }
      }
      return null
    }

    const onMouseMove = (ev: MapMouseEvent) => {
      const pt = hitAt(ev.point)
      setHovered(pt)
      map.getCanvas().style.cursor = boxModeRef.current
        ? "crosshair"
        : pt
          ? "pointer"
          : ""
    }

    const onMouseOut = () => {
      setHovered(null)
    }

    const onClick = (ev: MapMouseEvent) => {
      if (boxModeRef.current || ev.originalEvent.shiftKey) {
        return
      }
      const pt = hitAt(ev.point)
      if (pt) {
        onToggleRef.current(pt.key)
      }
    }

    const onMoveEnd = () => {
      scheduleRegionProbeRef.current(false)
    }

    map.on("load", onLoad)
    map.on("mousemove", onMouseMove)
    map.on("mouseout", onMouseOut)
    map.on("click", onClick)
    map.on("moveend", onMoveEnd)

    const observer = new ResizeObserver(() => {
      map.resize()
    })
    observer.observe(container)

    return () => {
      observer.disconnect()
      if (probeTimerRef.current !== null) {
        window.clearTimeout(probeTimerRef.current)
        probeTimerRef.current = null
      }
      for (const m of markersRef.current) {
        m.remove()
      }
      markersRef.current = []
      mapReadyRef.current = false
      mapRef.current = null
      map.remove()
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps -- map instance lifecycle tied to mount + theme
  }, [theme])

  // Re-probe automatically whenever the selected time window or refresh token changes.
  useEffect(() => {
    if (mapReadyRef.current) {
      scheduleRegionProbe(probeRefreshToken > 0)
    }
  }, [probeRefreshToken, scheduleRegionProbe, timeKey])

  // Sync GeoJSON data & selected station code labels whenever points change.
  useEffect(() => {
    const map = mapRef.current
    if (!map || !mapReadyRef.current) {
      return
    }
    const src = map.getSource(SOURCE_ID)
    if (src instanceof GeoJSONSource) {
      src.setData(toGeoJson(points))
    }
    for (const marker of markersRef.current) {
      marker.remove()
    }
    markersRef.current = []
    const selectedPts = points
      .filter((pt) => pt.selected)
      .slice(0, MAX_LABEL_MARKERS)
    for (const pt of selectedPts) {
      const el = document.createElement("span")
      el.textContent = pt.sta
      el.className =
        "pointer-events-none select-none font-mono text-[9px] font-semibold leading-none whitespace-nowrap"
      el.style.color = theme === "dark" ? "#fde68a" : "#78350f"
      el.style.textShadow =
        theme === "dark"
          ? "0 0 3px #111318, 0 0 2px #111318"
          : "0 0 3px #ffffff, 0 0 2px #ffffff"
      const marker = new Marker({
        element: el,
        anchor: "left",
        offset: [9, 0],
      })
        .setLngLat([pt.lon, pt.lat])
        .addTo(map)
      markersRef.current.push(marker)
    }
  }, [points, theme])

  // Toggle MapLibre dragPan when box-select mode changes.
  useEffect(() => {
    const map = mapRef.current
    if (!map) {
      return
    }
    if (boxMode) {
      map.dragPan.disable()
      map.getCanvas().style.cursor = "crosshair"
    } else {
      map.dragPan.enable()
      map.getCanvas().style.cursor = ""
    }
  }, [boxMode])

  // Box-select pointer handlers (works in explicit Box Mode or Shift+drag).
  const dragStartRef = useRef<{ x: number; y: number } | null>(null)

  function onOverlayPointerDown(ev: React.PointerEvent<HTMLDivElement>) {
    if (ev.button !== 0 || (!boxMode && !ev.shiftKey)) {
      return
    }
    const rect = ev.currentTarget.getBoundingClientRect()
    const x = ev.clientX - rect.left
    const y = ev.clientY - rect.top
    dragStartRef.current = { x, y }
    setDragBox({ x0: x, y0: y, x1: x, y1: y })
    ev.currentTarget.setPointerCapture(ev.pointerId)
    ev.stopPropagation()
  }

  function onOverlayPointerMove(ev: React.PointerEvent<HTMLDivElement>) {
    const start = dragStartRef.current
    if (!start) {
      return
    }
    const rect = ev.currentTarget.getBoundingClientRect()
    const x = Math.max(0, Math.min(rect.width, ev.clientX - rect.left))
    const y = Math.max(0, Math.min(rect.height, ev.clientY - rect.top))
    setDragBox({ x0: start.x, y0: start.y, x1: x, y1: y })
  }

  function finishDragBox(
    ev: React.PointerEvent<HTMLDivElement>,
    commit: boolean
  ) {
    const start = dragStartRef.current
    if (!start) {
      return
    }
    dragStartRef.current = null
    if (ev.currentTarget.hasPointerCapture(ev.pointerId)) {
      ev.currentTarget.releasePointerCapture(ev.pointerId)
    }
    const rect = ev.currentTarget.getBoundingClientRect()
    const x1 = Math.max(0, Math.min(rect.width, ev.clientX - rect.left))
    const y1 = Math.max(0, Math.min(rect.height, ev.clientY - rect.top))
    setDragBox(null)

    const map = mapRef.current
    if (!commit || !map || !mapReadyRef.current) {
      return
    }
    const minX = Math.min(start.x, x1)
    const maxX = Math.max(start.x, x1)
    const minY = Math.min(start.y, y1)
    const maxY = Math.max(start.y, y1)
    if (maxX - minX < 6 && maxY - minY < 6) {
      return
    }
    const existingLayers = HIT_LAYERS.filter((id) => map.getLayer(id))
    if (existingLayers.length === 0) {
      return
    }
    const feats = map.queryRenderedFeatures(
      [
        [minX, minY],
        [maxX, maxY],
      ],
      { layers: existingLayers }
    )
    const seen = new Set<string>()
    const picks: string[] = []
    for (const feat of feats) {
      const key = feat.properties?.key
      if (typeof key !== "string" || seen.has(key)) {
        continue
      }
      if (byKeyRef.current.has(key)) {
        seen.add(key)
        picks.push(key)
      }
    }
    if (picks.length > 0) {
      onBatchSelectRef.current(picks)
    }
  }

  function selectVisibleInMap() {
    const map = mapRef.current
    if (!map || !mapReadyRef.current) {
      if (points.length > 0) {
        onBatchSelect(points.map((pt) => pt.key))
      }
      return
    }
    const b = map.getBounds()
    const visible = points.filter((pt) => b.contains([pt.lon, pt.lat]))
    if (visible.length > 0) {
      onBatchSelect(visible.map((pt) => pt.key))
    }
  }

  function flyToEntry(entry: GlobalStationEntry) {
    const map = mapRef.current
    if (!map) {
      return
    }
    map.flyTo({
      center: [entry.lon, entry.lat],
      zoom: Math.max(map.getZoom(), 6.2),
      duration: 400,
    })
  }

  const jumpCandidate =
    query.length >= 2 && searchJumpTargets.length > 0
      ? searchJumpTargets[0]
      : null

  const selectedChips = useMemo(() => {
    const list: { key: string; code: string }[] = []
    for (const key of selectedKeys) {
      const sep = key.indexOf("|")
      if (sep > 0 && sep < key.length - 1) {
        list.push({ key, code: key.slice(sep + 1) })
      }
    }
    return list
  }, [selectedKeys])

  return (
    <div className="mt-2 flex flex-col gap-1.5" data-history-station-map>
      {/* Compact map controls bar */}
      <div className="flex flex-wrap items-center justify-between gap-1.5 text-[10px]">
        <div className="flex flex-wrap items-center gap-1">
          {points.length > 0 ? (
            <button
              type="button"
              data-ui="control"
              data-map-select-available
              onClick={selectVisibleInMap}
              className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-[3px] border border-accent/50 bg-accent/15 px-2 font-medium text-accent hover:bg-accent/25"
            >
              <CheckCircle2Icon className="size-3" />
              <span>
                {fill(t("history.map_select_available"), {
                  n: String(points.length),
                })}
              </span>
            </button>
          ) : null}

          <button
            type="button"
            data-ui="control"
            data-map-box-toggle
            aria-pressed={boxMode}
            title={t("history.map_box_tip")}
            onClick={() => setBoxMode((v) => !v)}
            className={cn(
              "inline-flex h-6 cursor-pointer items-center gap-1 rounded-[3px] border px-2 transition-colors",
              boxMode
                ? "border-accent bg-accent/15 font-medium text-accent"
                : "border-border bg-background/60 text-muted-foreground hover:bg-raised hover:text-foreground"
            )}
          >
            <SquareDashedMousePointerIcon className="size-3" />
            <span>{t("history.map_box_select")}</span>
          </button>

          {jumpCandidate ? (
            <button
              type="button"
              data-ui="control"
              data-map-fly-search
              onClick={() => flyToEntry(jumpCandidate)}
              className="inline-flex h-6 max-w-52 cursor-pointer items-center gap-1 truncate rounded-[3px] border border-live/45 bg-live/15 px-2 text-live hover:bg-live/25"
            >
              <CrosshairIcon className="size-3 shrink-0" />
              <span className="truncate font-mono">
                {`${jumpCandidate.net}.${jumpCandidate.sta}`}
                {jumpCandidate.name ? ` · ${jumpCandidate.name}` : ""}
              </span>
            </button>
          ) : null}
        </div>

        <div className="flex items-center gap-1">
          <button
            type="button"
            data-ui="control"
            data-map-fit-taiwan
            onClick={() =>
              mapRef.current?.fitBounds(TAIWAN_BOUNDS, {
                padding: 20,
                duration: 380,
              })
            }
            className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-[3px] border border-border bg-background/60 px-2 text-muted-foreground hover:bg-raised hover:text-foreground"
          >
            <LocateFixedIcon className="size-3" />
            <span>{t("history.map_reset_view")}</span>
          </button>
          <button
            type="button"
            data-ui="control"
            data-map-fit-japan
            onClick={() =>
              mapRef.current?.fitBounds(JAPAN_BOUNDS, {
                padding: 20,
                duration: 380,
              })
            }
            className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-[3px] border border-border bg-background/60 px-2 text-muted-foreground hover:bg-raised hover:text-foreground"
          >
            <span>{t("history.map_view_japan")}</span>
          </button>
        </div>
      </div>

      {/* Interactive map canvas */}
      <div
        className="relative h-[340px] w-full overflow-hidden rounded-[4px] border border-border bg-background"
        onPointerDownCapture={onOverlayPointerDown}
        onPointerMove={onOverlayPointerMove}
        onPointerUp={(ev) => finishDragBox(ev, true)}
        onPointerCancel={(ev) => finishDragBox(ev, false)}
      >
        <div ref={containerRef} className="h-full w-full" />

        {/* Box-select rectangle overlay */}
        {dragBox ? (
          <div
            aria-hidden="true"
            className="pointer-events-none absolute z-20 border border-accent bg-accent/15"
            style={{
              left: Math.min(dragBox.x0, dragBox.x1),
              top: Math.min(dragBox.y0, dragBox.y1),
              width: Math.abs(dragBox.x1 - dragBox.x0),
              height: Math.abs(dragBox.y1 - dragBox.y0),
            }}
          />
        ) : null}

        {/* Top-left minimal 2-state status pill */}
        <div className="pointer-events-none absolute top-2 left-2 z-10 flex items-center gap-2 rounded-[3px] border border-border/80 bg-panel/90 px-2 py-1 text-[10px] text-muted-foreground shadow-xs backdrop-blur-xs">
          <span className="inline-flex items-center gap-1">
            <span className="size-2 rounded-full bg-amber-500 ring-1 ring-amber-200/80" />
            <span>{t("history.map_legend_selected")}</span>
          </span>
          <span className="inline-flex items-center gap-1 text-live">
            <span className="size-2 rounded-full bg-green-500" />
            <span>
              {fill(t("history.map_legend_verified"), {
                n: String(points.length),
              })}
            </span>
          </span>
          {probing ? (
            <span className="inline-flex items-center gap-1 text-muted-foreground">
              <Spinner className="size-2.5" />
              <span>{t("history.map_scanning")}</span>
            </span>
          ) : null}
        </div>

        {/* Bottom-left hover inspector / status hint */}
        <div className="pointer-events-none absolute right-2 bottom-2 left-2 z-10 flex items-center justify-between gap-2">
          {hovered ? (
            <div className="inline-flex max-w-full items-center gap-1.5 truncate rounded-[3px] border border-border/80 bg-panel/92 px-2 py-1 text-[10px] shadow-xs backdrop-blur-xs">
              <span className="shrink-0 font-mono font-semibold text-foreground">
                {hovered.code}
              </span>
              {hovered.name ? (
                <span className="truncate text-muted-foreground">
                  {hovered.name}
                </span>
              ) : null}
              <span className="shrink-0 font-mono text-[9px] text-dim">
                {hovered.sourceName} · {formatCoord(hovered.lat, hovered.lon)}
              </span>
            </div>
          ) : zoomTooWide ? (
            <div className="rounded-[3px] border border-amber-500/40 bg-panel/90 px-2 py-0.5 text-[10px] text-amber-400 backdrop-blur-xs">
              {t("history.map_zoom_in_hint")}
            </div>
          ) : probedOnce && !probing && points.length === 0 ? (
            <div className="rounded-[3px] border border-border/60 bg-panel/90 px-2 py-0.5 text-[10px] text-amber-400 backdrop-blur-xs">
              {t("history.map_scan_none")}
            </div>
          ) : (
            <div className="rounded-[3px] border border-border/60 bg-panel/80 px-2 py-0.5 text-[10px] text-dim backdrop-blur-xs">
              {boxMode
                ? t("history.map_hint_box")
                : t("history.map_hint_click")}
            </div>
          )}
        </div>
      </div>

      {/* Selected stations chip bar */}
      {selectedChips.length > 0 ? (
        <div className="flex max-h-16 flex-wrap gap-1 overflow-y-auto pt-0.5">
          {selectedChips.map((chip) => (
            <button
              key={chip.key}
              type="button"
              data-ui="control"
              onClick={() => onToggleStation(chip.key)}
              className="inline-flex cursor-pointer items-center gap-1 rounded-[3px] border border-accent/45 bg-accent/12 px-1.5 py-0.5 font-mono text-[10px] text-foreground transition-colors hover:border-danger/50 hover:bg-danger/10"
            >
              <span>{chip.code}</span>
              <XIcon className="size-2.5 text-muted-foreground" />
            </button>
          ))}
        </div>
      ) : null}
    </div>
  )
}
