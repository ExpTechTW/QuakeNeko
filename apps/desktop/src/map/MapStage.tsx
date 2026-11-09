import { useEffect, useMemo, useRef, useState } from "react"
import { GeoJSONSource, Map as MaplibreMap, setWorkerUrl } from "maplibre-gl"
import maplibreWorkerUrl from "maplibre-gl/dist/maplibre-gl-worker.mjs?url"
import "maplibre-gl/dist/maplibre-gl.css"

setWorkerUrl(maplibreWorkerUrl)

import { Button } from "@/components/ui/button.tsx"
import { useTheme } from "@/components/theme-provider.tsx"
import type { Station } from "@/engine/client.ts"
import { reportToEngine } from "@/engine/report.ts"
import { translate, type Locale } from "@/i18n/index.ts"
import { originCollection, stationCollection } from "./overlay.ts"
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
  stations: ReturnType<typeof stationCollection>,
  origin: ReturnType<typeof originCollection>
) {
  const stationsSource = map.getSource("stations")
  const originSource = map.getSource("origin")
  if (stationsSource instanceof GeoJSONSource) {
    void stationsSource.setData(stations)
  }
  if (originSource instanceof GeoJSONSource) {
    void originSource.setData(origin)
  }
}

export function MapStage({
  locale,
  stations,
  origin,
  visible,
}: {
  locale: Locale
  stations: Station[]
  origin: { lat: number | null; lon: number | null } | null
  visible: boolean
}) {
  const t = (key: string) => translate(locale, key)
  const theme = useMapTheme()
  const [base, setBase] = useState<MapBase>(readBase)
  const [hover, setHover] = useState<{
    x: number
    y: number
    code: string
  } | null>(null)
  const containerRef = useRef<HTMLDivElement>(null)
  const mapRef = useRef<MaplibreMap | null>(null)
  const [mapInstance, setMapInstance] = useState<MaplibreMap | null>(null)
  const stationsData = useMemo(() => stationCollection(stations), [stations])
  const originData = useMemo(() => originCollection(origin), [origin])
  const stationsRef = useRef(stationsData)
  const originRef = useRef(originData)
  const styleKey = useRef(`${base}:${theme}`)
  const styleRef = useRef(mapStyle(base, theme))
  stationsRef.current = stationsData
  originRef.current = originData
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
      localIdeographFontFamily: "Geist Variable, sans-serif",
      canvasContextAttributes: { powerPreference: "default" },
    })
    mapRef.current = map
    if (window.__QN_EXPOSE_MAP) {
      window.__QN_MAP = map
    }
    const restore = () => {
      writeOverlays(map, stationsRef.current, originRef.current)
    }
    map.on("style.load", restore)
    map.on("mousemove", "stations", (event) => {
      const code = event.features?.[0]?.properties?.code
      if (typeof code !== "string" || code.length === 0) {
        setHover(null)
        return
      }
      setHover({ x: event.point.x, y: event.point.y, code })
    })
    map.on("mouseenter", "stations", () => {
      map.getCanvas().style.cursor = "pointer"
    })
    map.on("mouseleave", "stations", () => {
      map.getCanvas().style.cursor = ""
      setHover(null)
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
    writeOverlays(map, stationsData, originData)
  }, [stationsData, originData, mapInstance])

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
    <div className="relative h-full w-full" data-map>
      <div className="absolute inset-0">
        <div ref={containerRef} className="h-full w-full" />
      </div>
      <div
        role="group"
        aria-label={t("map.base")}
        className="absolute top-2 left-2 z-10 flex items-center rounded-lg border bg-background p-0.5 shadow-sm"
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
          className="pointer-events-none absolute z-10 rounded-md border bg-popover px-2 py-1 text-xs text-popover-foreground shadow-md"
          style={{ left: hover.x + 12, top: hover.y + 12 }}
        >
          {hover.code}
        </div>
      ) : null}
    </div>
  )
}
