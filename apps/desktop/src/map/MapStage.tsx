import { useEffect, useMemo, useRef, useState, type ReactNode } from "react"
import {
  GeoJSONSource,
  Map as MaplibreMap,
  Marker,
  setWorkerUrl,
} from "maplibre-gl"
import maplibreWorkerUrl from "maplibre-gl/dist/maplibre-gl-worker.mjs?url"
import "maplibre-gl/dist/maplibre-gl.css"

setWorkerUrl(maplibreWorkerUrl)

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { useTheme } from "@/components/theme-provider.tsx"
import type { CatalogItem, Nslc, Station } from "@/engine/client.ts"
import { reportToEngine } from "@/engine/report.ts"
import { localStamp } from "@/event/format.ts"
import { translate, type Locale } from "@/i18n/index.ts"
import {
  catalogCollection,
  originCollection,
  stationCollection,
  type PointCollection,
} from "./overlay.ts"
import { mapStyle, type MapBase, type MapTheme } from "./style.ts"

const STORAGE_KEY = "map-base"
const BASES: MapBase[] = ["standard", "terrain", "streets"]

declare global {
  interface Window {
    __QN_EXPOSE_MAP?: boolean
    __QN_MAP?: MaplibreMap
  }
}

function isBase(value: string | null): value is MapBase {
  return value === "standard" || value === "terrain" || value === "streets"
}

function readBase(): MapBase {
  try {
    const stored = localStorage.getItem(STORAGE_KEY)
    if (isBase(stored)) {
      return stored
    }
  } catch {
    // A locked-down webview can throw on storage reads.
  }
  return "standard"
}

function writeBase(base: MapBase) {
  try {
    localStorage.setItem(STORAGE_KEY, base)
  } catch {
    // The choice still applies for this session.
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

function writeOverlays(
  map: MaplibreMap,
  catalog: ReturnType<typeof catalogCollection>,
  stations: ReturnType<typeof stationCollection>,
  origin: ReturnType<typeof originCollection>
) {
  const catalogSource = map.getSource("catalog")
  const stationsSource = map.getSource("stations")
  const originSource = map.getSource("origin")
  if (catalogSource instanceof GeoJSONSource) {
    void catalogSource.setData(catalog)
  }
  if (stationsSource instanceof GeoJSONSource) {
    void stationsSource.setData(stations)
  }
  if (originSource instanceof GeoJSONSource) {
    void originSource.setData(origin)
  }
}

function magnitudeText(magnitude: number | null): string {
  if (magnitude === null || !Number.isFinite(magnitude)) {
    return "\u2014"
  }
  return `M${magnitude.toFixed(1)}`
}

function catalogTip(
  magnitude: number | null,
  time: number,
  place: string,
  offsetSeconds: number
): string {
  return `${magnitudeText(magnitude)} \u00b7 ${localStamp(time, offsetSeconds)} \u00b7 ${place}`
}

function readMagnitude(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null
}

function placeStationCodes(
  map: MaplibreMap,
  stations: PointCollection,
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
    el.style.fontSize = "10px"
    el.style.fontWeight = "600"
    el.style.lineHeight = "1"
    el.style.whiteSpace = "nowrap"
    el.style.color = theme === "dark" ? "#f4f7fb" : "#142033"
    el.style.textShadow =
      theme === "dark"
        ? "0 0 2px #0b0d12, 0 0 2px #0b0d12, 0 1px 1px #0b0d12"
        : "0 0 2px #ffffff, 0 0 2px #ffffff, 0 1px 1px #ffffff"
    return new Marker({ element: el, anchor: "left", offset: [9, 0] })
      .setLngLat(feature.geometry.coordinates)
      .addTo(map)
  })
}

export function MapStage({
  locale,
  stations,
  origin,
  catalog,
  channels,
  visible,
  jobBar = null,
  onAnalyzeCatalog,
}: {
  locale: Locale
  stations: Station[]
  origin: { lat: number | null; lon: number | null } | null
  catalog: CatalogItem[]
  channels: Nslc[]
  visible: boolean
  jobBar?: ReactNode
  onAnalyzeCatalog: (id: string) => void
}) {
  const t = (key: string) => translate(locale, key)
  const theme = useMapTheme()
  const { offsetSeconds } = useTimeZone()
  const [base, setBase] = useState<MapBase>(readBase)
  const [hover, setHover] = useState<
    | { kind: "station"; x: number; y: number; code: string }
    | {
        kind: "catalog"
        x: number
        y: number
        magnitude: number | null
        time: number
        place: string
      }
    | null
  >(null)
  const containerRef = useRef<HTMLDivElement>(null)
  const mapRef = useRef<MaplibreMap | null>(null)
  const markersRef = useRef<Marker[]>([])
  const [mapInstance, setMapInstance] = useState<MaplibreMap | null>(null)
  const stationsData = useMemo(() => stationCollection(stations), [stations])
  const originData = useMemo(() => originCollection(origin), [origin])
  const catalogData = useMemo(() => catalogCollection(catalog), [catalog])
  const stationsRef = useRef(stationsData)
  const originRef = useRef(originData)
  const catalogRef = useRef(catalogData)
  const channelsRef = useRef(channels)
  const onAnalyzeRef = useRef(onAnalyzeCatalog)
  const themeRef = useRef(theme)
  const styleKey = useRef(`${base}:${theme}`)
  const styleRef = useRef(mapStyle(base, theme))
  stationsRef.current = stationsData
  originRef.current = originData
  catalogRef.current = catalogData
  channelsRef.current = channels
  onAnalyzeRef.current = onAnalyzeCatalog
  themeRef.current = theme
  styleRef.current = mapStyle(base, theme)

  useEffect(() => {
    const container = containerRef.current
    if (!container) {
      return undefined
    }
    const map = new MaplibreMap({
      container,
      style: styleRef.current,
      center: [120.9, 23.7],
      zoom: 6.5,
      attributionControl: false,
      maplibreLogo: false,
      dragRotate: false,
      pitchWithRotate: false,
      maxPitch: 0,
      fadeDuration: 0,
      localIdeographFontFamily:
        '-apple-system, "PingFang TC", "Noto Sans TC", sans-serif',
      canvasContextAttributes: { powerPreference: "default" },
    })
    mapRef.current = map
    if (window.__QN_EXPOSE_MAP) {
      window.__QN_MAP = map
    }
    const restore = () => {
      writeOverlays(
        map,
        catalogRef.current,
        stationsRef.current,
        originRef.current
      )
      markersRef.current = placeStationCodes(
        map,
        stationsRef.current,
        themeRef.current,
        markersRef.current
      )
    }
    map.on("style.load", restore)
    map.on("mousemove", "stations", (event) => {
      const code = event.features?.[0]?.properties?.code
      if (typeof code !== "string" || code.length === 0) {
        setHover(null)
        return
      }
      setHover({ kind: "station", x: event.point.x, y: event.point.y, code })
    })
    map.on("mouseenter", "stations", () => {
      map.getCanvas().style.cursor = "pointer"
    })
    map.on("mouseleave", "stations", () => {
      map.getCanvas().style.cursor = ""
      setHover(null)
    })
    map.on("mousemove", "catalog", (event) => {
      const props = event.features?.[0]?.properties
      const id = props?.id
      if (!props || typeof id !== "string" || id.length === 0) {
        setHover(null)
        return
      }
      const time = typeof props.time === "number" ? props.time : Number(props.time)
      setHover({
        kind: "catalog",
        x: event.point.x,
        y: event.point.y,
        magnitude: readMagnitude(props.magnitude),
        time: Number.isFinite(time) ? time : 0,
        place: typeof props.place === "string" ? props.place : "",
      })
      map.getCanvas().style.cursor =
        channelsRef.current.length > 0 ? "pointer" : ""
    })
    map.on("mouseenter", "catalog", () => {
      map.getCanvas().style.cursor =
        channelsRef.current.length > 0 ? "pointer" : ""
    })
    map.on("mouseleave", "catalog", () => {
      map.getCanvas().style.cursor = ""
      setHover(null)
    })
    map.on("click", "catalog", (event) => {
      if (channelsRef.current.length === 0) {
        return
      }
      const id = event.features?.[0]?.properties?.id
      if (typeof id !== "string" || id.length === 0) {
        return
      }
      onAnalyzeRef.current(id)
    })
    map.on("error", (event) => {
      const error = event.error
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
      for (const marker of markersRef.current) {
        marker.remove()
      }
      markersRef.current = []
      map.remove()
      setMapInstance(null)
    }
  }, [])

  useEffect(() => {
    const map = mapRef.current
    if (!map) {
      return
    }
    const key = `${base}:${theme}`
    if (styleKey.current === key) {
      return
    }
    styleKey.current = key
    setHover(null)
    map.setStyle(mapStyle(base, theme), { diff: false })
  }, [base, theme, mapInstance])

  useEffect(() => {
    const map = mapRef.current
    if (!map) {
      return
    }
    writeOverlays(map, catalogData, stationsData, originData)
    markersRef.current = placeStationCodes(
      map,
      stationsData,
      theme,
      markersRef.current
    )
  }, [catalogData, stationsData, originData, theme, mapInstance])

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

  function choose(next: MapBase) {
    if (next === base) {
      return
    }
    setBase(next)
    writeBase(next)
  }

  return (
    <div className="flex h-full min-h-0 w-full flex-col" data-map>
      {jobBar}
      <div className="relative min-h-0 w-full flex-1">
      <div className="absolute inset-0">
        <div ref={containerRef} className="h-full w-full" />
      </div>
      <div
        role="group"
        aria-label={t("map.base")}
        className="absolute top-2 left-2 z-10 flex items-center rounded-[3px] border bg-panel p-0.5"
      >
        {BASES.map((item) => (
          <Button
            key={item}
            data-ui="control"
            data-base={item}
            size="xs"
            variant={base === item ? "secondary" : "ghost"}
            aria-pressed={base === item}
            onClick={() => choose(item)}
          >
            {t(`map.base_${item}`)}
          </Button>
        ))}
      </div>
      {hover ? (
        <div
          role="tooltip"
          className="pointer-events-none absolute z-10 max-w-64 rounded-md border bg-popover px-2 py-1 text-xs break-words text-popover-foreground shadow-md"
          style={{ left: hover.x + 12, top: hover.y + 12 }}
        >
          {hover.kind === "station"
            ? hover.code
            : catalogTip(hover.magnitude, hover.time, hover.place, offsetSeconds)}
        </div>
      ) : null}
      </div>
    </div>
  )
}
