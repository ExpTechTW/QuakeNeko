import { useEffect, useMemo, useRef, useState, type ReactNode } from "react"
import { ContextMenu } from "@base-ui/react/context-menu"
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

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { useTheme } from "@/components/theme-provider.tsx"
import type { Station } from "@/engine/client.ts"
import { reportToEngine } from "@/engine/report.ts"
import { fixed, localStamp, magnitudeText } from "@/event/format.ts"
import { fill } from "@/i18n/index.ts"
import { magnitudeBadge, placeText, statusChip } from "@/monitor/format.ts"
import { MENU_POPUP } from "@/shell/menu.ts"
import { StationMenuItems } from "@/shell/StationMenu.tsx"
import {
  useActions,
  useAppMode,
  useEventActions,
  useLocale,
  useSessionSelector,
  useWorkspace,
} from "@/state/provider.tsx"
import type { MapBase } from "@/state/workspace.ts"
import { cn } from "cn"
import {
  arrivalCirclesCollection,
  autoCollection,
  catalogCollection,
  eventCollection,
  eventFocus,
  FIT_START,
  fitTrigger,
  FOCUS_MIN_KM,
  focusBounds,
  locateStations,
  magnitudeStations,
  shownStations,
  starPoints,
  stationBounds,
  stationClickChannels,
  stationCollection,
  stationTip,
  workspaceCollection,
  type AutoCollection,
  type Bounds,
  type CatalogCollection,
  type CircleCollection,
  type EventCollection,
  type StationCollection,
  type WorkspaceCollection,
} from "./overlay.ts"
import {
  mapStyle,
  ORIGIN_STAR,
  OVERLAY_COLORS,
  type MapTheme,
} from "./style.ts"

const BASES: MapBase[] = ["standard", "terrain", "streets"]
/**
 * Hit-test order: the stations, then the workspace events (the current one
 * first, it is drawn on top), the automatic events and the catalogue.
 */
const HIT_LAYERS = [
  "stations",
  "workspace-current",
  "workspace",
  "auto",
  "catalog",
]
const WORKSPACE_LAYERS = new Set(["workspace-current", "workspace"])
/** The 24 h window of automatic events moves in whole minutes, not every stats tick. */
const AUTO_CLOCK_STEP_S = 60
const FIT_PADDING = 28
const STATIONS_FIT_MAX_ZOOM = 6.8
/** Cap event-mode map auto-fit zoom at 6.8 around the epicentre. */
const EVENT_FIT_MAX_ZOOM = 6.8

declare global {
  interface Window {
    __QN_EXPOSE_MAP?: boolean
    __QN_MAP?: MaplibreMap
  }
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

function reducedMotion(): boolean {
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches
}

interface Overlays {
  catalog: CatalogCollection
  stations: StationCollection
  origin: EventCollection
  circles: CircleCollection
}

function writeSource(
  map: MaplibreMap,
  id: "catalog" | "stations" | "origin" | "auto" | "workspace" | "circles",
  data:
    | CatalogCollection
    | StationCollection
    | EventCollection
    | AutoCollection
    | WorkspaceCollection
    | CircleCollection
) {
  const source = map.getSource(id)
  if (source instanceof GeoJSONSource) {
    void source.setData(data)
  }
}

function writeOverlays(map: MaplibreMap, overlays: Overlays) {
  writeSource(map, "catalog", overlays.catalog)
  writeSource(map, "stations", overlays.stations)
  writeSource(map, "origin", overlays.origin)
  writeSource(map, "circles", overlays.circles)
}

/** Registers the origin star for the `origin` symbol layer (styles drop images). */
function addStar(map: MaplibreMap, theme: MapTheme) {
  if (map.hasImage(ORIGIN_STAR)) {
    map.removeImage(ORIGIN_STAR)
  }
  const ratio = 2
  const size = 22 * ratio
  const canvas = document.createElement("canvas")
  canvas.width = size
  canvas.height = size
  const context = canvas.getContext("2d")
  if (!context) {
    return
  }
  const ink = OVERLAY_COLORS[theme]
  const points = starPoints(
    size / 2,
    size / 2 + ratio,
    size / 2 - 2 * ratio,
    size / 5
  )
  context.beginPath()
  points.forEach(([x, y], index) => {
    if (index === 0) {
      context.moveTo(x, y)
    } else {
      context.lineTo(x, y)
    }
  })
  context.closePath()
  context.fillStyle = ink.accent
  context.fill()
  context.lineWidth = 1.5 * ratio
  context.lineJoin = "round"
  context.strokeStyle = ink.background
  context.stroke()
  map.addImage(ORIGIN_STAR, context.getImageData(0, 0, size, size), {
    pixelRatio: ratio,
  })
}

function placeStationCodes(
  map: MaplibreMap,
  stations: StationCollection,
  theme: MapTheme,
  current: Marker[]
): Marker[] {
  for (const marker of current) {
    marker.remove()
  }
  return stations.features.map((feature) => {
    const code = feature.properties.code
    const el = document.createElement("span")
    el.dataset.stationCode = code
    el.dataset.ui = "label"
    el.textContent = code.split(".").at(-1) ?? code
    el.style.pointerEvents = "none"
    el.style.fontFamily = 'ui-monospace, "SF Mono", Menlo, monospace'
    el.style.fontSize = "10px"
    el.style.lineHeight = "1"
    el.style.whiteSpace = "nowrap"
    const ink = OVERLAY_COLORS[theme]
    const status = feature.properties.status
    el.style.color =
      status === "anomaly"
        ? ink.danger
        : status === "mag"
          ? ink.mag
          : status === "used"
            ? ink.accent
            : ink.muted
    if (status === "mag" || status === "anomaly") {
      el.style.fontWeight = "600"
    } else if (status === "unused") {
      el.style.opacity = "0.7"
    }
    el.style.textShadow = `0 0 2px ${ink.background}, 0 0 2px ${ink.background}, 0 1px 1px ${ink.background}`
    return new Marker({ element: el, anchor: "left", offset: [8, 0] })
      .setLngLat(feature.geometry.coordinates)
      .addTo(map)
  })
}

/**
 * `#n` beside every workspace event, the current one in the accent. Always
 * shown: unlike the station codes it is not tied to 測站代碼. The current one
 * comes last in `workspace`, so its label is on top.
 */
function placeWorkspaceLabels(
  map: MaplibreMap,
  workspace: WorkspaceCollection,
  theme: MapTheme,
  current: Marker[]
): Marker[] {
  for (const marker of current) {
    marker.remove()
  }
  const ink = OVERLAY_COLORS[theme]
  return workspace.features.map((feature) => {
    const { id, label, current: isCurrent, radius } = feature.properties
    const el = document.createElement("span")
    el.dataset.workspaceLabel = id
    el.dataset.current = String(isCurrent)
    el.textContent = label
    el.style.pointerEvents = "none"
    el.style.fontFamily = 'ui-monospace, "SF Mono", Menlo, monospace'
    el.style.fontSize = "11px"
    el.style.fontWeight = isCurrent ? "700" : "500"
    el.style.lineHeight = "1"
    el.style.whiteSpace = "nowrap"
    el.style.color = isCurrent ? ink.accent : ink.muted
    el.style.textShadow = `0 0 2px ${ink.background}, 0 0 2px ${ink.background}, 0 1px 1px ${ink.background}`
    const gap = Math.round(radius * 0.7) + 2
    return new Marker({
      element: el,
      anchor: "bottom-left",
      offset: [gap, -gap],
    })
      .setLngLat(feature.geometry.coordinates)
      .addTo(map)
  })
}

type Hit =
  | { kind: "station"; code: string }
  | { kind: "workspace"; id: string }
  | { kind: "auto"; id: string }
  | { kind: "catalog"; id: string }

/** The topmost station, workspace event, automatic event or catalogue feature under a point. */
function hitAt(map: MaplibreMap, point: PointLike): Hit | null {
  const layers = HIT_LAYERS.filter((id) => map.getLayer(id))
  if (layers.length === 0) {
    return null
  }
  const features = map.queryRenderedFeatures(point, { layers })
  const station = features.find((item) => item.layer.id === "stations")
  const code = station?.properties?.code
  if (typeof code === "string" && code !== "") {
    return { kind: "station", code }
  }
  const mine = features.find((item) => WORKSPACE_LAYERS.has(item.layer.id))
  const mineId = mine?.properties?.id
  if (typeof mineId === "string" && mineId !== "") {
    return { kind: "workspace", id: mineId }
  }
  const automatic = features.find((item) => item.layer.id === "auto")
  const autoId = automatic?.properties?.id
  if (typeof autoId === "string" && autoId !== "") {
    return { kind: "auto", id: autoId }
  }
  const quake = features.find((item) => item.layer.id === "catalog")
  const id = quake?.properties?.id
  if (typeof id === "string" && id !== "") {
    return { kind: "catalog", id }
  }
  return null
}

/**
 * 地圖 (docs/DESIGN.md, "Top pane"): ExpTech basemap with the stations (filled
 * when they have a wave row), the catalogue and the current event. Reads the
 * workspace and session through hooks.
 */
export function MapStage({
  visible,
  toolbarStart = null,
  toolbarEnd = null,
}: {
  visible: boolean
  /** The top pane's tab switch, drawn at the toolbar's left. */
  toolbarStart?: ReactNode
  /** The top pane's collapse control, drawn at the toolbar's right. */
  toolbarEnd?: ReactNode
}) {
  const { t } = useLocale()
  const mode = useAppMode()
  const theme = useMapTheme()
  const { offsetSeconds } = useTimeZone()
  const actions = useActions()
  const events = useEventActions()
  const event = useSessionSelector((state) => state.event)
  const stations = useSessionSelector((state) => state.stations)
  const catalogItems = useSessionSelector((state) => state.catalog?.items)
  const autoItems = useSessionSelector((state) => state.autoEvents)
  const monitorCircles = useSessionSelector((state) => state.monitorCircles)
  const stationQc = useSessionSelector((state) => state.stationQc)
  // During a replay the window follows the replay clock; bucket to whole
  // minutes so 1 Hz stats ticks do not re-render the map.
  const autoClock = useSessionSelector((state) => {
    const c = state.monitor?.replay?.now ?? state.now ?? Number.NaN
    return Number.isFinite(c)
      ? Math.floor(c / AUTO_CLOCK_STEP_S) * AUTO_CLOCK_STEP_S
      : Number.NaN
  })
  const settings = useWorkspace((state) => state.map)
  const rows = useWorkspace((state) => state.rows)
  const focus = useWorkspace((state) => state.mapFocus)
  const hardwareAcceleration = useWorkspace(
    (state) => state.prefs.hardwareAcceleration
  )
  const hardwareAccelRef = useRef(hardwareAcceleration)
  hardwareAccelRef.current = hardwareAcceleration
  const locked = event?.pending != null
  const [hover, setHover] = useState<{ x: number; y: number; hit: Hit } | null>(
    null
  )
  const [legendOpen, setLegendOpen] = useState(false)
  const [menuStation, setMenuStation] = useState<Station | null>(null)
  const containerRef = useRef<HTMLDivElement>(null)
  const mapRef = useRef<MaplibreMap | null>(null)
  const markersRef = useRef<Marker[]>([])
  const workspaceMarkersRef = useRef<Marker[]>([])
  const [mapInstance, setMapInstance] = useState<MaplibreMap | null>(null)

  const byCode = useMemo(() => {
    const found = new Map<string, Station>()
    for (const station of stations) {
      found.set(`${station.id.net}.${station.id.sta}`, station)
    }
    return found
  }, [stations])
  const catalogById = useMemo(
    () => new Map((catalogItems ?? []).map((item) => [item.id, item])),
    [catalogItems]
  )
  const autoById = useMemo(
    () => new Map(autoItems.map((item) => [item.id, item])),
    [autoItems]
  )
  const openedAutoId = event?.auto_id ?? null
  const autoData = useMemo(
    () => autoCollection(autoItems, autoClock, openedAutoId),
    [autoItems, autoClock, openedAutoId]
  )
  const workspaceItems = event?.events
  const currentId = event?.current_id ?? null
  const workspaceById = useMemo(
    () => new Map((workspaceItems ?? []).map((item) => [item.id, item])),
    [workspaceItems]
  )
  const workspaceData = useMemo(
    () => workspaceCollection(workspaceItems ?? [], currentId),
    [workspaceItems, currentId]
  )
  const shown = useMemo(() => shownStations(rows), [rows])
  const loadedId = event?.reference?.catalog_id ?? null
  const origin = event?.origin ?? null
  const reference = event?.reference ?? null
  const locateUsed = useMemo(
    () => locateStations(event, monitorCircles),
    [event, monitorCircles]
  )
  const magUsed = useMemo(
    () => magnitudeStations(event, monitorCircles),
    [event, monitorCircles]
  )
  const hasActiveEvent = locateUsed.size > 0 || magUsed.size > 0
  const stationData = useMemo(
    () => stationCollection(stations, shown, magUsed, locateUsed, stationQc),
    [stations, shown, magUsed, locateUsed, stationQc]
  )
  const catalogData = useMemo(
    () =>
      catalogCollection(
        settings.showCatalog ? (catalogItems ?? []) : [],
        loadedId
      ),
    [catalogItems, loadedId, settings.showCatalog]
  )
  const originData = useMemo(
    () => eventCollection({ origin, reference }),
    [origin, reference]
  )
  const circlesData = useMemo(
    () =>
      arrivalCirclesCollection(
        origin,
        byCode,
        monitorCircles,
        settings.showCircles
      ),
    [origin, byCode, monitorCircles, settings.showCircles]
  )
  const overlays = useMemo<Overlays>(
    () => ({
      stations: stationData,
      catalog: catalogData,
      origin: originData,
      circles: circlesData,
    }),
    [stationData, catalogData, originData, circlesData]
  )
  const target = useMemo(
    () => eventFocus({ origin, reference }),
    [origin, reference]
  )
  const resolvedStyle = useMemo(
    () => mapStyle(settings.base, theme),
    [settings.base, theme]
  )

  const overlaysRef = useRef(overlays)
  const autoRef = useRef(autoData)
  autoRef.current = autoData
  const workspaceRef = useRef(workspaceData)
  workspaceRef.current = workspaceData
  const themeRef = useRef(theme)
  const labelsRef = useRef(settings.showLabels)
  const styleKey = useRef(`${settings.base}:${theme}`)
  const styleRef = useRef(resolvedStyle)
  const clickRef = useRef<(hit: Hit) => void>(() => {})
  overlaysRef.current = overlays
  themeRef.current = theme
  labelsRef.current = settings.showLabels
  styleRef.current = resolvedStyle
  clickRef.current = (hit) => {
    if (hit.kind === "station") {
      const station = byCode.get(hit.code)
      if (station) {
        actions.toggleRows(stationClickChannels(station))
      }
      return
    }
    if (hit.kind === "workspace") {
      // The current event is already current: nothing to do. While a job
      // runs the engine refuses switching; opening (below) cancels the job.
      if (hit.id !== currentId && !locked) {
        events.command({ type: "select_event", id: hit.id })
      }
      return
    }
    if (hit.kind === "auto") {
      events.open({ kind: "open_auto_event", id: hit.id })
      return
    }
    events.open({ kind: "load_catalog_event", id: hit.id })
  }

  function placeCodes(map: MaplibreMap) {
    markersRef.current = labelsRef.current
      ? placeStationCodes(
          map,
          overlaysRef.current.stations,
          themeRef.current,
          markersRef.current
        )
      : placeStationCodes(
          map,
          { type: "FeatureCollection", features: [] },
          themeRef.current,
          markersRef.current
        )
  }
  const placeCodesRef = useRef(placeCodes)
  placeCodesRef.current = placeCodes

  function showWorkspace(map: MaplibreMap) {
    writeSource(map, "workspace", workspaceRef.current)
    workspaceMarkersRef.current = placeWorkspaceLabels(
      map,
      workspaceRef.current,
      themeRef.current,
      workspaceMarkersRef.current
    )
  }
  const showWorkspaceRef = useRef(showWorkspace)
  showWorkspaceRef.current = showWorkspace

  useEffect(() => {
    const container = containerRef.current
    if (!container) {
      return undefined
    }
    const map = new MaplibreMap({
      container,
      style: styleRef.current,
      center: [121.0, 23.65],
      zoom: 6.5,
      attributionControl: false,
      maplibreLogo: false,
      dragRotate: false,
      pitchWithRotate: false,
      maxPitch: 0,
      fadeDuration: 0,
      localIdeographFontFamily:
        '-apple-system, "PingFang TC", "Noto Sans TC", sans-serif',
      canvasContextAttributes: {
        powerPreference: hardwareAccelRef.current
          ? "high-performance"
          : "low-power",
      },
    })
    map.touchZoomRotate.disableRotation()
    mapRef.current = map
    if (window.__QN_EXPOSE_MAP) {
      window.__QN_MAP = map
    }
    const restore = () => {
      addStar(map, themeRef.current)
      writeOverlays(map, overlaysRef.current)
      writeSource(map, "auto", autoRef.current)
      showWorkspaceRef.current(map)
      placeCodesRef.current(map)
    }
    map.on("style.load", restore)
    map.on("styleimagemissing", (missing) => {
      if (missing.id === ORIGIN_STAR) {
        addStar(map, themeRef.current)
      }
    })
    let hadHover = false
    map.on("mousemove", (move: MapMouseEvent) => {
      const hit = hitAt(map, move.point)
      if (!hit) {
        if (hadHover) {
          hadHover = false
          map.getCanvas().style.cursor = ""
          setHover(null)
        }
        return
      }
      hadHover = true
      map.getCanvas().style.cursor = "pointer"
      setHover({ x: move.point.x, y: move.point.y, hit })
    })
    map.on("mouseout", () => {
      if (hadHover) {
        hadHover = false
        map.getCanvas().style.cursor = ""
        setHover(null)
      }
    })
    map.on("click", (click: MapMouseEvent) => {
      const hit = hitAt(map, click.point)
      if (hit) {
        clickRef.current(hit)
      }
    })
    map.on("error", (failure) => {
      const error = failure.error
      const message = error instanceof Error ? error.message : String(error)
      if (/ajax|fetch|tile|glyph|pbf|png|failed|network|404/i.test(message)) {
        return
      }
      reportToEngine("error", message)
    })
    setMapInstance(map)
    return () => {
      mapRef.current = null
      if (window.__QN_MAP === map) {
        delete window.__QN_MAP
      }
      for (const marker of [
        ...markersRef.current,
        ...workspaceMarkersRef.current,
      ]) {
        marker.remove()
      }
      markersRef.current = []
      workspaceMarkersRef.current = []
      map.remove()
      setMapInstance(null)
    }
  }, [])

  useEffect(() => {
    const map = mapRef.current
    if (!map) {
      return
    }
    const key = `${settings.base}:${theme}`
    if (styleKey.current === key) {
      return
    }
    styleKey.current = key
    setHover(null)
    map.setStyle(resolvedStyle, { diff: false })
  }, [settings.base, theme, resolvedStyle, mapInstance])

  useEffect(() => {
    const map = mapRef.current
    if (!map) {
      return
    }
    writeSource(map, "stations", stationData)
    placeCodesRef.current(map)
  }, [stationData, settings.showLabels, theme, mapInstance])

  useEffect(() => {
    const map = mapRef.current
    if (map) {
      writeSource(map, "catalog", catalogData)
    }
  }, [catalogData, mapInstance])

  useEffect(() => {
    const map = mapRef.current
    if (map) {
      writeSource(map, "origin", originData)
    }
  }, [originData, mapInstance])

  useEffect(() => {
    const map = mapRef.current
    if (map) {
      writeSource(map, "circles", circlesData)
    }
  }, [circlesData, mapInstance])

  useEffect(() => {
    const map = mapRef.current
    if (map) {
      writeSource(map, "auto", autoData)
    }
  }, [autoData, mapInstance])

  useEffect(() => {
    const map = mapRef.current
    if (map) {
      showWorkspaceRef.current(map)
    }
  }, [workspaceData, theme, mapInstance])

  useEffect(() => {
    if (!visible) {
      return undefined
    }
    const map = mapRef.current
    if (!map) {
      return undefined
    }
    map.resize()
    const id = requestAnimationFrame(() => {
      map.resize()
    })
    return () => cancelAnimationFrame(id)
  }, [visible, mapInstance])

  function fit(bounds: Bounds | null, maxZoom = STATIONS_FIT_MAX_ZOOM) {
    const map = mapRef.current
    if (!map || !bounds) {
      return
    }
    map.resize()
    map.fitBounds(bounds, {
      padding: FIT_PADDING,
      maxZoom,
      duration: reducedMotion() ? 0 : 400,
    })
  }

  const eventBounds = useMemo<Bounds | null>(
    () => (target ? focusBounds(target) : null),
    [target]
  )

  const allStations = useMemo(() => stationBounds(stations), [stations])
  const latestAutoBounds = useMemo<Bounds | null>(() => {
    const latest =
      autoItems.find(
        (item) =>
          item.status !== "withdrawn" &&
          Number.isFinite(item.origin.lat) &&
          Number.isFinite(item.origin.lon)
      ) ??
      autoItems.find(
        (item) =>
          Number.isFinite(item.origin.lat) && Number.isFinite(item.origin.lon)
      )
    if (!latest) {
      return null
    }
    return focusBounds({
      lat: latest.origin.lat,
      lon: latest.origin.lon,
      radiusKm: FOCUS_MIN_KM,
    })
  }, [autoItems])

  // Fit whenever switching to another event, loading a catalogue event, or
  // when an origin first appears; on exiting an event, focus back to the
  // latest automatic event (or all stations when none exist). A hidden map
  // waits until it is visible.
  const fitMemo = useRef(FIT_START)
  const pendingFit = useRef<"none" | "event" | "latest">("none")
  const fitRef = useRef(fit)
  fitRef.current = fit
  const eventId = event?.current_id ?? null
  const autoId = event?.auto_id ?? null
  const eventPath = event?.path ?? null
  useEffect(() => {
    const step = fitTrigger(fitMemo.current, {
      origin,
      reference,
      current_id: eventId,
      auto_id: autoId,
      path: eventPath,
    })
    fitMemo.current = step.memo
    if (step.fit) {
      pendingFit.current = "event"
    } else if (step.exited) {
      pendingFit.current = "latest"
    }
    if (!visible || !mapInstance) {
      return
    }
    if (pendingFit.current === "event" && eventBounds) {
      pendingFit.current = "none"
      fitRef.current(eventBounds, EVENT_FIT_MAX_ZOOM)
    } else if (pendingFit.current === "latest") {
      const targetBounds = latestAutoBounds ?? allStations
      if (targetBounds) {
        pendingFit.current = "none"
        fitRef.current(
          targetBounds,
          latestAutoBounds ? EVENT_FIT_MAX_ZOOM : STATIONS_FIT_MAX_ZOOM
        )
      }
    }
  }, [
    origin,
    reference,
    eventId,
    autoId,
    eventPath,
    eventBounds,
    latestAutoBounds,
    allStations,
    visible,
    mapInstance,
  ])

  const focusSeq = focus?.seq ?? 0
  const focusRef = useRef(focus)
  focusRef.current = focus
  const visibleRef = useRef(visible)
  visibleRef.current = visible
  const defaultFocusRef = useRef<{ bounds: Bounds | null; maxZoom: number }>({
    bounds: null,
    maxZoom: STATIONS_FIT_MAX_ZOOM,
  })
  defaultFocusRef.current = eventBounds
    ? { bounds: eventBounds, maxZoom: EVENT_FIT_MAX_ZOOM }
    : latestAutoBounds
      ? { bounds: latestAutoBounds, maxZoom: EVENT_FIT_MAX_ZOOM }
      : { bounds: allStations, maxZoom: STATIONS_FIT_MAX_ZOOM }
  useEffect(() => {
    const map = mapRef.current
    const wanted = focusRef.current
    if (!map || !wanted || focusSeq === 0) {
      return
    }
    if ("reset" in wanted) {
      const target = defaultFocusRef.current
      if (!target.bounds) {
        return
      }
      if (visibleRef.current) {
        fitRef.current(target.bounds, target.maxZoom)
      } else {
        map.fitBounds(target.bounds, {
          padding: FIT_PADDING,
          maxZoom: target.maxZoom,
          duration: 0,
        })
      }
      return
    }
    map.flyTo({
      center: [wanted.lon, wanted.lat],
      zoom: Math.min(EVENT_FIT_MAX_ZOOM, Math.max(map.getZoom(), 6.8)),
      duration: !visibleRef.current || reducedMotion() ? 0 : 600,
    })
  }, [focusSeq, mapInstance])

  const hoverStation =
    hover?.hit.kind === "station" ? byCode.get(hover.hit.code) : undefined
  const hoverQuake =
    hover?.hit.kind === "catalog" ? catalogById.get(hover.hit.id) : undefined
  const hoverAuto =
    hover?.hit.kind === "auto" ? autoById.get(hover.hit.id) : undefined
  const hoverChip = hoverAuto ? statusChip(hoverAuto) : null
  const hoverWorkspace =
    hover?.hit.kind === "workspace"
      ? workspaceById.get(hover.hit.id)
      : undefined
  const tip = hoverStation ? stationTip(hoverStation) : null

  return (
    <div className="flex h-full min-h-0 w-full flex-col" data-map>
      <div className="flex min-h-[30px] shrink-0 flex-wrap items-center gap-x-1 gap-y-1 border-b bg-panel px-2 py-1">
        {toolbarStart}
        <div
          role="group"
          aria-label={t("map.base")}
          title={t("map.base")}
          className="flex shrink-0 items-center rounded-[3px] border p-px"
        >
          {BASES.map((item) => (
            <Button
              key={item}
              data-ui="control"
              data-base={item}
              size="xs"
              variant={settings.base === item ? "secondary" : "ghost"}
              aria-pressed={settings.base === item}
              className="h-5"
              onClick={() => actions.setMap({ base: item })}
            >
              {t(`map.base_${item}`)}
            </Button>
          ))}
        </div>
        <span
          title={allStations ? t("map.fit_stations_tip") : t("map.no_stations")}
        >
          <Button
            data-ui="control"
            data-map-fit="stations"
            size="xs"
            variant="ghost"
            disabled={!allStations}
            onClick={() => fit(allStations)}
          >
            {t("map.fit_stations")}
          </Button>
        </span>
        <span title={target ? t("map.fit_event_tip") : t("map.no_event")}>
          <Button
            data-ui="control"
            data-map-fit="event"
            size="xs"
            variant="ghost"
            disabled={!target}
            onClick={() => fit(eventBounds, EVENT_FIT_MAX_ZOOM)}
          >
            {t("map.fit_event")}
          </Button>
        </span>
        <Toggle
          data="circles"
          checked={settings.showCircles}
          label={t("map.show_circles")}
          onChange={(showCircles) => actions.setMap({ showCircles })}
        />
        {mode === "live" ? (
          <Toggle
            data="catalog"
            checked={settings.showCatalog}
            label={t("map.show_catalog")}
            onChange={(showCatalog) => actions.setMap({ showCatalog })}
          />
        ) : null}
        <Toggle
          data="labels"
          checked={settings.showLabels}
          label={t("map.show_labels")}
          onChange={(showLabels) => actions.setMap({ showLabels })}
        />
        {toolbarEnd ? (
          <>
            <div className="min-w-0 flex-1" />
            {toolbarEnd}
          </>
        ) : null}
      </div>
      <ContextMenu.Root>
        <ContextMenu.Trigger
          className="relative min-h-0 w-full flex-1"
          onContextMenu={(menu) => {
            const map = mapRef.current
            const rect = containerRef.current?.getBoundingClientRect()
            const hit =
              map && rect
                ? hitAt(map, [
                    menu.clientX - rect.left,
                    menu.clientY - rect.top,
                  ])
                : null
            const station =
              hit?.kind === "station" ? byCode.get(hit.code) : undefined
            if (!station) {
              menu.preventDefault()
              menu.preventBaseUIHandler()
              return
            }
            setHover(null)
            setMenuStation(station)
          }}
        >
          <div className="absolute inset-0">
            <div ref={containerRef} className="h-full w-full" />
          </div>
          {hover && (tip || hoverWorkspace || hoverQuake || hoverAuto) ? (
            <div
              role="tooltip"
              data-map-tip={hover.hit.kind}
              className="pointer-events-none absolute z-10 flex max-w-72 flex-col gap-0.5 rounded-[3px] border bg-popover px-2 py-1 break-words text-popover-foreground shadow-[0_8px_24px_rgb(0_0_0/0.35)]"
              style={mapTipStyle(
                hover.x,
                hover.y,
                containerRef.current?.clientWidth ?? 0,
                containerRef.current?.clientHeight ?? 0
              )}
            >
              {tip ? (
                <>
                  <span>
                    <span className="font-mono">{tip.code}</span>
                    {tip.name ? (
                      <span className="text-muted-foreground"> {tip.name}</span>
                    ) : null}
                  </span>
                  {stationQc[tip.code] ? (
                    <span className="text-[11px] font-medium text-danger">
                      {t("map.station_anomaly")}
                      {" · "}
                      {t(`qc.reason_${stationQc[tip.code]}`)}
                    </span>
                  ) : magUsed.has(tip.code) ? (
                    <span className="text-[11px] font-medium text-live">
                      {t("map.station_mag_used")}
                    </span>
                  ) : locateUsed.has(tip.code) ? (
                    <span className="text-[11px] font-medium text-accent">
                      {t("map.station_locate_used")}
                    </span>
                  ) : hasActiveEvent ? (
                    <span className="text-[11px] text-muted-foreground">
                      {t("map.station_unused")}
                    </span>
                  ) : null}
                  <span className="font-mono text-muted-foreground">
                    {tip.channels || t("map.no_channels")}
                  </span>
                  <span className="text-[11px] text-dim">
                    {t("map.station_hint")}
                  </span>
                </>
              ) : hoverWorkspace ? (
                <>
                  <span className="font-mono">
                    #{hoverWorkspace.number} ·{" "}
                    {localStamp(hoverWorkspace.time, offsetSeconds)} ·{" "}
                    {magnitudeBadge(hoverWorkspace)} ·{" "}
                    {fill(t("eventpanel.depth"), {
                      km: fixed(hoverWorkspace.depth_km, 1),
                    })}
                  </span>
                  {hoverWorkspace.id === currentId ? (
                    <span className="text-[11px] text-accent">
                      {t("map.workspace_current")}
                    </span>
                  ) : (
                    <span
                      data-busy-reason={locked ? "" : undefined}
                      className={cn(
                        "text-[11px]",
                        locked ? "text-danger" : "text-dim"
                      )}
                    >
                      {locked ? t("events.busy") : t("map.workspace_hint")}
                    </span>
                  )}
                </>
              ) : hoverAuto && hoverChip ? (
                <>
                  <span className="font-mono">
                    {magnitudeBadge(hoverAuto)} ·{" "}
                    {localStamp(hoverAuto.origin.time, offsetSeconds)}
                  </span>
                  <span className="text-muted-foreground">
                    {placeText(hoverAuto)} ·{" "}
                    {fill(t(hoverChip.key), hoverChip.args)}
                  </span>
                  <span className="text-[11px] text-dim">
                    {t("map.auto_hint")}
                  </span>
                </>
              ) : hoverQuake ? (
                <>
                  <span>
                    <span className="font-mono">
                      {magnitudeText(hoverQuake.magnitude)} ·{" "}
                      {localStamp(hoverQuake.time, offsetSeconds)}
                    </span>
                  </span>
                  <span className="text-muted-foreground">
                    {hoverQuake.place}
                  </span>
                  <span className="text-[11px] text-dim">
                    {t("map.catalog_hint")}
                  </span>
                </>
              ) : null}
            </div>
          ) : null}
          <div
            data-map-legend
            className="absolute bottom-1.5 left-1.5 z-[5] flex flex-col items-start gap-1"
            onPointerDown={(e) => e.stopPropagation()}
            onClick={(e) => e.stopPropagation()}
          >
            {legendOpen ? (
              <div className="flex flex-col gap-1 rounded-[3px] border bg-popover/90 px-2 py-1.5 text-[11px] text-popover-foreground backdrop-blur-xs">
                <span className="flex items-center gap-1.5">
                  <span
                    className="inline-block size-2.5 rounded-full ring-2 ring-live/50"
                    style={{ backgroundColor: OVERLAY_COLORS[theme].mag }}
                  />
                  {t("map.legend_station_mag")}
                </span>
                <span className="flex items-center gap-1.5">
                  <span className="inline-block size-2 rounded-full bg-accent" />
                  {hasActiveEvent
                    ? t("map.legend_station_used")
                    : t("map.legend_station")}
                </span>
                <span className="flex items-center gap-1.5">
                  <span
                    className="inline-block size-2 rounded-full opacity-65"
                    style={{ backgroundColor: OVERLAY_COLORS[theme].unused }}
                  />
                  {t("map.legend_station_unused")}
                </span>
                <span className="flex items-center gap-1.5">
                  <span
                    className="inline-block size-2.5 rounded-full ring-2 ring-danger/50"
                    style={{ backgroundColor: OVERLAY_COLORS[theme].danger }}
                  />
                  {t("map.legend_station_anomaly")}
                </span>
                <span className="flex items-center gap-1.5">
                  <span className="inline-block text-[11px] leading-none text-accent">
                    ★
                  </span>
                  {t("map.legend_event")}
                </span>
                <span className="flex items-center gap-1.5">
                  <span className="inline-block size-2 rounded-full border border-accent bg-accent/25" />
                  {t("map.legend_auto")}
                </span>
                <span className="flex items-center gap-1.5">
                  <span className="inline-block size-2 rounded-full border border-muted-foreground/70 bg-muted-foreground/30" />
                  {t("map.legend_catalog")}
                </span>
                <span className="flex items-center gap-1.5">
                  <span
                    className="inline-block h-0 w-3 border-t-[1.5px]"
                    style={{ borderColor: OVERLAY_COLORS[theme].circleP }}
                  />
                  {t("map.legend_circle_p")}
                </span>
                <span className="flex items-center gap-1.5">
                  <span
                    className="inline-block h-0 w-3 border-t-[1.5px] border-dashed"
                    style={{ borderColor: OVERLAY_COLORS[theme].circleS }}
                  />
                  {t("map.legend_circle_s")}
                </span>
              </div>
            ) : null}
            <button
              type="button"
              data-ui="control"
              data-map-legend-toggle
              aria-expanded={legendOpen}
              className="rounded-[3px] border bg-popover/85 px-1.5 py-0.5 text-[10px] text-muted-foreground backdrop-blur-xs hover:bg-raised hover:text-foreground"
              onClick={() => setLegendOpen((open) => !open)}
            >
              {t("map.legend")}
            </button>
          </div>
        </ContextMenu.Trigger>
        <ContextMenu.Portal>
          <ContextMenu.Positioner className="z-50">
            <ContextMenu.Popup data-station-menu className={MENU_POPUP}>
              {menuStation ? <StationMenuItems station={menuStation} /> : null}
            </ContextMenu.Popup>
          </ContextMenu.Positioner>
        </ContextMenu.Portal>
      </ContextMenu.Root>
    </div>
  )
}

function mapTipStyle(
  x: number,
  y: number,
  width: number,
  height: number
): { left?: number; right?: number; top?: number; bottom?: number } {
  const gap = 12
  const flipX = width > 0 && x > width - 220
  const flipY = height > 0 && y > height - 84
  return {
    ...(flipX ? { right: Math.max(4, width - x + gap) } : { left: x + gap }),
    ...(flipY ? { bottom: Math.max(4, height - y + gap) } : { top: y + gap }),
  }
}

function Toggle({
  data,
  checked,
  label,
  onChange,
}: {
  data: string
  checked: boolean
  label: string
  onChange: (checked: boolean) => void
}) {
  return (
    <label
      data-ui="control"
      className="flex h-[22px] shrink-0 items-center gap-1 px-1 whitespace-nowrap text-muted-foreground"
    >
      <input
        type="checkbox"
        data-map-toggle={data}
        className="size-3 accent-[var(--accent)]"
        checked={checked}
        onChange={(change) => onChange(change.target.checked)}
      />
      {label}
    </label>
  )
}
