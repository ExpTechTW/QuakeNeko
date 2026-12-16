import { TriangleAlertIcon } from "lucide-react"

import { useResolvedTheme } from "@/components/theme-provider.tsx"
import type { MonitorPickItem } from "@/engine/client.ts"
import type { Row } from "@/engine/frame.ts"
import type { Locale } from "@/i18n/index.ts"
import { useWorkspace } from "@/state/provider.tsx"
import { cn } from "cn"
import type { ReadRow } from "./heads.ts"
import { markerLayout, type CoverageCaption } from "./interact.ts"
import {
  ARRIVAL_OPACITY,
  ARRIVAL_STALE_OPACITY,
  arrivalColor,
  markColor,
  markLabel,
  phaseColor,
  type WaveMark,
} from "./marks.ts"
import { freqTickPlaces } from "./spectro.ts"
import type { Edges } from "./stageGeometry.ts"
import { XyChrome } from "./XyChrome.tsx"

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
          return [{ pick, leftPercent }]
        })
      : []
  const band = { top, height: rowPx }
  return (
    <>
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
      {row.mode === "spectrogram" && row.grid
        ? freqTickPlaces(
            row.grid.freqTicks,
            row.grid.fMax,
            rowPx,
            12,
            row.grid.fMin
          ).map((place) => (
            <span
              key={`f-${place.text}`}
              data-ui="label"
              data-freq
              className="pointer-events-none absolute left-1 z-[5] rounded-sm bg-black/55 px-0.5 font-mono text-micro leading-[12px] whitespace-nowrap text-white"
              style={{
                top: top + place.top * rowPx,
                transform: "translateY(-50%)",
              }}
            >
              {place.text}
            </span>
          ))
        : null}
      {visibleAutoPicks.map(({ pick, leftPercent }) => {
        const color = phaseColor(pick.phase)
        const associated = pick.auto_id !== null
        const filled = associated && pick.nslc === row.label
        const opacity = associated ? 1 : 0.85
        return (
          <div
            key={pick.id}
            data-auto-pick={pick.phase}
            data-auto-pick-id={pick.id}
            data-associated={associated ? "true" : "false"}
            className="pointer-events-none absolute z-[2]"
            style={{
              ...band,
              left: `${leftPercent}%`,
            }}
          >
            <span
              className="absolute inset-y-0"
              style={
                associated
                  ? {
                      left: 0,
                      width: 1,
                      backgroundColor: color,
                      opacity,
                    }
                  : {
                      left: 0,
                      width: 0,
                      borderLeft: `1px dashed ${color}`,
                      opacity,
                    }
              }
            />
            <span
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
                      backgroundColor: "var(--background)",
                      color,
                      border: `1px solid ${color}`,
                    }),
              }}
            >
              {pick.phase}
            </span>
          </div>
        )
      })}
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
            {mark.showLabel ? (
              <span
                className="absolute bottom-[3px] left-[3px] font-mono text-micro leading-none font-medium"
                style={{ color: arrivalColor(mark.phase) }}
              >
                ~{mark.phase}
              </span>
            ) : null}
          </div>
        )
      )}
    </>
  )
}

/**
 * One pick marker (docs/DESIGN.md, "Workspace", Display): the current
 * event's in its phase colour, another event's at 45% opacity with the event
 * number (`P·2`), an unassociated one as a grey dashed line (`P?`). The label
 * is filled on the channel the pick was made on, outlined on the station's
 * other rows. The hovered pick is thicker; the selected one has a ring.
 */
function PickMark({
  mark,
  leftPercent,
  band,
  ink,
  highlighted,
  selected,
}: {
  mark: WaveMark
  leftPercent: number
  band: { top: number; height: number }
  ink: "filled" | "outlined"
  highlighted: boolean
  selected: boolean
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
      data-pick={mark.phase}
      data-pick-id={mark.id}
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
