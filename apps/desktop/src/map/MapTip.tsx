import { useImperativeHandle, useState, type RefObject } from "react"

import { StatusIcon } from "@/components/StatusIcon.tsx"
import { useTimeZone } from "@/components/timezone-provider.tsx"
import {
  isQcFault,
  type AutoEventItem,
  type CatalogItem,
  type Station,
  type WorkspaceEvent,
} from "@/engine/client.ts"
import { fixed, localStamp } from "@/event/format.ts"
import { fill } from "@/i18n/index.ts"
import {
  magnitudeBadge,
  magnitudeLabel,
  placeText,
  statusChip,
} from "@/monitor/format.ts"
import type { StationHealth } from "@/shell/stationHealth.ts"
import { useLocale } from "@/state/provider.tsx"
import { cn } from "cn"
import { stationTip } from "./overlay.ts"

export type Hit =
  | { kind: "station"; code: string }
  | { kind: "workspace"; id: string }
  | { kind: "auto"; id: string }
  | { kind: "catalog"; id: string }

/** The feature under the pointer and the pointer's place on the map. */
export interface Hover {
  x: number
  y: number
  hit: Hit
}

/** Shows the tip for a hover, or hides it with `null`. */
export type SetHover = (hover: Hover | null) => void

function sameHit(a: Hit, b: Hit): boolean {
  if (a.kind === "station" && b.kind === "station") {
    return a.code === b.code
  }
  if (a.kind === "station" || b.kind === "station") {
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

  if (!hover || !(tip || hoverWorkspace || hoverQuake || hoverAuto)) {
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
      {tip ? (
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
            <span className="text-ui-sm font-medium text-accent">
              {t("map.station_mag_used")}
            </span>
          ) : locateUsed.has(tip.code) ? (
            <span className="text-ui-sm font-medium text-accent">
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
              {tipHealth.level === "ok" || tipHealth.level === "none" ? null : (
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
              km: fixed(hoverWorkspace.depth_km, 1),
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
