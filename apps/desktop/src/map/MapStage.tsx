import { useEffect, useMemo, useRef, useState, type ReactNode } from "react"
import { ContextMenu } from "@base-ui/react/context-menu"
import {
  GeoJSONSource,
  Map as MaplibreMap,
  Marker,
  setWorkerUrl,
  type MapMouseEvent,
  type PaddingOptions,
  type PointLike,
} from "maplibre-gl"
import maplibreWorkerUrl from "maplibre-gl/dist/maplibre-gl-worker.mjs?url"
import "maplibre-gl/dist/maplibre-gl.css"

setWorkerUrl(maplibreWorkerUrl)

import { StatusIcon } from "@/components/StatusIcon.tsx"
import { Button } from "@/components/ui/button.tsx"
import { FOCUS_RING } from "@/components/ui/focus-ring.ts"
import { Segmented, SegmentedItem } from "@/components/ui/segmented.tsx"
import { useResolvedTheme } from "@/components/theme-provider.tsx"
import { useTimeZone } from "@/components/timezone-provider.tsx"
import {
  INTENSITY_WINDOW_TOO_LONG,
  type IntensityScaleId,
  type MapMode,
  type Station,
  type StationIntensity,
} from "@/engine/client.ts"
import { reportToEngine } from "@/engine/report.ts"
import { fill } from "@/i18n/index.ts"
import { STATUS_LEVEL_STYLE } from "@/lib/status.ts"
import { canvasFont, uiFontPx, uiFontVar } from "@/lib/uiFont.ts"
import { MENU_POPUP } from "@/shell/menu.ts"
import { StationMenuItems } from "@/shell/StationMenu.tsx"
import { HEALTH_LEVELS, healthByStation } from "@/shell/stationHealth.ts"
import {
  useActions,
  useAppMode,
  useEventActions,
  useLocale,
  useSessionSelector,
  useWorkspace,
} from "@/state/provider.tsx"
import { useGeneral, useSection } from "@/state/config.ts"
import { usePrefsActions } from "@/state/prefs.ts"
import type { MapBase } from "@/state/workspace.ts"
import { formatClock } from "@/wave/interact.ts"
import { cn } from "cn"
import {
  INTENSITY_SCALES,
  intensityFrame,
  intensityPoints,
  overlaysForMode,
  SCALE_LABEL_KEYS,
} from "./intensity.ts"
import { IntensityLegend } from "./IntensityLegend.tsx"
import { IntensityMarkers } from "./intensityMarkers.ts"
import { useIntensityMap } from "./useIntensityMap.ts"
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
  workspaceCollection,
  type AutoCollection,
  type Bounds,
  type CatalogCollection,
  type CircleCollection,
  type EventCollection,
  type StationCollection,
  type WorkspaceCollection,
} from "./overlay.ts"
import { MapTip, type Hit, type SetHover } from "./MapTip.tsx"
import {
  mapStyle,
  ORIGIN_STAR,
  OVERLAY_COLORS,
  type MapTheme,
} from "./style.ts"

const BASES: MapBase[] = ["standard", "terrain", "streets"]
const MODES: MapMode[] = ["locate", "intensity"]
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

/**
 * What a fit frames: every station (全部測站, and the fallback when there is
 * no event to show), or an event's epicentre (the current event's, or the
 * latest automatic one's).
 */
type FitKind = "stations" | "event"

declare global {
  interface Window {
    __QN_EXPOSE_MAP?: boolean
    __QN_MAP?: MaplibreMap
  }
}

function reducedMotion(): boolean {
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches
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

type SourceId = Parameters<typeof writeSource>[1]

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

type CodeFeature = StationCollection["features"][number]

/** One station-code label and what it was drawn from. */
interface CodeLabel {
  code: string
  status: CodeFeature["properties"]["status"]
  lng: number
  lat: number
  el: HTMLSpanElement
  /** The transform last written, to skip writing the same one. */
  transform: string
}

/** The code's left edge sits this far right of its dot, centred on it. */
const CODE_OFFSET_PX = 8
/** The codes' font family; their size is the `micro` type size. */
const CODE_FONT_FAMILY = 'ui-monospace, "SF Mono", Menlo, monospace'
/**
 * A monospace cell's advance in em, for measuring a code where the page has
 * no canvas to measure it with: SF Mono (`ui-monospace` on macOS) draws
 * about 0.62 em, Menlo 0.6 em; the wider one keeps the codes on the map.
 */
const MONO_ADVANCE_EM = 0.62

/** The text drawn for a station code: the station part of `NET.STA`. */
function codeText(code: string): string {
  return code.split(".").at(-1) ?? code
}

/** The codes of the magnitude stations and the excluded ones are bold. */
function codeWeight(status: CodeFeature["properties"]["status"]): number {
  return status === "mag" || status === "anomaly" ? 600 : 400
}

let measureContext: CanvasRenderingContext2D | null | undefined

/**
 * The widest of these station codes as the code labels draw it, in CSS px:
 * measured in the labels' own font (family, the `micro` size now, weight).
 */
function widestCodePx(features: readonly CodeFeature[]): number {
  if (measureContext === undefined) {
    measureContext = document.createElement("canvas").getContext("2d")
  }
  const context = measureContext
  let widest = 0
  for (const feature of features) {
    const text = codeText(feature.properties.code)
    let width: number
    if (context) {
      context.font = canvasFont(
        "micro",
        CODE_FONT_FAMILY,
        codeWeight(feature.properties.status)
      )
      width = context.measureText(text).width
    } else {
      width = text.length * MONO_ADVANCE_EM * uiFontPx("micro")
    }
    widest = Math.max(widest, width)
  }
  return widest
}

/**
 * The padding of a fit to every station while the codes are drawn: each code
 * hangs CODE_OFFSET_PX right of its dot, so the right side also leaves room
 * for that offset and the widest code, and the easternmost codes stay wholly
 * on the map. A code is centred on its dot's height and starts right of it,
 * so the top, bottom and left keep the flat padding.
 */
function codesFitPadding(features: readonly CodeFeature[]): PaddingOptions {
  return {
    top: FIT_PADDING,
    bottom: FIT_PADDING,
    left: FIT_PADDING,
    right: FIT_PADDING + CODE_OFFSET_PX + Math.ceil(widestCodePx(features)),
  }
}

function codeLabel(feature: CodeFeature, theme: MapTheme): CodeLabel {
  const code = feature.properties.code
  const el = document.createElement("span")
  el.dataset.stationCode = code
  el.dataset.ui = "label"
  el.textContent = codeText(code)
  el.style.position = "absolute"
  el.style.left = "0"
  el.style.top = "0"
  el.style.pointerEvents = "none"
  el.style.fontFamily = CODE_FONT_FAMILY
  el.style.fontSize = uiFontVar("micro")
  el.style.lineHeight = "1"
  el.style.whiteSpace = "nowrap"
  const ink = OVERLAY_COLORS[theme]
  const status = feature.properties.status
  // The codes follow the event's use: excluded in the danger token, used
  // (or shown, with no event) in the accent, the rest muted.
  el.style.color =
    status === "anomaly"
      ? ink.danger
      : status === "mag" || status === "used"
        ? ink.accent
        : ink.muted
  const weight = codeWeight(status)
  if (weight !== 400) {
    el.style.fontWeight = String(weight)
  }
  el.style.textShadow = `0 0 2px ${ink.background}, 0 0 2px ${ink.background}, 0 1px 1px ${ink.background}`
  const [lng, lat] = feature.geometry.coordinates
  return { code, status, lng, lat, el, transform: "" }
}

/**
 * The station codes beside the dots, in one overlay layer over the canvas
 * rather than a MapLibre `Marker` (its own compositing layer and five
 * listeners) per code. One `move` listener places them all: unrounded while
 * the map moves, on whole pixels once it stops, as a `Marker` does. Labels
 * whose code, status, place and theme are unchanged keep their node; the
 * layer's children stay in feature order (the stacking).
 */
class StationCodes {
  private labels: CodeLabel[] = []
  private theme: MapTheme | null = null
  private map: MaplibreMap | null = null
  private readonly layer = document.createElement("div")
  private readonly onMove = () => this.place(false)
  private readonly onMoveEnd = () => this.place(true)

  constructor() {
    this.layer.dataset.stationCodes = ""
    this.layer.style.position = "absolute"
    this.layer.style.left = "0"
    this.layer.style.top = "0"
    this.layer.style.pointerEvents = "none"
  }

  update(map: MaplibreMap, stations: StationCollection, theme: MapTheme) {
    this.attach(map)
    const features = stations.features
    const previous = new Map<string, CodeLabel>()
    if (theme === this.theme) {
      for (const label of this.labels) {
        previous.set(label.code, label)
      }
    }
    const next = features.map((feature) => {
      const { code, status } = feature.properties
      const [lng, lat] = feature.geometry.coordinates
      const label = previous.get(code)
      if (
        label &&
        label.status === status &&
        label.lng === lng &&
        label.lat === lat
      ) {
        previous.delete(code)
        return label
      }
      return codeLabel(feature, theme)
    })
    const keep = new Set(next)
    for (const label of this.labels) {
      if (!keep.has(label)) {
        label.el.remove()
      }
    }
    next.forEach((label, index) => {
      const at = this.layer.children[index]
      if (at !== label.el) {
        this.layer.insertBefore(label.el, at ?? null)
      }
    })
    this.labels = next
    this.theme = theme
    this.place(true)
  }

  clear() {
    for (const label of this.labels) {
      label.el.remove()
    }
    this.labels = []
    if (this.map) {
      this.map.off("move", this.onMove)
      this.map.off("moveend", this.onMoveEnd)
      this.map = null
    }
    this.layer.remove()
  }

  private attach(map: MaplibreMap) {
    if (this.map === map) {
      return
    }
    this.clear()
    this.map = map
    map.getCanvasContainer().append(this.layer)
    map.on("move", this.onMove)
    map.on("moveend", this.onMoveEnd)
  }

  private place(round: boolean) {
    const map = this.map
    if (!map) {
      return
    }
    for (const label of this.labels) {
      const at = map.project([label.lng, label.lat])
      const x = round
        ? Math.round(at.x + CODE_OFFSET_PX)
        : at.x + CODE_OFFSET_PX
      const y = round ? Math.round(at.y) : at.y
      const transform = `translate(0,-50%) translate(${x}px, ${y}px)`
      if (label.transform !== transform) {
        label.transform = transform
        label.el.style.transform = transform
      }
    }
  }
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
    el.style.fontSize = uiFontVar("sm")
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
  const { offsetSeconds } = useTimeZone()
  const mode = useAppMode()
  const theme = useResolvedTheme()
  const actions = useActions()
  const events = useEventActions()
  const event = useSessionSelector((state) => state.event)
  const stations = useSessionSelector((state) => state.stations)
  const catalogItems = useSessionSelector((state) => state.catalog?.items)
  const autoItems = useSessionSelector((state) => state.autoEvents)
  const monitorCircles = useSessionSelector((state) => state.monitorCircles)
  const stationQc = useSessionSelector((state) => state.stationQc)
  const channelQc = useSessionSelector((state) => state.channelQc)
  const liveChannels = useSessionSelector((state) => state.liveChannels)
  // During a replay the window follows the replay clock; bucket to whole
  // minutes so 1 Hz stats ticks do not re-render the map.
  const autoClock = useSessionSelector((state) => {
    const c = state.monitor?.replay?.now ?? state.now ?? Number.NaN
    return Number.isFinite(c)
      ? Math.floor(c / AUTO_CLOCK_STEP_S) * AUTO_CLOCK_STEP_S
      : Number.NaN
  })
  // The engine's `map` and `general` sections, the same in every window
  // (docs/STATE.md P18).
  const settings = useSection("map")
  const prefs = usePrefsActions()
  const rows = useWorkspace((state) => state.rows)
  const focus = useWorkspace((state) => state.mapFocus)
  const hardwareAcceleration = useGeneral().hardware_acceleration
  const hardwareAccelRef = useRef(hardwareAcceleration)
  hardwareAccelRef.current = hardwareAcceleration
  const locked = event?.pending != null
  // The tooltip owns the hover state (MapTip); the map's handlers set it here.
  const hoverRef = useRef<SetHover>(() => {})
  const [legendOpen, setLegendOpen] = useState(false)
  // The 震度 legend is the colour key of every mark, so it starts open.
  const [intensityLegendOpen, setIntensityLegendOpen] = useState(true)
  const [menuStation, setMenuStation] = useState<Station | null>(null)
  const containerRef = useRef<HTMLDivElement>(null)
  const mapRef = useRef<MaplibreMap | null>(null)
  const codesRef = useRef(new StationCodes())
  const markersRef = useRef(new IntensityMarkers())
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
  // The ring on each dot: the monitor wall's station health, judged the same
  // way in both windows (a manual window has no live channels to judge).
  const health = useMemo(
    () =>
      healthByStation(stations, {
        liveChannels: mode === "live" ? liveChannels : null,
        stationQc,
        channelQc,
      }),
    [stations, mode, liveChannels, stationQc, channelQc]
  )
  const stationData = useMemo(
    () =>
      stationCollection(
        stations,
        shown,
        magUsed,
        locateUsed,
        stationQc,
        health
      ),
    [stations, shown, magUsed, locateUsed, stationQc, health]
  )
  const catalogData = useMemo(
    () =>
      catalogCollection(
        settings.show_catalog ? (catalogItems ?? []) : [],
        loadedId
      ),
    [catalogItems, loadedId, settings.show_catalog]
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
        settings.show_circles
      ),
    [origin, byCode, monitorCircles, settings.show_circles]
  )
  // 震度 keeps the map clean: every source but the epicentre is drawn empty
  // (overlaysForMode). The toggles shape the data above and are left alone,
  // so 定位 draws exactly what it drew before.
  const intensityMode = settings.mode === "intensity"
  const overlays = useMemo(
    () =>
      overlaysForMode(settings.mode, {
        stations: stationData,
        catalog: catalogData,
        origin: originData,
        circles: circlesData,
        auto: autoData,
        workspace: workspaceData,
      }),
    [
      settings.mode,
      stationData,
      catalogData,
      originData,
      circlesData,
      autoData,
      workspaceData,
    ]
  )
  const intensity = useIntensityMap(intensityMode && visible)
  const intensityView = intensityMode ? intensity.view : null
  const scale = settings.intensity_scale
  const marks = useMemo(
    () => intensityPoints(intensityView, scale),
    [intensityView, scale]
  )
  const intensityByCode = useMemo(
    () =>
      new Map<string, StationIntensity>(
        (intensityView?.stations ?? []).map((item) => [item.station, item])
      ),
    [intensityView]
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
  const intensityRef = useRef(intensityMode)
  intensityRef.current = intensityMode
  const themeRef = useRef(theme)
  const labelsRef = useRef(settings.show_labels)
  const styleKey = useRef(`${settings.base}:${theme}`)
  const styleRef = useRef(resolvedStyle)
  const clickRef = useRef<(hit: Hit) => void>(() => {})
  overlaysRef.current = overlays
  themeRef.current = theme
  /** The station, event or 震度 mark under a point of the map, or null. */
  const hitRef = useRef(
    (map: MaplibreMap, x: number, y: number): Hit | null => {
      if (intensityRef.current) {
        const code = markersRef.current.hit(x, y)
        return code ? { kind: "intensity", code } : null
      }
      return hitAt(map, [x, y])
    }
  )
  labelsRef.current = settings.show_labels
  styleRef.current = resolvedStyle
  clickRef.current = (hit) => {
    if (hit.kind === "intensity") {
      // A reading to look at: its tip says what it is; nothing to toggle.
      return
    }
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

  // What each GeoJSON source last got, so that a hidden map writes nothing
  // and showing it again writes only what changed meanwhile. A style load
  // empties the sources and clears this.
  const writtenRef = useRef(new Map<SourceId, object>())
  function write(
    map: MaplibreMap,
    id: SourceId,
    data: Parameters<typeof writeSource>[2]
  ) {
    if (writtenRef.current.get(id) === data) {
      return
    }
    writtenRef.current.set(id, data)
    writeSource(map, id, data)
  }
  const writeRef = useRef(write)
  writeRef.current = write

  function placeCodes(map: MaplibreMap) {
    codesRef.current.update(
      map,
      labelsRef.current
        ? overlaysRef.current.stations
        : { type: "FeatureCollection", features: [] },
      themeRef.current
    )
  }
  const placeCodesRef = useRef(placeCodes)
  placeCodesRef.current = placeCodes

  const workspaceDrawnRef = useRef<{
    data: WorkspaceCollection
    theme: MapTheme
  } | null>(null)
  function showWorkspace(map: MaplibreMap) {
    const drawn = workspaceDrawnRef.current
    const workspace = overlaysRef.current.workspace
    if (drawn && drawn.data === workspace && drawn.theme === themeRef.current) {
      return
    }
    workspaceDrawnRef.current = {
      data: workspace,
      theme: themeRef.current,
    }
    write(map, "workspace", workspace)
    workspaceMarkersRef.current = placeWorkspaceLabels(
      map,
      workspace,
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
      writtenRef.current.clear()
      workspaceDrawnRef.current = null
      addStar(map, themeRef.current)
      const write = writeRef.current
      write(map, "catalog", overlaysRef.current.catalog)
      write(map, "stations", overlaysRef.current.stations)
      write(map, "origin", overlaysRef.current.origin)
      write(map, "circles", overlaysRef.current.circles)
      write(map, "auto", overlaysRef.current.auto)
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
      const hit = hitRef.current(map, move.point.x, move.point.y)
      if (!hit) {
        if (hadHover) {
          hadHover = false
          map.getCanvas().style.cursor = ""
          hoverRef.current(null)
        }
        return
      }
      hadHover = true
      map.getCanvas().style.cursor = hit.kind === "intensity" ? "" : "pointer"
      hoverRef.current({ x: move.point.x, y: move.point.y, hit })
    })
    map.on("mouseout", () => {
      if (hadHover) {
        hadHover = false
        map.getCanvas().style.cursor = ""
        hoverRef.current(null)
      }
    })
    map.on("click", (click: MapMouseEvent) => {
      const hit = hitRef.current(map, click.point.x, click.point.y)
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
      codesRef.current.clear()
      markersRef.current.clear()
      for (const marker of workspaceMarkersRef.current) {
        marker.remove()
      }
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
    hoverRef.current(null)
    map.setStyle(resolvedStyle, { diff: false })
  }, [settings.base, theme, resolvedStyle, mapInstance])

  // A hidden map is left alone: no source writes, labels or repaints. When it
  // shows again these effects run once and write what changed meanwhile.
  useEffect(() => {
    const map = mapRef.current
    if (!map || !visible) {
      return
    }
    writeRef.current(map, "stations", overlays.stations)
    placeCodesRef.current(map)
  }, [overlays.stations, settings.show_labels, theme, mapInstance, visible])

  useEffect(() => {
    const map = mapRef.current
    if (map && visible) {
      writeRef.current(map, "catalog", overlays.catalog)
    }
  }, [overlays.catalog, mapInstance, visible])

  useEffect(() => {
    const map = mapRef.current
    if (map && visible) {
      writeRef.current(map, "origin", overlays.origin)
    }
  }, [overlays.origin, mapInstance, visible])

  useEffect(() => {
    const map = mapRef.current
    if (map && visible) {
      writeRef.current(map, "circles", overlays.circles)
    }
  }, [overlays.circles, mapInstance, visible])

  useEffect(() => {
    const map = mapRef.current
    if (map && visible) {
      writeRef.current(map, "auto", overlays.auto)
    }
  }, [overlays.auto, mapInstance, visible])

  useEffect(() => {
    const map = mapRef.current
    if (map && visible) {
      showWorkspaceRef.current(map)
    }
  }, [overlays.workspace, theme, mapInstance, visible])

  // The 震度 marks: drawn while the mode shows, removed on leaving it. A
  // hidden map keeps what it drew and catches up when it shows again.
  useEffect(() => {
    const map = mapRef.current
    if (!map) {
      return
    }
    if (!intensityMode) {
      markersRef.current.clear()
      return
    }
    if (visible) {
      markersRef.current.update(map, marks, theme)
    }
  }, [intensityMode, marks, theme, mapInstance, visible])

  useEffect(() => {
    hoverRef.current(null)
  }, [intensityMode])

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

  /**
   * Fits the map to `bounds`. A fit to every station leaves room for the
   * station codes it draws (codesFitPadding); an event's fit keeps the flat
   * padding. A hidden map jumps there without resizing.
   */
  function fit(bounds: Bounds | null, kind: FitKind, hidden = false) {
    const map = mapRef.current
    if (!map || !bounds) {
      return
    }
    const codes =
      kind === "stations" && labelsRef.current
        ? overlaysRef.current.stations.features
        : []
    if (!hidden) {
      map.resize()
    }
    map.fitBounds(bounds, {
      padding: codes.length > 0 ? codesFitPadding(codes) : FIT_PADDING,
      maxZoom: kind === "stations" ? STATIONS_FIT_MAX_ZOOM : EVENT_FIT_MAX_ZOOM,
      duration: hidden || reducedMotion() ? 0 : 400,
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

  // 震度 mode frames the stations it measured, once per set of stations
  // (intensityFrame); leaving the mode forgets the set, so coming back
  // frames again. A hidden map waits until it is visible.
  const intensityFrameKey = useRef<string | null>(null)
  const frame = useMemo(() => intensityFrame(intensityView), [intensityView])
  useEffect(() => {
    if (!intensityMode) {
      intensityFrameKey.current = null
      return
    }
    if (!visible || !mapInstance || !frame) {
      return
    }
    if (frame.key === intensityFrameKey.current) {
      return
    }
    intensityFrameKey.current = frame.key
    fitRef.current(frame.bounds, "event")
  }, [intensityMode, visible, mapInstance, frame])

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
      fitRef.current(eventBounds, "event")
    } else if (pendingFit.current === "latest") {
      const targetBounds = latestAutoBounds ?? allStations
      if (targetBounds) {
        pendingFit.current = "none"
        fitRef.current(targetBounds, latestAutoBounds ? "event" : "stations")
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
  const defaultFocusRef = useRef<{ bounds: Bounds | null; kind: FitKind }>({
    bounds: null,
    kind: "stations",
  })
  defaultFocusRef.current = eventBounds
    ? { bounds: eventBounds, kind: "event" }
    : latestAutoBounds
      ? { bounds: latestAutoBounds, kind: "event" }
      : { bounds: allStations, kind: "stations" }
  useEffect(() => {
    const map = mapRef.current
    const wanted = focusRef.current
    if (!map || !wanted || focusSeq === 0) {
      return
    }
    if ("reset" in wanted) {
      const target = defaultFocusRef.current
      fitRef.current(target.bounds, target.kind, !visibleRef.current)
      return
    }
    map.flyTo({
      center: [wanted.lon, wanted.lat],
      zoom: Math.min(EVENT_FIT_MAX_ZOOM, Math.max(map.getZoom(), 6.8)),
      duration: !visibleRef.current || reducedMotion() ? 0 : 600,
    })
  }, [focusSeq, mapInstance])

  return (
    <div
      className="flex h-full min-h-0 w-full flex-col"
      data-map
      data-map-mode={settings.mode}
    >
      <div className="flex min-h-(--toolbar-h) shrink-0 flex-wrap items-center gap-x-1 gap-y-1 border-b bg-panel px-2 py-1">
        {toolbarStart}
        <Segmented<MapMode>
          aria-label={t("map.mode")}
          title={t("map.mode")}
          value={settings.mode}
          className="flex shrink-0 items-center rounded-[3px] border p-px"
        >
          {MODES.map((item) => (
            <SegmentedItem
              key={item}
              value={item}
              data-ui="control"
              data-map-mode-item={item}
              className="h-[calc(var(--control-h)-2px)]"
              onClick={() => void prefs.setMap({ mode: item })}
            >
              {item === "locate"
                ? t("map.mode_locate")
                : t("map.mode_intensity")}
            </SegmentedItem>
          ))}
        </Segmented>
        {intensityMode ? (
          <select
            aria-label={t("map.scale")}
            title={t("map.scale")}
            data-ui="control"
            data-map-scale
            value={scale}
            onChange={(change) =>
              void prefs.setMap({
                intensity_scale: change.target.value as IntensityScaleId,
              })
            }
            className={cn(
              "h-(--control-h) shrink-0 rounded-[3px] border border-border bg-background px-1 text-ui-sm text-foreground outline-none",
              FOCUS_RING
            )}
          >
            {INTENSITY_SCALES.map((item) => (
              <option key={item} value={item}>
                {t(SCALE_LABEL_KEYS[item])}
              </option>
            ))}
          </select>
        ) : null}
        <Segmented<MapBase>
          aria-label={t("map.base")}
          title={t("map.base")}
          value={settings.base}
          className="flex shrink-0 items-center rounded-[3px] border p-px"
        >
          {BASES.map((item) => (
            <SegmentedItem
              key={item}
              value={item}
              data-ui="control"
              data-base={item}
              className="h-[calc(var(--control-h)-2px)]"
              onClick={() => void prefs.setMap({ base: item })}
            >
              {t(`map.base_${item}`)}
            </SegmentedItem>
          ))}
        </Segmented>
        <span
          title={allStations ? t("map.fit_stations_tip") : t("map.no_stations")}
        >
          <Button
            data-ui="control"
            data-map-fit="stations"
            size="xs"
            variant="ghost"
            disabled={!allStations}
            onClick={() => fit(allStations, "stations")}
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
            onClick={() => fit(eventBounds, "event")}
          >
            {t("map.fit_event")}
          </Button>
        </span>
        {intensityMode ? null : (
          <>
            <Toggle
              data="circles"
              checked={settings.show_circles}
              label={t("map.show_circles")}
              onChange={(show) => void prefs.setMap({ show_circles: show })}
            />
            {mode === "live" ? (
              <Toggle
                data="catalog"
                checked={settings.show_catalog}
                label={t("map.show_catalog")}
                onChange={(show) => void prefs.setMap({ show_catalog: show })}
              />
            ) : null}
            <Toggle
              data="labels"
              checked={settings.show_labels}
              label={t("map.show_labels")}
              onChange={(show) => void prefs.setMap({ show_labels: show })}
            />
          </>
        )}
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
                ? hitRef.current(
                    map,
                    menu.clientX - rect.left,
                    menu.clientY - rect.top
                  )
                : null
            const station =
              hit?.kind === "station" || hit?.kind === "intensity"
                ? byCode.get(hit.code)
                : undefined
            if (!station) {
              menu.preventDefault()
              menu.preventBaseUIHandler()
              return
            }
            hoverRef.current(null)
            setMenuStation(station)
          }}
        >
          <div className="absolute inset-0">
            <div ref={containerRef} className="h-full w-full" />
          </div>
          <MapTip
            hoverRef={hoverRef}
            containerRef={containerRef}
            byCode={byCode}
            catalogById={catalogById}
            autoById={autoById}
            workspaceById={workspaceById}
            stationQc={stationQc}
            health={health}
            magUsed={magUsed}
            locateUsed={locateUsed}
            hasActiveEvent={hasActiveEvent}
            currentId={currentId}
            locked={locked}
            intensity={intensityByCode}
            intensityScale={scale}
          />
          {intensityMode ? (
            <IntensityCaption
              scale={scale}
              view={intensity.view}
              pending={intensity.pending}
              progress={intensity.progress}
              error={intensity.error}
              offsetSeconds={offsetSeconds}
            />
          ) : null}
          <div
            data-map-legend
            className="absolute bottom-1.5 left-1.5 z-[5] flex flex-col items-start gap-1"
            onPointerDown={(e) => e.stopPropagation()}
            onClick={(e) => e.stopPropagation()}
          >
            {intensityMode ? (
              intensityLegendOpen ? (
                <div className="rounded-[3px] border bg-popover/90 px-2 py-1.5 text-ui-sm text-popover-foreground backdrop-blur-xs">
                  <IntensityLegend scale={scale} />
                </div>
              ) : null
            ) : legendOpen ? (
              <div className="flex flex-col gap-1 rounded-[3px] border bg-popover/90 px-2 py-1.5 text-ui-sm text-popover-foreground backdrop-blur-xs">
                <span className="flex items-center gap-1.5">
                  <span className="inline-block size-2.5 rounded-full border-2 border-muted-foreground bg-foreground" />
                  {t("map.legend_station_shown")}
                </span>
                <span className="flex items-center gap-1.5">
                  <span className="inline-block size-2.5 rounded-full border-2 border-muted-foreground" />
                  {t("map.legend_station_hidden")}
                </span>
                {HEALTH_LEVELS.map((level) => (
                  <span
                    key={level}
                    data-map-legend-health={level}
                    className="flex items-center gap-1.5"
                  >
                    <span
                      className="inline-block size-2.5 rounded-full border-2"
                      style={{ borderColor: STATUS_LEVEL_STYLE[level].token }}
                    />
                    <StatusIcon level={level} className="size-2.5" />
                    {t(`live.health.${level}`)}
                  </span>
                ))}
                <span className="flex items-center gap-1.5">
                  <span className="inline-block size-2.5 rounded-full border-[1.5px] border-accent bg-accent/20" />
                  {t("map.legend_station_mag")}
                </span>
                <span className="flex items-center gap-1.5">
                  <span className="inline-block size-2.5 rounded-full border-[1.5px] border-accent" />
                  {t("map.legend_station_used")}
                </span>
                <span className="flex items-center gap-1.5">
                  <span className="inline-block text-ui-sm leading-none text-accent">
                    ★
                  </span>
                  {t("map.legend_event")}
                </span>
                <span className="flex items-center gap-1.5">
                  <span className="inline-block size-2 rounded-full border border-accent bg-accent/25" />
                  {t("map.legend_auto")}
                </span>
                <span className="flex items-center gap-1.5">
                  <span className="inline-block size-2 rounded-full border border-foreground/60 bg-muted-foreground/50" />
                  {t("map.legend_catalog")}
                </span>
                <span className="flex items-center gap-1.5">
                  <span className="inline-block h-0 w-3 border-t-[1.5px] border-phase-p" />
                  {t("map.legend_circle_p")}
                </span>
                <span className="flex items-center gap-1.5">
                  <span className="inline-block h-0 w-3 border-t-[1.5px] border-dashed border-phase-s" />
                  {t("map.legend_circle_s")}
                </span>
              </div>
            ) : null}
            <button
              type="button"
              tabIndex={0}
              data-ui="control"
              data-map-legend-toggle
              aria-expanded={intensityMode ? intensityLegendOpen : legendOpen}
              className="rounded-[3px] border bg-popover/85 px-1.5 py-0.5 text-micro text-muted-foreground backdrop-blur-xs hover:bg-raised hover:text-foreground"
              onClick={() =>
                intensityMode
                  ? setIntensityLegendOpen((open) => !open)
                  : setLegendOpen((open) => !open)
              }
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

/**
 * The 震度 mode's caption over the map: the scale, the window the shown
 * reading measured and how many of its stations were read, the engine's
 * progress while a reading runs, or why the last one failed.
 */
function IntensityCaption({
  scale,
  view,
  pending,
  progress,
  error,
  offsetSeconds,
}: {
  scale: IntensityScaleId
  view: { t0: number; t1: number; measured: number; total: number } | null
  pending: boolean
  progress: { done: number; total: number } | null
  error: string | null
  offsetSeconds: number
}) {
  const { t } = useLocale()
  return (
    <div
      data-intensity-caption
      className="pointer-events-none absolute top-1.5 left-1.5 z-[5] flex max-w-[calc(100%-0.75rem)] flex-col gap-0.5 rounded-[3px] border bg-popover/85 px-2 py-1 text-ui-sm text-popover-foreground backdrop-blur-xs"
    >
      <span className="font-medium">{t(SCALE_LABEL_KEYS[scale])}</span>
      {view ? (
        <span
          data-intensity-measured={`${view.measured}/${view.total}`}
          className="font-mono text-micro text-muted-foreground"
        >
          {fill(t("map.intensity_caption"), {
            start: formatClock(view.t0, offsetSeconds),
            end: formatClock(view.t1, offsetSeconds),
            measured: String(view.measured),
            total: String(view.total),
          })}
        </span>
      ) : null}
      {pending ? (
        <span
          data-intensity-progress={
            progress ? `${progress.done}/${progress.total}` : ""
          }
          className="text-micro text-muted-foreground"
        >
          {progress
            ? fill(t("map.intensity_progress"), {
                done: String(progress.done),
                total: String(progress.total),
              })
            : t("map.intensity_reading")}
        </span>
      ) : null}
      {error ? (
        <span data-intensity-error={error} className="text-micro text-danger">
          {error === INTENSITY_WINDOW_TOO_LONG
            ? t("map.intensity_window_too_long")
            : fill(t("map.intensity_error"), { error })}
        </span>
      ) : null}
    </div>
  )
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
      className="flex h-(--control-h) shrink-0 items-center gap-1 px-1 whitespace-nowrap text-muted-foreground"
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
