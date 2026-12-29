import { useEffect, useMemo, useRef, useState, type ReactNode } from "react"
import { MaximizeIcon } from "lucide-react"
import {
  Map as MaplibreMap,
  ScaleControl,
  setWorkerUrl,
  type MapMouseEvent,
} from "maplibre-gl"
import maplibreWorkerUrl from "maplibre-gl/dist/maplibre-gl-worker.mjs?url"
import "maplibre-gl/dist/maplibre-gl.css"

import { Button } from "@/components/ui/button.tsx"
import type { TsunamiArea } from "@/engine/tsunami.ts"
import type { ThemeName } from "@/lib/tokens.ts"
import { addStar } from "@/map/marks.ts"
import { mapStyle } from "@/map/style.ts"
import { useLocale } from "@/state/provider.tsx"
import { imageCorners } from "./geo.ts"
import {
  addMarkLayers,
  hitMark,
  setMarks,
  type MapMarks,
  type MarkHit,
} from "./mapLayers.ts"
import { MapRasters, type FieldScene } from "./mapRasters.ts"

setWorkerUrl(maplibreWorkerUrl)

/** The pointer on the map: where it is, and the mark under it. */
export interface MapPointer {
  x: number
  y: number
  /** Width of the map, for the tip's side. */
  width: number
  lon: number
  lat: number
  hit: MarkHit | null
}

/** The seas around east Asia, before anything is filled in. */
const START: TsunamiArea = { west: 112, east: 158, south: 12, north: 48 }

function fit(map: MaplibreMap, area: TsunamiArea) {
  const [, northEast, , southWest] = imageCorners(area)
  map.fitBounds([southWest, northEast], { padding: 24, animate: false })
}

/**
 * The map of the window: the fields of `scene` under the marks. It is one map
 * for all tabs. It shows `area` and follows it until the user moves the map;
 * another `fitKey` begins anew.
 */
export function TsunamiMap({
  theme,
  scene,
  marks,
  area,
  fitKey,
  children,
}: {
  theme: ThemeName
  scene: FieldScene | null
  marks: MapMarks
  area: TsunamiArea | null
  fitKey: string
  /** What lies over the map, given the pointer. */
  children: (pointer: MapPointer | null) => ReactNode
}) {
  const { t } = useLocale()
  const container = useRef<HTMLDivElement>(null)
  const [map, setMap] = useState<MaplibreMap | null>(null)
  const [pointer, setPointer] = useState<MapPointer | null>(null)
  // Read when the key changes: the area may be a new object every time.
  const target = useRef(area)
  target.current = area
  /** The user moved the map since it was last fitted. */
  const moved = useRef(false)

  useEffect(() => {
    const element = container.current
    if (element === null) {
      return undefined
    }
    const made = new MaplibreMap({
      container: element,
      style: mapStyle("standard", theme),
      center: [135, 30],
      zoom: 3,
      attributionControl: false,
      maplibreLogo: false,
      fadeDuration: 0,
      dragRotate: false,
      pitchWithRotate: false,
    })
    made.touchZoomRotate.disableRotation()
    made.addControl(new ScaleControl({ maxWidth: 100 }), "bottom-right")
    made.on("style.load", () => {
      addStar(made, theme)
      addMarkLayers(made, theme)
      setMap(made)
    })
    const onMove = (event: MapMouseEvent) => {
      const { x, y } = event.point
      setPointer({
        x,
        y,
        width: element.clientWidth,
        lon: event.lngLat.lng,
        lat: event.lngLat.lat,
        hit: hitMark(made, event.point),
      })
    }
    made.on("mousemove", onMove)
    made.on("mouseout", () => setPointer(null))
    // As long as it is where it was put, it follows its frame.
    const byHand = (event: { originalEvent?: unknown }) => {
      if (event.originalEvent !== undefined) {
        moved.current = true
      }
    }
    made.on("dragstart", byHand)
    made.on("zoomstart", byHand)
    const observer = new ResizeObserver(() => {
      made.resize()
      if (!moved.current) {
        fit(made, target.current ?? START)
      }
    })
    observer.observe(element)
    if (window.__QN_EXPOSE_MAP) {
      window.__QN_MAP = made
    }
    return () => {
      observer.disconnect()
      setMap(null)
      setPointer(null)
      made.remove()
      if (window.__QN_MAP === made) {
        delete window.__QN_MAP
      }
    }
  }, [theme])

  const rasters = useMemo(
    () => (map === null ? null : new MapRasters(map, theme)),
    [map, theme]
  )
  useEffect(() => {
    rasters?.draw(scene)
  }, [rasters, scene])

  useEffect(() => {
    if (map !== null) {
      setMarks(map, marks)
    }
  }, [map, marks])

  useEffect(() => {
    if (map !== null) {
      moved.current = false
      fit(map, target.current ?? START)
    }
  }, [map, fitKey])
  useEffect(() => {
    if (map !== null && !moved.current) {
      fit(map, area ?? START)
    }
  }, [map, area])

  return (
    <div
      data-tsunami-map
      className="relative min-h-0 min-w-0 flex-1 overflow-hidden"
    >
      <div
        ref={container}
        role="img"
        aria-label={t("tsunami.map")}
        className="size-full"
      />
      {children(pointer)}
      <Button
        size="icon"
        variant="outline"
        data-tsunami-fit
        aria-label={t("tsunami.map_fit")}
        title={t("tsunami.map_fit")}
        className="absolute top-2 right-2 bg-panel"
        onClick={() => {
          if (map !== null) {
            moved.current = false
            fit(map, area ?? START)
          }
        }}
      >
        <MaximizeIcon />
      </Button>
    </div>
  )
}
