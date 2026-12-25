import { TriangleAlertIcon } from "lucide-react"

import { useResolvedTheme } from "@/components/theme-provider.tsx"
import type { MonitorPickItem } from "@/engine/client.ts"
import type { Row, SpectroGrid } from "@/engine/frame.ts"
import { translate, type Locale } from "@/i18n/index.ts"
import { useWorkspace } from "@/state/provider.tsx"
import { cn } from "cn"
import type { ReadRow } from "./heads.ts"
import { markerLayout, type CoverageCaption } from "./interact.ts"
import {
  ARRIVAL_OPACITY,
  ARRIVAL_STALE_OPACITY,
  arrivalColor,
  autoPickMark,
  markColor,
  markLabel,
  type WaveMark,
} from "./marks.ts"
import { amplitudeTicks, traceInsetPx, zeroLineY } from "./rowAxis.ts"
import { spectroAxisLayout } from "./spectro.ts"
import type { Edges } from "./stageGeometry.ts"
import { gridLines, timeRowRuns, type TimeStrip } from "./timeStrip.ts"
import { XyChrome, XyGrid } from "./XyChrome.tsx"

/** A spectrogram row at least this tall names its colour scale's reference on the plot. */
const SPECTRO_REF_MIN_PX = 48

/**
 * One row's read state while a job runs (DESIGN.md "Read heads"): the parts
 * the engine has not read are drawn at 70% (a 30% veil of the plot
 * background, which is what dimming the canvas did), and the head is a 1 px
 * accent line at the reported position. It sits right above the canvas and
 * under every mark. It moves only when a notice moves it; `moving` allows a
 * 120 ms slide then (none while live or while the view moves, where it would
 * trail the traces, and none under reduced motion).
 */
export function ReadOverlay({
  label,
  read,
  top,
  rowPx,
  moving,
}: {
  label: string
  read: ReadRow
  top: number
  rowPx: number
  moving: boolean
}) {
  const motion = moving
    ? "transition-[left,width] duration-[120ms] ease-linear motion-reduce:transition-none"
    : undefined
  return (
    <div
      data-row-state={read.state}
      data-read-row={label}
      data-station={read.station}
      className="pointer-events-none absolute inset-x-0"
      style={{ top, height: rowPx }}
    >
      {read.dims.map((span) => (
        <div
          key={span.left === 0 ? "lead" : "tail"}
          data-read-dim
          className={cn("absolute inset-y-0 bg-background opacity-30", motion)}
          style={{ left: `${span.left}%`, width: `${span.width}%` }}
        />
      ))}
      {read.head !== null ? (
        <div
          data-read-head
          data-station={read.station}
          className={cn("absolute inset-y-0 w-px bg-accent", motion)}
          style={{ left: `${read.head}%` }}
        />
      ) : null}
    </div>
  )
}

/**
 * The style that brings what is placed from a time strip's origin into the
 * plot. Nothing for a strip that starts at the plot's left edge.
 */
export function stripShift(shift: number): { transform: string } | undefined {
  return shift === 0 ? undefined : { transform: `translateX(${-shift}px)` }
}

/**
 * The grid behind the traces (docs/CHARTS.md 2.4), under the canvas, whose
 * clear colour is transparent: down the visible time rows a 1 px line in
 * `--chart-grid` at each major tick of `strip`, and on a time series at least
 * 40 px tall whose range holds zero, the zero line. Spectra and
 * particle-motion rows get their own grid and frame (`XyGrid`) in this same
 * layer, so the canvas holds only data.
 *
 * The time lines are plain boxes, in one box that a live step moves. A CSS
 * gradient is no cheaper way to draw them: WebKit converts its colours anew
 * for each one on every repaint.
 */
export function PlotGrid({
  rows,
  first,
  last,
  rowPx,
  strip,
  dpr,
  plotWidth,
}: {
  rows: Row[]
  first: number
  last: number
  rowPx: number
  strip: TimeStrip
  dpr: number
  /** CSS pixels, for the XY rows' layout. */
  plotWidth: number
}) {
  const lines = gridLines(strip.lines, dpr, strip.shift)
  const inset = traceInsetPx(rowPx, dpr)
  const end = Math.min(rows.length - 1, last)
  const items = []
  for (let index = Math.max(0, first); index <= end; index += 1) {
    const row = rows[index]
    if (!row) {
      continue
    }
    if (row.mode === "xy") {
      items.push(
        <XyGrid
          key={`grid-${index}-${row.label}`}
          row={row}
          rowTop={index * rowPx}
          rowH={rowPx}
          plotWidth={plotWidth}
          dpr={dpr}
        />
      )
      continue
    }
    const zero = zeroLineY(row, rowPx, inset)
    if (zero === null) {
      continue
    }
    items.push(
      <div
        key={`grid-${index}-${row.label}`}
        data-grid-row={row.label}
        aria-hidden
        className="pointer-events-none absolute inset-x-0"
        style={{ top: index * rowPx, height: rowPx }}
      >
        <div
          data-zero-line
          className="absolute inset-x-0 h-px bg-chart-axis"
          style={{ top: Math.round((zero - 0.5) * dpr) / dpr }}
        />
      </div>
    )
  }
  return (
    <>
      <div
        data-time-grid
        aria-hidden
        className="pointer-events-none absolute inset-0"
        style={stripShift(strip.shift)}
      >
        {timeRowRuns(rows, first, last).flatMap((run, nth) =>
          lines.map((line) => (
            <div
              key={`${nth}-${line.t}`}
              className="absolute w-px bg-chart-grid"
              style={{
                left: line.left,
                top: run.first * rowPx,
                height: run.count * rowPx,
              }}
            />
          ))
        )}
      </div>
      {items}
    </>
  )
}

/**
 * Isolated crosshair overlay subscribed to `cursor` so horizontal pointer
 * movement does not re-render `WaveStage` or any row/pick overlays.
 */
export function CrosshairLayer({
  rows,
  first,
  last,
  rowPx,
  edges,
}: {
  rows: Row[]
  first: number
  last: number
  rowPx: number
  edges: Edges
}) {
  const cursor = useWorkspace((state) => state.cursor)
  if (!cursor || !Number.isFinite(cursor.t) || !(edges.span > 0)) {
    return null
  }
  const crossX = ((cursor.t - edges.left) / edges.span) * 100
  if (crossX < 0 || crossX > 100) {
    return null
  }
  const end = Math.min(rows.length - 1, last)
  const items = []
  for (let index = Math.max(0, first); index <= end; index++) {
    const row = rows[index]
    if (row && row.mode !== "xy") {
      items.push(
        <div
          key={`cross-${index}-${row.label}`}
          data-crosshair
          className="pointer-events-none absolute z-[5] w-px bg-foreground/50"
          style={{ top: index * rowPx, height: rowPx, left: `${crossX}%` }}
        />
      )
    }
  }
  return <>{items}</>
}

/** Marks of one visible row: coverage captions, picks, arrivals and axes chrome. */
export function RowOverlay({
  row,
  index,
  top,
  rowPx,
  plotWidth,
  edges,
  placed,
  captionText,
  marks,
  autoPicks,
  hovered,
  selected,
  preview,
  stale,
  locale,
  stopped = null,
  charPx,
  labelPx,
  dpr,
}: {
  row: Row
  index: number
  top: number
  rowPx: number
  plotWidth: number
  edges: Edges
  placed: {
    caption: CoverageCaption
    left: number
    width: number
    t0: number
  }[]
  captionText: (caption: CoverageCaption) => string
  /** The workspace picks of this row's station. */
  marks: WaveMark[]
  /** Live auto-monitor P/S picks of this row's station. */
  autoPicks: MonitorPickItem[]
  hovered: string | null
  selected: string | null
  preview: { id: string; time: number } | null
  stale: boolean
  locale: Locale
  /**
   * Set when the live row's data stopped: whole seconds since its newest
   * sample and the words for it, drawn at the row's right end.
   */
  stopped?: { seconds: number; text: string } | null
  /** One mono label character's width (the time axis's). */
  charPx: number
  /** One micro label's line height. */
  labelPx: number
  /** Device pixels per CSS pixel, for the renderers' margin. */
  dpr: number
}) {
  const theme = useResolvedTheme()
  if (row.mode === "xy") {
    return (
      <XyChrome
        row={row}
        index={index}
        rowTop={top}
        rowH={rowPx}
        plotWidth={plotWidth}
        locale={locale}
      />
    )
  }
  const shown = preview
    ? marks.map((mark) =>
        mark.id === preview.id ? { ...mark, time: preview.time } : mark
      )
    : marks
  const laid = markerLayout(row, shown, edges)
  const visibleAutoPicks =
    edges.span > 0 && autoPicks.length > 0
      ? autoPicks.flatMap((pick) => {
          const leftPercent = ((pick.time - edges.left) / edges.span) * 100
          if (leftPercent < 0 || leftPercent > 100) {
            return []
          }
          if (
            shown.some(
              (m) =>
                m.phase === pick.phase && Math.abs(m.time - pick.time) <= 0.5
            )
          ) {
            return []
          }
          return [{ mark: autoPickMark(pick), leftPercent }]
        })
      : []
  const band = { top, height: rowPx }
  // Limits and zero at the right edge; zero gives way to a stopped row's
  // warning at the same height.
  const amplitude = amplitudeTicks(
    row,
    rowPx,
    traceInsetPx(rowPx, dpr),
    labelPx,
    stopped === null
  )
  return (
    <>
      {amplitude.map((tick) => (
        <span
          key={`amp-${tick.text}-${tick.y}`}
          data-amplitude-tick={tick.text}
          className="pointer-events-none absolute right-0.5 z-[1] rounded-[2px] bg-panel/70 px-0.5 font-mono text-micro leading-[1.3] whitespace-nowrap text-muted-foreground tabular-nums"
          style={{ top: top + tick.center, transform: "translateY(-50%)" }}
        >
          {tick.text}
        </span>
      ))}
      {stopped ? (
        <span
          data-ui="label"
          data-row-stopped={stopped.seconds}
          className="pointer-events-none absolute right-1 z-[6] inline-flex items-center gap-1 rounded-[3px] bg-panel/85 px-1 font-mono text-ui-sm leading-[16px] whitespace-nowrap text-warn tabular-nums"
          style={{ top: top + rowPx / 2, transform: "translateY(-50%)" }}
        >
          <TriangleAlertIcon aria-hidden="true" className="size-3" />
          {stopped.text}
        </span>
      ) : null}
      {placed.map((item) => (
        <div
          key={`cov-${item.caption}-${item.t0}`}
          data-coverage-label
          className={cn(
            "pointer-events-none absolute flex items-center justify-center text-ui-sm whitespace-nowrap",
            item.caption === "failed" ? "text-danger" : "text-muted-foreground"
          )}
          style={{ ...band, left: `${item.left}%`, width: `${item.width}%` }}
        >
          {captionText(item.caption)}
        </div>
      ))}
      {row.mode === "spectrogram" && row.grid ? (
        <SpectroAxis
          grid={row.grid}
          top={top}
          rowPx={rowPx}
          charPx={charPx}
          labelPx={labelPx}
          locale={locale}
          showRef={stopped === null}
        />
      ) : null}
      {/* The live monitor's picks, drawn by the review desk's rules. */}
      {visibleAutoPicks.map(({ mark, leftPercent }) => (
        <PickMark
          key={`auto-${mark.id}`}
          mark={mark}
          leftPercent={leftPercent}
          band={band}
          ink={mark.nslc === row.label ? "filled" : "outlined"}
          highlighted={false}
          selected={false}
          monitor
        />
      ))}
      {laid.map((mark) =>
        mark.kind === "pick" ? (
          <PickMark
            key={`pick-${mark.pick.id}`}
            mark={mark.pick}
            leftPercent={mark.leftPercent}
            band={band}
            ink={mark.ink}
            highlighted={hovered === mark.pick.id}
            selected={selected === mark.pick.id}
          />
        ) : (
          <div
            key={`arr-${mark.phase}-${mark.time}`}
            data-arrival={mark.phase}
            data-stale={stale ? "true" : "false"}
            className="pointer-events-none absolute z-[2] border-l border-dashed"
            style={{
              ...band,
              left: `${mark.leftPercent}%`,
              borderColor: arrivalColor(mark.phase),
              opacity: stale ? ARRIVAL_STALE_OPACITY : ARRIVAL_OPACITY[theme],
            }}
          >
            <span
              className="absolute bottom-[3px] left-[3px] font-mono text-micro leading-none font-medium"
              style={{ color: arrivalColor(mark.phase) }}
            >
              ~{mark.phase}
            </span>
          </div>
        )
      )}
    </>
  )
}

/**
 * A spectrogram row's frequency axis (docs/CHARTS.md 2.2): the title with its
 * unit written bottom to top at the plot's left edge when the row holds it
 * (else the top tick carries `Hz`), the tick labels beside it through the
 * collision filter, and the colour scale's reference (`dB re 1 count²/Hz`,
 * the engine's PSD of counts) at the top right. Each on a plate of the panel
 * colour, so it reads over any colormap.
 */
function SpectroAxis({
  grid,
  top,
  rowPx,
  charPx,
  labelPx,
  locale,
  showRef,
}: {
  grid: SpectroGrid
  top: number
  rowPx: number
  charPx: number
  labelPx: number
  locale: Locale
  showRef: boolean
}) {
  const t = (key: string) => translate(locale, key)
  const title = t("wave.axis_frequency")
  const { hasTitle, places, labelLeft, titleCentre } = spectroAxisLayout(
    grid,
    rowPx,
    title,
    charPx,
    labelPx
  )
  return (
    <>
      {hasTitle ? (
        // Turned a quarter about its own centre, which sits in the gutter
        // left of the tick labels: one line (`labelPx`) wide, read bottom
        // to top. A plain rotation, not a vertical writing mode, so the box
        // is that wide in every engine and Chinese turns with the Latin.
        <span
          data-freq-title
          className="pointer-events-none absolute z-[5] block rounded-[2px] bg-panel/70 px-1 text-micro leading-[1.3] whitespace-nowrap text-foreground"
          style={{
            left: titleCentre,
            top: top + rowPx / 2,
            transform: "translate(-50%, -50%) rotate(-90deg)",
          }}
        >
          {title}
        </span>
      ) : null}
      {places.map((place) => (
        <span
          key={`f-${place.text}`}
          data-ui="label"
          data-freq
          className="pointer-events-none absolute z-[5] rounded-[2px] bg-panel/70 px-0.5 font-mono text-micro leading-[1.3] whitespace-nowrap text-foreground"
          style={{
            left: labelLeft,
            top: top + place.top * rowPx,
            transform: "translateY(-50%)",
          }}
        >
          {place.text}
        </span>
      ))}
      {showRef && grid.freqTicks.length > 0 && rowPx >= SPECTRO_REF_MIN_PX ? (
        <span
          data-spectro-ref
          className="pointer-events-none absolute right-0.5 z-[5] rounded-[2px] bg-panel/70 px-0.5 font-mono text-micro leading-[1.3] whitespace-nowrap text-foreground"
          style={{ top: top + 2 }}
        >
          {t("wave.spectro_db_ref")}
        </span>
      ) : null}
    </>
  )
}

/**
 * One pick marker (docs/DESIGN.md, "Workspace", Display): the current
 * event's in its phase colour, another event's at 45% opacity with the event
 * number (`P·2`), an unassociated one as a grey dashed line (`P?`). The label
 * is filled on the channel the pick was made on, outlined on the station's
 * other rows. The hovered pick is thicker; the selected one has a ring.
 *
 * The live monitor's picks (`monitor`) are drawn the same way; they carry
 * `data-auto-pick`, `data-auto-pick-id` and `data-associated` instead of
 * `data-pick` and `data-pick-id`, which stay the workspace's.
 */
function PickMark({
  mark,
  leftPercent,
  band,
  ink,
  highlighted,
  selected,
  monitor = false,
}: {
  mark: WaveMark
  leftPercent: number
  band: { top: number; height: number }
  ink: "filled" | "outlined"
  highlighted: boolean
  selected: boolean
  monitor?: boolean
}) {
  const color = markColor(mark)
  const filled = highlighted || ink === "filled"
  const dashed = mark.owner === "unassociated"
  const width = highlighted ? 3 : 1
  // On the children, not the zero-width box: over the WebGL canvas WebKit
  // composites that box apart and draws its overflowing children unfaded.
  const opacity = mark.owner === "other" ? 0.45 : 1
  return (
    <div
      data-pick={monitor ? undefined : mark.phase}
      data-pick-id={monitor ? undefined : mark.id}
      data-auto-pick={monitor ? mark.phase : undefined}
      data-auto-pick-id={monitor ? mark.id : undefined}
      data-associated={
        monitor ? (mark.owner === "unassociated" ? "false" : "true") : undefined
      }
      data-owner={mark.owner}
      data-event-number={mark.number ?? undefined}
      data-ink={ink}
      data-highlighted={highlighted ? "true" : "false"}
      data-selected={selected ? "true" : "false"}
      className={cn(
        "pointer-events-none absolute",
        selected ? "z-[4]" : mark.owner === "current" ? "z-[3]" : "z-[2]"
      )}
      style={{
        ...band,
        left: `${leftPercent}%`,
      }}
    >
      <span
        data-pick-line={dashed ? "dashed" : "solid"}
        className="absolute inset-y-0"
        style={
          dashed
            ? {
                left: highlighted ? -1 : 0,
                width: 0,
                borderLeft: `${width}px dashed ${color}`,
                opacity,
              }
            : {
                left: highlighted ? -1 : 0,
                width,
                backgroundColor: color,
                opacity,
              }
        }
      />
      <span
        data-pick-label
        className="absolute top-[2px] left-[3px] rounded-[2px] px-[3px] font-mono text-micro leading-[13px] font-semibold whitespace-nowrap"
        style={{
          opacity,
          ...(filled
            ? {
                backgroundColor: color,
                color: "var(--background)",
                border: `1px solid ${color}`,
              }
            : {
                border: `1px solid ${color}`,
                color,
                backgroundColor:
                  "color-mix(in srgb, var(--background) 75%, transparent)",
              }),
          ...(selected
            ? { outline: "1px solid var(--foreground)", outlineOffset: 1 }
            : {}),
        }}
      >
        {markLabel(mark)}
      </span>
    </div>
  )
}
