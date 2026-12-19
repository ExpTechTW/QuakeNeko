import type { ReactNode } from "react"

import { STATUS_LEVEL_STYLE } from "@/lib/status.ts"
import { HEALTH_LEVELS } from "@/shell/stationHealth.ts"
import { useLocale } from "@/state/provider.tsx"
import {
  BADGE_PATH,
  BADGE_STROKE,
  originStar,
  STAR_OUTLINE_PX,
  type BadgeLevel,
} from "./marks.ts"
import { catalogRadius, MAGNITUDE_KEY } from "./overlay.ts"
import { MARKS } from "./style.ts"

/**
 * The 定位 mode's legend: one swatch per mark the map draws, each drawn with
 * the layer's own geometry and tokens (`MARKS`, `OVERLAY_COLORS` in
 * `style.ts`, the star and badges of `marks.ts`), and the magnitude size key
 * of the event circles. Entries for layers the window or a toggle leaves
 * out are left out too.
 */

const C = {
  accent: "var(--accent)",
  foreground: "var(--foreground)",
  muted: "var(--muted-foreground)",
  background: "var(--background)",
  phaseP: "var(--phase-p)",
  phaseS: "var(--phase-s)",
  none: "transparent",
} as const

/** A swatch's square, CSS px. */
const BOX = 20

/**
 * A MapLibre circle as SVG: MapLibre strokes outside the radius, SVG on it,
 * so the SVG circle is half a stroke larger.
 */
function Dot({
  r,
  fill,
  fillOpacity = 1,
  stroke,
  ring,
  ringOpacity = 1,
}: {
  r: number
  fill: string
  fillOpacity?: number
  stroke: string
  ring: number
  ringOpacity?: number
}) {
  return (
    <>
      {fill !== C.none ? (
        <circle r={r} fill={fill} fillOpacity={fillOpacity} />
      ) : null}
      {ring > 0 ? (
        <circle
          r={r + ring / 2}
          fill="none"
          stroke={stroke}
          strokeWidth={ring}
          strokeOpacity={ringOpacity}
        />
      ) : null}
    </>
  )
}

function Swatch({
  children,
  size = BOX,
}: {
  children: ReactNode
  size?: number
}) {
  const half = size / 2
  return (
    <svg
      aria-hidden="true"
      width={size}
      height={size}
      viewBox={`${-half} ${-half} ${size} ${size}`}
      className="shrink-0 overflow-visible"
    >
      {children}
    </svg>
  )
}

/** A station's dot, filled (it has a wave row) or hollow, ringed in a health colour. */
function StationDot({
  shown = true,
  ring = C.muted,
}: {
  shown?: boolean
  ring?: string
}) {
  const m = MARKS.station
  return (
    <Dot
      r={shown ? m.radius : m.hollowRadius}
      fill={shown ? C.foreground : C.none}
      stroke={ring}
      ring={m.ring}
      ringOpacity={shown ? 1 : m.hollowRingOpacity}
    />
  )
}

/** A health badge where `stations-health` puts it: up and right of the dot. */
function Badge({ level }: { level: BadgeLevel }) {
  const size = MARKS.badge.size
  const at = MARKS.badge.offset - size / 2
  return (
    <g transform={`translate(${at} ${-MARKS.badge.offset - size / 2})`}>
      {level === "warn" ? (
        <path
          d={BADGE_PATH.warn}
          fill="var(--warn)"
          stroke={C.background}
          strokeWidth={BADGE_STROKE.outline}
          strokeLinejoin="round"
        />
      ) : (
        <>
          <path
            d={BADGE_PATH.danger}
            fill="none"
            stroke={C.background}
            strokeWidth={BADGE_STROKE.halo}
            strokeLinecap="round"
          />
          <path
            d={BADGE_PATH.danger}
            fill="none"
            stroke="var(--danger)"
            strokeWidth={BADGE_STROKE.cross}
            strokeLinecap="round"
          />
        </>
      )}
    </g>
  )
}

function Star() {
  const size = MARKS.star.size
  const points = originStar()
    .map(([x, y]) => `${x - size / 2},${y - size / 2}`)
    .join(" ")
  return (
    <polygon
      points={points}
      fill={C.accent}
      stroke={C.background}
      strokeWidth={STAR_OUTLINE_PX}
      strokeLinejoin="round"
    />
  )
}

/** A line key: a short arc of an arrival or ERH circle. */
function LineKey({
  color,
  width,
  opacity = 1,
  dash,
}: {
  color: string
  width: number
  opacity?: number
  dash?: readonly number[]
}) {
  return (
    <line
      x1={-BOX / 2 + 1}
      x2={BOX / 2 - 1}
      y1={0}
      y2={0}
      stroke={color}
      strokeWidth={width}
      strokeOpacity={opacity}
      strokeDasharray={dash ? dash.join(" ") : undefined}
    />
  )
}

function Row({
  swatch,
  label,
  data,
}: {
  swatch: ReactNode
  label: string
  data?: Record<string, string>
}) {
  return (
    <li className="flex items-center gap-1.5 leading-none" {...data}>
      {swatch}
      <span>{label}</span>
    </li>
  )
}

function Group({ title, children }: { title: string; children: ReactNode }) {
  return (
    <div className="flex min-w-0 flex-col gap-1">
      <span className="text-micro text-muted-foreground">{title}</span>
      <ul className="flex flex-col gap-0.5">{children}</ul>
    </div>
  )
}

/** The magnitude size key: catalogue-style circles at `MAGNITUDE_KEY`. */
function MagnitudeKey() {
  const { t } = useLocale()
  const m = MARKS.catalog
  return (
    <div data-map-legend-size className="flex flex-col gap-1">
      <span className="text-micro text-muted-foreground">
        {t("map.legend_size")}
      </span>
      <div className="flex items-end gap-2.5">
        {MAGNITUDE_KEY.map((magnitude) => {
          const r = catalogRadius(magnitude)
          const size = Math.ceil(2 * (r + m.ring)) + 2
          return (
            <span
              key={magnitude}
              data-map-legend-magnitude={magnitude}
              className="flex flex-col items-center gap-0.5"
            >
              <Swatch size={size}>
                <Dot
                  r={r}
                  fill={C.muted}
                  fillOpacity={m.fillOpacity}
                  stroke={C.foreground}
                  ring={m.ring}
                  ringOpacity={m.ringOpacity}
                />
              </Swatch>
              <span className="font-mono text-micro leading-none tabular-nums">
                M{magnitude}
              </span>
            </span>
          )
        })}
      </div>
    </div>
  )
}

export function MapLegend({
  live,
  catalog,
  circles,
}: {
  /** The live window: automatic events; the manual one: workspace events. */
  live: boolean
  /** The catalogue layer is on. */
  catalog: boolean
  /** The arrival circles are on. */
  circles: boolean
}) {
  const { t } = useLocale()
  const sourceRing = (
    <Swatch>
      <Dot
        r={4}
        fill={C.muted}
        fillOpacity={MARKS.catalog.fillOpacity}
        stroke={C.foreground}
        ring={MARKS.catalog.ring}
        ringOpacity={MARKS.catalog.ringOpacity}
      />
      <Dot
        r={4 + MARKS.source.gap}
        fill={C.none}
        stroke={C.accent}
        ring={MARKS.source.ring}
      />
    </Swatch>
  )
  return (
    <div
      data-map-legend-body
      className="flex max-w-full flex-wrap items-start gap-x-4 gap-y-2"
    >
      <div className="flex flex-col gap-2">
        <Group title={t("map.legend_events")}>
          <Row
            data={{ "data-map-legend-entry": "origin" }}
            swatch={
              <Swatch>
                <Star />
              </Swatch>
            }
            label={t("map.legend_event")}
          />
          <Row
            data={{ "data-map-legend-entry": "erh" }}
            swatch={
              <Swatch>
                <circle
                  r={7}
                  fill={C.accent}
                  fillOpacity={MARKS.erh.fillOpacity}
                  stroke={C.accent}
                  strokeWidth={MARKS.erh.width}
                  strokeDasharray={MARKS.erh.dash.join(" ")}
                />
              </Swatch>
            }
            label={t("map.legend_erh")}
          />
          <Row
            data={{ "data-map-legend-entry": "reference" }}
            swatch={
              <Swatch>
                <Dot
                  r={MARKS.reference.radius}
                  fill={C.none}
                  stroke={C.foreground}
                  ring={MARKS.reference.ring}
                />
              </Swatch>
            }
            label={t("map.legend_reference")}
          />
          {live ? (
            <>
              <Row
                data={{ "data-map-legend-entry": "source" }}
                swatch={sourceRing}
                label={t("map.legend_source")}
              />
              <Row
                data={{ "data-map-legend-entry": "auto" }}
                swatch={
                  <span className="flex items-center">
                    <Swatch>
                      <Dot
                        r={5}
                        fill={C.foreground}
                        fillOpacity={MARKS.auto.opacity}
                        stroke={C.background}
                        ring={MARKS.auto.finalRing}
                        ringOpacity={MARKS.auto.opacity}
                      />
                    </Swatch>
                    <Swatch>
                      <Dot
                        r={5}
                        fill={C.none}
                        stroke={C.foreground}
                        ring={MARKS.auto.openRing}
                        ringOpacity={MARKS.auto.opacity}
                      />
                    </Swatch>
                  </span>
                }
                label={t("map.legend_auto")}
              />
              <Row
                data={{ "data-map-legend-entry": "auto-newest" }}
                swatch={
                  <Swatch>
                    <Dot
                      r={5}
                      fill={C.foreground}
                      fillOpacity={MARKS.auto.opacity}
                      stroke={C.background}
                      ring={MARKS.auto.finalRing}
                      ringOpacity={MARKS.auto.opacity}
                    />
                    <Dot
                      r={5 + MARKS.newest.gap}
                      fill={C.none}
                      stroke={C.foreground}
                      ring={MARKS.newest.ring}
                      ringOpacity={MARKS.newest.ringOpacity}
                    />
                  </Swatch>
                }
                label={t("map.legend_auto_newest")}
              />
            </>
          ) : (
            <>
              <Row
                data={{ "data-map-legend-entry": "workspace-current" }}
                swatch={
                  <Swatch>
                    <Dot
                      r={6}
                      fill={C.accent}
                      fillOpacity={MARKS.current.fillOpacity}
                      stroke={C.accent}
                      ring={MARKS.current.ring}
                    />
                  </Swatch>
                }
                label={t("map.workspace_current")}
              />
              <Row
                data={{ "data-map-legend-entry": "workspace" }}
                swatch={
                  <Swatch>
                    <Dot
                      r={6}
                      fill={C.muted}
                      fillOpacity={MARKS.workspace.fillOpacity}
                      stroke={C.muted}
                      ring={MARKS.workspace.ring}
                    />
                  </Swatch>
                }
                label={t("map.legend_workspace")}
              />
            </>
          )}
          {catalog ? (
            <Row
              data={{ "data-map-legend-entry": "catalog" }}
              swatch={
                <Swatch>
                  <Dot
                    r={5}
                    fill={C.muted}
                    fillOpacity={MARKS.catalog.fillOpacity}
                    stroke={C.foreground}
                    ring={MARKS.catalog.ring}
                    ringOpacity={MARKS.catalog.ringOpacity}
                  />
                </Swatch>
              }
              label={t("map.legend_catalog")}
            />
          ) : null}
          {circles ? (
            <>
              <Row
                data={{ "data-map-legend-entry": "circle-p" }}
                swatch={
                  <Swatch>
                    <LineKey
                      color={C.phaseP}
                      width={MARKS.arrival.width}
                      opacity={MARKS.arrival.opacityP}
                    />
                  </Swatch>
                }
                label={t("map.legend_circle_p")}
              />
              <Row
                data={{ "data-map-legend-entry": "circle-s" }}
                swatch={
                  <Swatch>
                    <LineKey
                      color={C.phaseS}
                      width={MARKS.arrival.width}
                      opacity={MARKS.arrival.opacityS}
                      dash={MARKS.arrival.dash}
                    />
                  </Swatch>
                }
                label={t("map.legend_circle_s")}
              />
            </>
          ) : null}
        </Group>
        <MagnitudeKey />
      </div>
      <Group title={t("map.legend_stations")}>
        <Row
          data={{ "data-map-legend-entry": "station-shown" }}
          swatch={
            <Swatch>
              <StationDot />
            </Swatch>
          }
          label={t("map.legend_station_shown")}
        />
        <Row
          data={{ "data-map-legend-entry": "station-hidden" }}
          swatch={
            <Swatch>
              <StationDot shown={false} />
            </Swatch>
          }
          label={t("map.legend_station_hidden")}
        />
        {HEALTH_LEVELS.map((level) => (
          <Row
            key={level}
            data={{ "data-map-legend-health": level }}
            swatch={
              <Swatch>
                <StationDot ring={STATUS_LEVEL_STYLE[level].token} />
                {level === "warn" || level === "danger" ? (
                  <Badge level={level} />
                ) : null}
              </Swatch>
            }
            label={t(`live.health.${level}`)}
          />
        ))}
        <Row
          data={{ "data-map-legend-entry": "station-located" }}
          swatch={
            <Swatch>
              <Dot
                r={MARKS.locatedRing.radius}
                fill={C.none}
                stroke={C.foreground}
                ring={MARKS.locatedRing.ring}
                ringOpacity={MARKS.locatedRing.ringOpacity}
              />
              <StationDot />
            </Swatch>
          }
          label={t("map.legend_station_used")}
        />
        <Row
          data={{ "data-map-legend-entry": "station-mag" }}
          swatch={
            <Swatch size={24}>
              <Dot
                r={MARKS.magRing.radius}
                fill={C.foreground}
                fillOpacity={MARKS.magRing.fillOpacity}
                stroke={C.foreground}
                ring={MARKS.magRing.ring}
                ringOpacity={MARKS.magRing.ringOpacity}
              />
              <StationDot />
            </Swatch>
          }
          label={t("map.legend_station_mag")}
        />
      </Group>
    </div>
  )
}
