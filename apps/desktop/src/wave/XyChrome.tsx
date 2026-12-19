import type { CSSProperties, ReactNode } from "react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { xyPayload, type Row, type XyAxes } from "@/engine/frame.ts"
import { localClock, zoneLabel } from "@/event/format.ts"
import { fill, translate, type Locale } from "@/i18n/index.ts"
import { formatTick } from "@/lib/chartAxis.ts"
import { formatSignificant } from "@/lib/significant.ts"
import { uiFontPx } from "@/lib/uiFont.ts"
import { filterLabel } from "@/state/filters.ts"
import { rowParts } from "./interact.ts"
import {
  axisTickMarks,
  particleMarks,
  polylineAt,
  spectraMarks,
  xyFromPointer,
  xyGridLines,
  xyLayout,
  xyTicks,
  xyTitlePlaces,
  type AxisTickMark,
  type XyKind,
  type XyLabel,
  type XyScale,
} from "./xy.ts"

/**
 * The text and marks of an XY row (spectra or particle motion), to the
 * chart standard (docs/CHARTS.md): the title and metadata line, axis titles
 * with units, tick labels through the shared collision filter, reference
 * curves, the peak, and the direction of time. `XyGrid` draws the grid and
 * frame under the plot's canvas, as the time rows' grid is, and the WebGL or
 * Canvas 2D renderer only the curve, all from the same layout (`xy.ts`).
 */

type Translate = (key: string) => string

function kindOf(xy: XyAxes): XyKind {
  return xy.kind === "particle" ? "particle" : "spectra"
}

function scaleOf(xy: XyAxes): XyScale {
  return {
    xMin: xy.xMin,
    xMax: xy.xMax,
    yMin: xy.yMin,
    yMax: xy.yMax,
    xLog: xy.xLog,
  }
}

/** dB with one decimal and a true minus sign. */
function formatDb(value: number): string {
  return formatTick(value, 1)
}

/** The hover readout of an XY row: the values under the pointer, with units. */
export function xyReadout(
  locale: Locale,
  xy: XyAxes,
  x: number,
  localY: number,
  plotWidth: number,
  rowPx: number
): string {
  const t = (key: string) => translate(locale, key)
  const kind = kindOf(xy)
  const layout = xyLayout(kind, plotWidth, rowPx, uiFontPx("micro"))
  const hit = xyFromPointer(x, localY, layout.rect, scaleOf(xy))
  if (kind === "particle") {
    const xText = hit ? formatSignificant(hit.x, 3) : "—"
    const yText = hit ? formatSignificant(hit.y, 3) : "—"
    return `${t(xy.xLabel)} ${xText}  ${t(xy.yLabel)} ${yText}`
  }
  if (!hit) {
    return fill(t("xy.readout_spectra"), { freq: "—", period: "—", db: "—" })
  }
  // The spectrum's own value at the pointer's frequency, not the pointer's height.
  const payload = xyPayload(xy)
  const db = (payload && polylineAt(payload, hit.x, xy.xLog)) ?? hit.y
  const parts = [
    fill(t("xy.readout_spectra"), {
      freq: formatSignificant(hit.x, 3),
      period: formatSignificant(1 / hit.x, 3),
      db: formatDb(db),
    }),
  ]
  for (const curve of xy.references) {
    const value = polylineAt(curve.points.flat(), hit.x, xy.xLog)
    if (value !== null) {
      parts.push(
        fill(t("xy.readout_reference"), {
          name: curve.name,
          db: formatDb(value),
        })
      )
    }
  }
  return parts.join("  ")
}

/** `NACB BHN/BHE`: the station and the channels the row drew. */
function channelsText(xy: XyAxes, label: string): string {
  const names = xy.channels.length > 0 ? xy.channels : [label]
  const station = rowParts(names[0] ?? label).station
  const channels = names.map((name) => rowParts(name).channel).filter(Boolean)
  return channels.length > 0 ? `${station} ${channels.join("/")}` : station
}

function windowText(xy: XyAxes, offsetSeconds: number): string | null {
  if (xy.t0 === null || xy.t1 === null) {
    return null
  }
  return `${localClock(xy.t0, offsetSeconds)}–${localClock(xy.t1, offsetSeconds)} ${zoneLabel(offsetSeconds)}`
}

function welchText(xy: XyAxes, t: Translate): string | null {
  const welch = xy.welch
  if (!welch) {
    return null
  }
  return fill(t("xy.welch"), {
    seconds: formatSignificant(welch.segmentS, 3),
    segments: String(welch.segments),
    overlap: String(Math.round(welch.overlap * 100)),
  })
}

/** Why a spectrum is or is not in acceleration with the noise models. */
function responseText(xy: XyAxes, t: Translate): string | null {
  switch (xy.response) {
    case "removed":
      return t("xy.response_removed")
    case "missing":
      return t("xy.response_missing")
    case "out_of_range":
      return t("xy.response_out_of_range")
    case "unsupported":
      return t("xy.response_unsupported")
    default:
      return null
  }
}

function eventText(xy: XyAxes, t: Translate): string | null {
  const event = xy.event
  if (!event) {
    return null
  }
  const km = event.distanceKm
  return fill(t("xy.event_bearing"), {
    deg: String(Math.round(event.backAzimuthDeg) % 360),
    km: km < 100 ? km.toFixed(1) : String(Math.round(km)),
  })
}

function bazText(xy: XyAxes, t: Translate): string {
  return xy.event
    ? fill(t("xy.baz"), {
        deg: String(Math.round(xy.event.backAzimuthDeg) % 360),
      })
    : ""
}

function present(items: (string | null)[]): string[] {
  return items.filter((item): item is string => item !== null && item !== "")
}

/** A tick label's CSS: anchored at its tick (x) or ending left of the plot (y). */
function tickStyle(
  mark: AxisTickMark,
  axis: "x" | "y",
  rowTop: number,
  height: number
): CSSProperties {
  const shift =
    axis === "y"
      ? "translate(-100%, -50%)"
      : mark.anchor === "middle"
        ? "translateX(-50%)"
        : mark.anchor === "end"
          ? "translateX(-100%)"
          : undefined
  return {
    top: rowTop + mark.y,
    left: mark.x,
    height,
    lineHeight: `${height}px`,
    transform: shift,
  }
}

/** The start (hollow) and end (filled) marks, as drawn on the square. */
function TimeMark({ end, size }: { end: boolean; size: number }) {
  const r = size / 2
  return (
    <svg
      aria-hidden="true"
      width={size}
      height={size}
      viewBox={`0 0 ${size} ${size}`}
      className="shrink-0"
    >
      {end ? (
        <circle cx={r} cy={r} r={r - 0.5} fill="var(--trace)" />
      ) : (
        <circle
          cx={r}
          cy={r}
          r={r - 1.5}
          fill="none"
          stroke="var(--trace)"
          strokeWidth={2}
        />
      )}
    </svg>
  )
}

function Legend({ t }: { t: Translate }) {
  return (
    <span
      data-ui="label"
      data-xy-legend
      className="pointer-events-none flex shrink-0 items-center gap-1 text-micro whitespace-nowrap text-muted-foreground"
    >
      <TimeMark end={false} size={9} />
      {t("xy.start")}
      <span className="w-1" />
      <TimeMark end size={9} />
      {t("xy.end")}
    </span>
  )
}

function PlateLabel({
  label,
  rowTop,
  kind,
  strong = false,
}: {
  label: XyLabel
  rowTop: number
  kind: string
  strong?: boolean
}) {
  return (
    <span
      data-ui="label"
      data-xy-label={kind}
      className={
        strong
          ? "pointer-events-none absolute rounded-[2px] bg-background/85 px-[3px] font-mono text-micro font-semibold whitespace-nowrap text-foreground"
          : "pointer-events-none absolute rounded-[2px] bg-background/85 px-[3px] font-mono text-micro whitespace-nowrap text-muted-foreground"
      }
      style={{
        left: label.left,
        top: rowTop + label.top,
        height: label.height,
        lineHeight: `${label.height}px`,
      }}
    >
      {label.text}
    </span>
  )
}

/**
 * The grid and frame of an XY row (docs/CHARTS.md 2.4), in the DOM under the
 * plot's transparent canvas like the time rows' grid (`PlotGrid`), so the
 * canvas holds only the curve: 1 px `--chart-grid` at the ticks, the log
 * minors at half opacity, and `--chart-axis` for the frame and a particle
 * square's zero lines. `rowTop` is the row's top in the layer's coordinates.
 */
export function XyGrid({
  row,
  rowTop,
  rowH,
  plotWidth,
  dpr,
}: {
  row: Row
  rowTop: number
  rowH: number
  plotWidth: number
  dpr: number
}) {
  const xy = row.xy
  if (
    row.mode !== "xy" ||
    !xy ||
    row.count < 2 ||
    !(rowH > 0) ||
    !(plotWidth > 0)
  ) {
    return null
  }
  const layout = xyLayout(kindOf(xy), plotWidth, rowH, uiFontPx("micro"))
  const { rect } = layout
  if (rect.width < 1 || rect.height < 1) {
    return null
  }
  const lines = xyGridLines(scaleOf(xy), layout)
  const ratio = dpr > 0 && Number.isFinite(dpr) ? dpr : 1
  // On a device pixel, and inside the frame.
  const at = (fraction: number, length: number) =>
    Math.min(
      length - 1,
      Math.max(0, Math.round((fraction * length - 0.5) * ratio) / ratio)
    )
  const inner = (fractions: number[]) =>
    fractions.filter((fraction) => fraction > 0 && fraction < 1)
  const vertical = (fractions: number[], ink: string, name: string) =>
    fractions.map((fraction) => (
      <div
        key={`${name}-${fraction}`}
        className={`absolute inset-y-0 w-px ${ink}`}
        style={{ left: at(fraction, rect.width) }}
      />
    ))
  const horizontal = (fractions: number[], ink: string, name: string) =>
    fractions.map((fraction) => (
      <div
        key={`${name}-${fraction}`}
        className={`absolute inset-x-0 h-px ${ink}`}
        style={{ top: at(1 - fraction, rect.height) }}
      />
    ))
  return (
    <div
      data-xy-grid={row.label}
      aria-hidden
      className="pointer-events-none absolute"
      style={{
        left: rect.left,
        top: rowTop + rect.top,
        width: rect.width,
        height: rect.height,
      }}
    >
      {vertical(lines.minorX, "bg-chart-grid opacity-50", "minor")}
      {vertical(lines.majorX, "bg-chart-grid", "x")}
      {horizontal(lines.majorY, "bg-chart-grid", "y")}
      {vertical(inner(lines.axisX), "bg-chart-axis", "zero-x")}
      {horizontal(inner(lines.axisY), "bg-chart-axis", "zero-y")}
      <div className="absolute inset-0 border border-chart-axis" />
    </div>
  )
}

/** One reference stroke (docs/CHARTS.md 2.7): 1.5 px dashed in `--muted-foreground`. */
const REFERENCE = {
  fill: "none",
  stroke: "var(--muted-foreground)",
  strokeWidth: 1.5,
  strokeDasharray: "6 4",
} as const

/** Axis titles, tick labels, metadata and marks of an XY row (particle motion or spectra). */
export function XyChrome({
  row,
  index,
  rowTop,
  rowH,
  plotWidth,
  locale,
}: {
  row: Row
  index: number
  rowTop: number
  rowH: number
  plotWidth: number
  locale: Locale
}) {
  const { offsetSeconds } = useTimeZone()
  const xy = row.xy
  if (row.mode !== "xy" || !xy || !(rowH > 0) || !(plotWidth > 0)) {
    return null
  }
  const t = (key: string) => translate(locale, key)
  if (row.count === 0) {
    const text =
      xy.kind === "particle" && xy.missing.length > 0
        ? fill(t("xy.missing"), { channels: xy.missing.join(", ") })
        : t("xy.no_samples")
    return (
      <div
        data-ui="label"
        data-xy-message={xy.kind}
        className="pointer-events-none absolute flex items-center justify-center px-3 text-center text-ui-sm text-muted-foreground"
        style={{ top: rowTop, height: rowH, left: 0, width: plotWidth }}
      >
        {text}
      </div>
    )
  }
  const kind = kindOf(xy)
  const layout = xyLayout(kind, plotWidth, rowH, uiFontPx("micro"))
  const m = layout.metrics
  const scale = scaleOf(xy)
  const ticks = xyTicks(scale, layout)
  const places = xyTitlePlaces(layout, plotWidth, rowH)
  const xTitle = t(xy.xLabel)
  let xMarks = axisTickMarks(ticks, "x", layout, scale, plotWidth)
  const yMarks = axisTickMarks(ticks, "y", layout, scale, plotWidth)
  if (kind === "spectra" && layout.compact && places.x.align === "center") {
    // The end labels share the x title's line: keep them off the title.
    const half = Math.min(places.x.maxWidth, xTitle.length * m.charPx) / 2 + 4
    const center = places.x.center
    xMarks = xMarks.filter((mark) => {
      const width = mark.text.length * m.charPx
      const left =
        mark.anchor === "start"
          ? mark.x
          : mark.anchor === "end"
            ? mark.x - width
            : mark.x - width / 2
      return left + width < center - half || left > center + half
    })
  }
  const span = windowText(xy, offsetSeconds)
  const filter = xy.filter ? filterLabel(xy.filter, t) : null
  const channels = channelsText(xy, row.label)
  const lineStyle = { height: m.line, lineHeight: `${m.line}px` }

  const ticksShown = (
    [
      ["x", xMarks],
      ["y", yMarks],
    ] as const
  ).flatMap(([axis, marks]) =>
    marks.map((mark) => (
      <span
        key={`${axis}-${mark.text}-${mark.x}-${mark.y}`}
        data-ui="label"
        data-xy-tick={axis}
        data-xy-row={index}
        className="pointer-events-none absolute font-mono text-micro whitespace-nowrap text-muted-foreground tabular-nums"
        style={tickStyle(mark, axis, rowTop, m.labelH)}
      >
        {mark.text}
      </span>
    ))
  )

  const xTitleShown =
    places.x.maxWidth > 0 ? (
      <span
        data-ui="label"
        data-xy-title="x"
        data-xy-row={index}
        className="pointer-events-none absolute truncate text-micro whitespace-nowrap text-muted-foreground"
        style={
          places.x.align === "center"
            ? {
                ...lineStyle,
                top: rowTop + places.x.top,
                left: places.x.center,
                maxWidth: places.x.maxWidth,
                transform: "translateX(-50%)",
              }
            : {
                ...lineStyle,
                top: rowTop + places.x.top,
                left: places.x.left,
                maxWidth: places.x.maxWidth,
              }
        }
      >
        {xTitle}
      </span>
    ) : null

  /** The title and metadata on one line across the top of the row. */
  const header = (title: ReactNode, meta: string[], legend: boolean) =>
    places.header === null ? null : (
      <div
        className="pointer-events-none absolute flex items-center gap-2"
        style={{
          ...lineStyle,
          top: rowTop + places.header,
          left: 4,
          width: Math.max(0, plotWidth - 8),
        }}
      >
        {title}
        {meta.length > 0 ? (
          <span
            data-ui="label"
            data-xy-meta
            data-xy-row={index}
            className="min-w-0 flex-1 truncate text-micro whitespace-nowrap text-muted-foreground"
          >
            {meta.join(" · ")}
          </span>
        ) : (
          <span className="flex-1" />
        )}
        {legend ? <Legend t={t} /> : null}
      </div>
    )

  if (kind === "spectra") {
    const peak = xy.peak
    const marks = spectraMarks(
      scale,
      layout,
      xy.references,
      peak,
      peak
        ? fill(t("xy.peak"), {
            freq: formatSignificant(peak[0], 3),
            db: formatDb(peak[1]),
          })
        : ""
    )
    const meta = present([
      channels,
      span,
      welchText(xy, t),
      filter,
      responseText(xy, t),
    ])
    return (
      <>
        {header(
          <span
            data-ui="label"
            data-xy-title="y"
            data-xy-row={index}
            className="min-w-0 shrink truncate text-micro font-semibold whitespace-nowrap text-foreground"
          >
            {t(xy.yLabel)}
          </span>,
          meta,
          false
        )}
        {xTitleShown}
        {ticksShown}
        <svg
          aria-hidden="true"
          className="pointer-events-none absolute"
          style={{ left: 0, top: rowTop, width: plotWidth, height: rowH }}
        >
          {marks.references.map((mark) => (
            <polyline
              key={mark.name}
              data-xy-reference={mark.name}
              points={mark.path.map(([x, y]) => `${x},${y}`).join(" ")}
              {...REFERENCE}
            />
          ))}
          {marks.peak ? (
            <circle
              data-xy-peak
              cx={marks.peak.at[0]}
              cy={marks.peak.at[1]}
              r={4}
              fill="var(--trace)"
              stroke="var(--background)"
              strokeWidth={2}
            />
          ) : null}
        </svg>
        {marks.references.map((mark) =>
          mark.label ? (
            <PlateLabel
              key={`label-${mark.name}`}
              label={mark.label}
              rowTop={rowTop}
              kind="reference"
            />
          ) : null
        )}
        {marks.peak?.label ? (
          <PlateLabel
            label={marks.peak.label}
            rowTop={rowTop}
            kind="peak"
            strong
          />
        ) : null}
      </>
    )
  }

  const marks = particleMarks(
    scale,
    layout,
    row.samples,
    row.count,
    xy.event ? xy.event.backAzimuthDeg : null,
    bazText(xy, t)
  )
  const title = t("wave.kind_particle")
  const event = eventText(xy, t)
  const side = places.side
  let sideBlock: ReactNode = null
  if (side) {
    // Most important first; shown in reading order, as many as fit.
    const lines: { key: string; node: ReactNode; rank: number }[] = [
      {
        key: "title",
        rank: 0,
        node: <span className="font-semibold text-foreground">{title}</span>,
      },
      { key: "channels", rank: 1, node: channels },
      ...(span ? [{ key: "window", rank: 3, node: span }] : []),
      ...(filter ? [{ key: "filter", rank: 5, node: filter }] : []),
      ...(event ? [{ key: "event", rank: 4, node: event }] : []),
      { key: "legend", rank: 2, node: <Legend t={t} /> },
    ]
    const room = Math.floor(side.height / m.line)
    const kept = new Set(
      [...lines]
        .sort((a, b) => a.rank - b.rank)
        .slice(0, Math.max(0, room))
        .map((line) => line.key)
    )
    sideBlock = (
      <div
        data-xy-side
        className="pointer-events-none absolute flex flex-col text-micro text-muted-foreground"
        style={{ top: rowTop + side.top, left: side.left, width: side.width }}
      >
        {lines
          .filter((line) => kept.has(line.key))
          .map((line) =>
            line.key === "legend" ? (
              <div key={line.key} className="flex" style={lineStyle}>
                {line.node}
              </div>
            ) : (
              <span
                key={line.key}
                data-ui="label"
                data-xy-meta={line.key}
                data-xy-row={index}
                className="truncate whitespace-nowrap"
                style={lineStyle}
              >
                {line.node}
              </span>
            )
          )}
      </div>
    )
  }
  const surface = "var(--background)"
  return (
    <>
      {header(
        <span
          data-ui="label"
          data-xy-heading
          data-xy-row={index}
          className="min-w-0 shrink truncate text-micro font-semibold whitespace-nowrap text-foreground"
        >
          {title}
        </span>,
        present([channels, span, filter, event]),
        true
      )}
      {sideBlock}
      <span
        data-ui="label"
        data-xy-title="y"
        data-xy-row={index}
        className="pointer-events-none absolute truncate text-micro whitespace-nowrap text-muted-foreground"
        style={{
          ...lineStyle,
          top: rowTop + places.y.top,
          left: places.y.left,
          maxWidth: Math.max(0, plotWidth - places.y.left - 4),
        }}
      >
        {t(xy.yLabel)}
      </span>
      {xTitleShown}
      {ticksShown}
      <svg
        aria-hidden="true"
        className="pointer-events-none absolute"
        style={{ left: 0, top: rowTop, width: plotWidth, height: rowH }}
      >
        {marks.baz ? (
          <line
            data-xy-baz
            x1={marks.baz.from[0]}
            y1={marks.baz.from[1]}
            x2={marks.baz.to[0]}
            y2={marks.baz.to[1]}
            {...REFERENCE}
          />
        ) : null}
        {marks.start ? (
          <g data-xy-start>
            <circle
              cx={marks.start[0]}
              cy={marks.start[1]}
              r={6.5}
              fill={surface}
            />
            <circle
              cx={marks.start[0]}
              cy={marks.start[1]}
              r={3.5}
              fill={surface}
              stroke="var(--trace)"
              strokeWidth={2}
            />
          </g>
        ) : null}
        {marks.end ? (
          <g data-xy-end>
            <circle
              cx={marks.end[0]}
              cy={marks.end[1]}
              r={6.5}
              fill={surface}
            />
            <circle
              cx={marks.end[0]}
              cy={marks.end[1]}
              r={4.5}
              fill="var(--trace)"
            />
          </g>
        ) : null}
      </svg>
      {marks.baz?.label ? (
        <PlateLabel label={marks.baz.label} rowTop={rowTop} kind="baz" />
      ) : null}
    </>
  )
}
