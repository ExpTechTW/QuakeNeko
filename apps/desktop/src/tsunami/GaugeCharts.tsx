import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react"

import { FOCUS_RING } from "@/components/ui/focus-ring.ts"

import type { TsunamiGauge } from "@/engine/tsunami.ts"
import { fill } from "@/i18n/index.ts"
import { useLocale } from "@/state/provider.tsx"
import { cn } from "cn"
import {
  afterTicks,
  gaugeOrder,
  heightRange,
  heightTicks,
  seriesPath,
} from "./gaugePlot.ts"
import { heightText } from "./MapReadout.tsx"
import { afterText, placeName } from "./text.ts"

const HEIGHT = 104
const MARGIN = { top: 6, right: 10, bottom: 16, left: 40 } as const
const LEAST_WIDTH = 250
const GAP = 12

/** The width of the element, followed as it changes. */
function useWidth() {
  const ref = useRef<HTMLDivElement>(null)
  const [width, setWidth] = useState(0)
  useEffect(() => {
    const element = ref.current
    if (element === null) {
      return undefined
    }
    const observer = new ResizeObserver(() => setWidth(element.clientWidth))
    observer.observe(element)
    return () => observer.disconnect()
  }, [])
  return { ref, width }
}

function GaugeChart({
  gauge,
  duration,
  width,
  cursor,
  onCursor,
}: {
  gauge: TsunamiGauge
  /** Seconds the axis spans, the same for every chart. */
  duration: number
  width: number
  /** The time the pointer is at on any of the charts. */
  cursor: number | null
  onCursor: (seconds: number | null) => void
}) {
  const { t, locale } = useLocale()
  const plotWidth = width - MARGIN.left - MARGIN.right
  const plotHeight = HEIGHT - MARGIN.top - MARGIN.bottom
  const bottom = MARGIN.top + plotHeight
  const right = MARGIN.left + plotWidth
  const { path, yTicks, xTicks, x, y } = useMemo(() => {
    const [lo, hi] = heightRange(gauge.eta)
    const x = (seconds: number) =>
      MARGIN.left + (seconds / duration) * plotWidth
    const y = (value: number) =>
      MARGIN.top + ((hi - value) / (hi - lo)) * plotHeight
    return {
      x,
      y,
      path: seriesPath(gauge.eta, gauge.step_s, x, y),
      yTicks: heightTicks(lo, hi),
      xTicks: afterTicks(duration, plotWidth),
    }
  }, [gauge, duration, plotWidth, plotHeight])
  const name = placeName(gauge, locale) || t("tsunami.gauge_unnamed")
  const at =
    cursor === null
      ? null
      : Math.min(gauge.eta.length - 1, Math.round(cursor / gauge.step_s))
  const value = at === null ? null : (gauge.eta[at] ?? null)
  return (
    <figure
      data-gauge={gauge.id || gauge.name}
      className="flex min-w-0 flex-col [content-visibility:auto]"
    >
      <figcaption className="flex min-w-0 items-baseline gap-2 text-ui-sm">
        <span className="min-w-0 flex-1 truncate font-medium" title={name}>
          {name}
        </span>
        <span className="shrink-0 font-mono text-micro text-muted-foreground">
          {at === null
            ? [
                gauge.arrival_s === null
                  ? t("tsunami.not_arrived")
                  : fill(t("tsunami.gauge_arrival"), {
                      time: afterText(gauge.arrival_s),
                    }),
                fill(t("tsunami.gauge_max"), {
                  height: heightText(gauge.max_m),
                }),
              ].join(" · ")
            : `T+${afterText(at * gauge.step_s)} · ${value === null ? "\u2014" : `${heightText(value)} m`}`}
        </span>
      </figcaption>
      <svg
        width={width}
        height={HEIGHT}
        role="img"
        aria-label={fill(t("tsunami.gauge_chart"), {
          name,
          height: heightText(gauge.max_m),
        })}
        className="block"
        onPointerMove={(event) => {
          const left = event.currentTarget.getBoundingClientRect().left
          const part = (event.clientX - left - MARGIN.left) / plotWidth
          onCursor(part >= 0 && part <= 1 ? part * duration : null)
        }}
        onPointerLeave={() => onCursor(null)}
      >
        {yTicks.map((tick) => (
          <g key={tick.value}>
            <line
              x1={MARGIN.left}
              x2={right}
              y1={y(tick.value)}
              y2={y(tick.value)}
              className={
                tick.value === 0 ? "stroke-chart-axis" : "stroke-chart-grid"
              }
            />
            <text
              x={MARGIN.left - 5}
              y={y(tick.value)}
              textAnchor="end"
              dominantBaseline="central"
              className="fill-muted-foreground font-mono text-micro"
            >
              {tick.label}
            </text>
          </g>
        ))}
        {xTicks.map((tick) => (
          <g key={tick.value}>
            <line
              x1={x(tick.value)}
              x2={x(tick.value)}
              y1={MARGIN.top}
              y2={bottom}
              className="stroke-chart-grid"
            />
            <text
              x={x(tick.value)}
              y={HEIGHT - 3}
              // A label at the end stays inside the chart.
              textAnchor={x(tick.value) > right - 12 ? "end" : "middle"}
              className="fill-muted-foreground font-mono text-micro"
            >
              {tick.label}
            </text>
          </g>
        ))}
        {gauge.arrival_s === null ? null : (
          <line
            data-gauge-arrival
            x1={x(gauge.arrival_s)}
            x2={x(gauge.arrival_s)}
            y1={MARGIN.top}
            y2={bottom}
            strokeWidth={1.5}
            strokeDasharray="6 4"
            className="stroke-muted-foreground"
          />
        )}
        <path
          d={path}
          fill="none"
          strokeWidth={1.5}
          strokeLinejoin="round"
          className="stroke-trace"
        />
        <circle
          data-gauge-max
          cx={x(gauge.max_time_s)}
          cy={y(gauge.max_m)}
          r={4}
          strokeWidth={2}
          className="fill-foreground stroke-background"
        />
        {at === null ? null : (
          <line
            x1={x(at * gauge.step_s)}
            x2={x(at * gauge.step_s)}
            y1={MARGIN.top}
            y2={bottom}
            className="stroke-foreground"
          />
        )}
      </svg>
    </figure>
  )
}

/**
 * 測站波形: a small chart per station with the same time axis. Each has its own
 * height axis, since a bay can have ten times the wave of the next cape.
 */
export function GaugeCharts({
  gauges,
  duration,
}: {
  gauges: readonly TsunamiGauge[]
  duration: number
}) {
  const { t } = useLocale()
  const { ref, width } = useWidth()
  const [cursor, setCursor] = useState<number | null>(null)
  const ordered = useMemo(() => gaugeOrder(gauges), [gauges])
  /** The arrow keys move the time every chart reads, a hundredth at a time. */
  const onKeyDown = (event: KeyboardEvent) => {
    const step = duration / 100
    const next: Record<string, number> = {
      ArrowLeft: (cursor ?? 0) - step,
      ArrowRight: (cursor ?? 0) + step,
      Home: 0,
      End: duration,
    }
    const seconds = next[event.key]
    if (seconds !== undefined) {
      event.preventDefault()
      setCursor(Math.min(duration, Math.max(0, seconds)))
    }
  }
  const columns = Math.max(1, Math.floor((width + GAP) / (LEAST_WIDTH + GAP)))
  const each = Math.floor((width - GAP * (columns - 1)) / columns)
  if (gauges.length === 0) {
    return (
      <p className="p-3 text-ui-sm text-muted-foreground">
        {t("tsunami.gauges_none")}
      </p>
    )
  }
  return (
    <div className="flex flex-col gap-2 p-3">
      <p className="text-micro text-muted-foreground">
        {t("tsunami.gauges_note")}
      </p>
      <div ref={ref}>
        {width === 0 ? null : (
          <div
            role="group"
            tabIndex={0}
            data-gauge-charts
            aria-label={t("tsunami.panel_gauges")}
            aria-description={t("tsunami.gauges_keys")}
            className={cn("grid rounded-[3px]", FOCUS_RING)}
            onKeyDown={onKeyDown}
            onBlur={() => setCursor(null)}
            style={{
              gridTemplateColumns: `repeat(${columns}, ${each}px)`,
              gap: GAP,
            }}
          >
            {ordered.map((gauge, i) => (
              <GaugeChart
                key={`${gauge.id}${i}`}
                gauge={gauge}
                duration={duration}
                width={each}
                cursor={cursor}
                onCursor={setCursor}
              />
            ))}
          </div>
        )}
      </div>
    </div>
  )
}
