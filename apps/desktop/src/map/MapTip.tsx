import { useImperativeHandle, useState, type RefObject } from "react"

import { StatusIcon } from "@/components/StatusIcon.tsx"
import { useTimeZone } from "@/components/timezone-provider.tsx"
import {
  isQcFault,
  type AutoEventItem,
  type CatalogItem,
  type IntensityScaleId,
  type Station,
  type StationIntensity,
  type WorkspaceEvent,
} from "@/engine/client.ts"
import { depthText, fixed, localStamp } from "@/event/format.ts"
import { fill } from "@/i18n/index.ts"
import { formatSignificant } from "@/lib/significant.ts"
import {
  magnitudeBadge,
  magnitudeLabel,
  placeText,
  statusChip,
} from "@/monitor/format.ts"
import type { StationHealth } from "@/shell/stationHealth.ts"
import { useLocale } from "@/state/provider.tsx"
import { cn } from "cn"
import { scaleReading, SCALE_LABEL_KEYS } from "./intensity.ts"
import { stationTip } from "./overlay.ts"

export type Hit =
  | { kind: "station"; code: string }
  | { kind: "workspace"; id: string }
  | { kind: "auto"; id: string }
  | { kind: "catalog"; id: string }
  /** A station's mark in the 震度 mode. */
  | { kind: "intensity"; code: string }

/** The feature under the pointer and the pointer's place on the map. */
export interface Hover {
  x: number
  y: number
  hit: Hit
}

/** Shows the tip for a hover, or hides it with `null`. */
export type SetHover = (hover: Hover | null) => void

function sameHit(a: Hit, b: Hit): boolean {
  if (a.kind === "station" || a.kind === "intensity") {
    return b.kind === a.kind && b.code === a.code
  }
  if (b.kind === "station" || b.kind === "intensity") {
    return false
  }
  return a.kind === b.kind && a.id === b.id
}

function sameHover(a: Hover | null, b: Hover | null): boolean {
  if (a === null || b === null) {
    return a === b
  }
  return a.x === b.x && a.y === b.y && sameHit(a.hit, b.hit)
}

/**
 * The map's hover tooltip. It owns the hover state, so a pointer moving over
 * the map re-renders only the tip, not the whole map stage. The map's
 * handlers set it through `hoverRef`.
 */
export function MapTip({
  hoverRef,
  containerRef,
  byCode,
  catalogById,
  autoById,
  workspaceById,
  stationQc,
  health,
  magUsed,
  locateUsed,
  hasActiveEvent,
  currentId,
  locked,
  intensity,
  intensityScale,
}: {
  hoverRef: RefObject<SetHover>
  containerRef: RefObject<HTMLDivElement | null>
  byCode: ReadonlyMap<string, Station>
  catalogById: ReadonlyMap<string, CatalogItem>
  autoById: ReadonlyMap<string, AutoEventItem>
  workspaceById: ReadonlyMap<string, WorkspaceEvent>
  stationQc: Readonly<Record<string, string>>
  /** Each station's health, the ring on its dot. */
  health: ReadonlyMap<string, StationHealth>
  magUsed: ReadonlySet<string>
  locateUsed: ReadonlySet<string>
  hasActiveEvent: boolean
  currentId: string | null
  locked: boolean
  /** The 震度 mode's readings by station code; empty in 定位. */
  intensity: ReadonlyMap<string, StationIntensity>
  /** The scale the 震度 mode shows. */
  intensityScale: IntensityScaleId
}) {
  const { t } = useLocale()
  const { offsetSeconds } = useTimeZone()
  const [hover, setHover] = useState<Hover | null>(null)
  useImperativeHandle(
    hoverRef,
    () => (next: Hover | null) =>
      setHover((prev) => (sameHover(prev, next) ? prev : next)),
    []
  )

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
  const tipHealth = tip ? health.get(tip.code) : undefined
  const hoverIntensity =
    hover?.hit.kind === "intensity" ? intensity.get(hover.hit.code) : undefined

  if (
    !hover ||
    !(tip || hoverWorkspace || hoverQuake || hoverAuto || hoverIntensity)
  ) {
    return null
  }
  return (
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
      {hoverIntensity ? (
        <IntensityTip station={hoverIntensity} scale={intensityScale} />
      ) : tip ? (
        <>
          <span>
            <span className="font-mono">{tip.code}</span>
            {tip.name ? (
              <span className="text-muted-foreground"> {tip.name}</span>
            ) : null}
          </span>
          {isQcFault(stationQc[tip.code]) ? (
            <span className="text-ui-sm font-medium text-danger">
              {t("map.station_anomaly")}
              {" · "}
              {t(`qc.reason_${stationQc[tip.code]}`)}
            </span>
          ) : stationQc[tip.code] ? (
            // Teleseismic waves: a healthy station, still used.
            <span className="text-ui-sm font-medium text-warn">
              {t("wave.status_teleseismic")}
              {" · "}
              {t(`qc.reason_${stationQc[tip.code]}`)}
            </span>
          ) : null}
          {isQcFault(stationQc[tip.code]) ? null : magUsed.has(tip.code) ? (
            <span className="text-ui-sm font-medium text-foreground">
              {t("map.station_mag_used")}
            </span>
          ) : locateUsed.has(tip.code) ? (
            <span className="text-ui-sm font-medium text-foreground">
              {t("map.station_locate_used")}
            </span>
          ) : hasActiveEvent ? (
            <span className="text-ui-sm text-muted-foreground">
              {t("map.station_unused")}
            </span>
          ) : null}
          {tipHealth ? (
            <span
              data-map-tip-health={tipHealth.level}
              className="inline-flex items-center gap-1 text-ui-sm"
            >
              <StatusIcon level={tipHealth.level} />
              {t(`live.health.${tipHealth.level}`)}
              {tipHealth.status === "ready" ||
              tipHealth.status === "no_data" ? null : (
                <span className="text-muted-foreground">
                  {" · "}
                  {t(`wave.status_${tipHealth.status}`)}
                </span>
              )}
            </span>
          ) : null}
          <span className="font-mono text-muted-foreground">
            {tip.channels || t("map.no_channels")}
          </span>
          <span className="text-ui-sm text-muted-foreground">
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
              depth: depthText(
                hoverWorkspace.depth_km,
                hoverWorkspace.depth_fixed,
                hoverWorkspace.depth_source,
                1,
                t
              ),
            })}
          </span>
          {hoverWorkspace.id === currentId ? (
            <span className="text-ui-sm text-accent">
              {t("map.workspace_current")}
            </span>
          ) : (
            <span
              data-busy-reason={locked ? "" : undefined}
              className={cn(
                "text-ui-sm",
                locked ? "text-danger" : "text-muted-foreground"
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
            {placeText(hoverAuto)} · {fill(t(hoverChip.key), hoverChip.args)}
          </span>
          <span className="text-ui-sm text-muted-foreground">
            {t("map.auto_hint")}
          </span>
        </>
      ) : hoverQuake ? (
        <>
          <span>
            <span className="font-mono">
              {magnitudeLabel(hoverQuake.magnitude, hoverQuake.mag_type)} ·{" "}
              {localStamp(hoverQuake.time, offsetSeconds)}
            </span>
          </span>
          <span className="text-muted-foreground">{hoverQuake.place}</span>
          <span className="text-ui-sm text-muted-foreground">
            {t("map.catalog_hint")}
          </span>
        </>
      ) : null}
    </div>
  )
}

/**
 * A station's reading in the 震度 mode: its code and name, the selected
 * scale's continuous value and class, and the PGA and PGV it was read from.
 */
function IntensityTip({
  station,
  scale,
}: {
  station: StationIntensity
  scale: IntensityScaleId
}) {
  const { t } = useLocale()
  const reading = scaleReading(station, scale)
  const scales = station.scales
  const value = reading
    ? scale === "lpgm"
      ? fill(t("map.tip_sva"), { value: formatSignificant(reading.value) })
      : fixed(reading.value, 1)
    : null
  return (
    <>
      <span>
        <span className="font-mono">{station.station}</span>
        {station.name ? (
          <span className="text-muted-foreground"> {station.name}</span>
        ) : null}
      </span>
      {reading && value !== null ? (
        <span data-map-tip-intensity={reading.class} className="font-mono">
          {fill(t("map.tip_intensity"), {
            scale: t(SCALE_LABEL_KEYS[scale]),
            class: reading.class,
            value,
          })}
        </span>
      ) : null}
      {scales ? (
        <span className="font-mono text-muted-foreground">
          {scale === "cwa_old"
            ? fill(t("map.tip_peaks_single_axis"), {
                pga: formatSignificant(scales.pga_axis_gal),
                pgv: formatSignificant(scales.pgv_cm_s),
              })
            : fill(t("map.tip_peaks"), {
                pga: formatSignificant(scales.pga_gal),
                pgv: formatSignificant(scales.pgv_cm_s),
              })}
        </span>
      ) : null}
      <span className="font-mono text-ui-sm text-muted-foreground">
        {station.instrument}
      </span>
    </>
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
