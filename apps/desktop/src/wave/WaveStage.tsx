import { useEffect, useRef, useState, type ReactNode, type RefObject } from "react"
import { ContextMenu } from "@base-ui/react/context-menu"
import { Menu } from "@base-ui/react/menu"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button, buttonVariants } from "@/components/ui/button.tsx"
import type {
  EngineClient,
  EventCommand,
  Nslc,
  RowKind,
  TimeWindow,
  WaveFilter,
} from "@/engine/client.ts"
import type { Frame, Row, XyAxes } from "@/engine/frame.ts"
import { fill, translate, type Locale } from "@/i18n/index.ts"
import { readHintDismissed, writeHintDismissed } from "@/shell/hint.ts"
import { cn } from "cn"
import {
  freqTickPlaces,
  rememberSpectro,
  spectroCell,
  type SpectroCopy,
} from "./spectro.ts"
import { axisTickMarks, xyFromPointer, xyPlotRect } from "./xy.ts"
import { WaveCanvas } from "./WaveCanvas.tsx"
import {
  analyzeSelection,
  captionFits,
  clampSpan,
  coverageCaption,
  formatClock,
  formatValue,
  keptTickLabels,
  liveEdgesAt,
  markerLayout,
  nearestPick,
  panBy,
  rowAt,
  rowLabel,
  rowParts,
  sampleValue,
  clampEdgesToNow,
} from "./interact.ts"
import { formatSpan } from "./span.ts"

const FILTERS: WaveFilter[] = ["none", "highpass", "bandpass"]

type PickEdit =
  Extract<EventCommand, { nslc: Nslc }> extends infer Command
    ? Command extends { nslc: Nslc }
      ? Omit<Command, "nslc">
      : never
    : never

export function WaveStage({
  engine,
  frame,
  arrivedAt,
  locale,
  filter,
  onFilter,
  timeWindow,
  onTimeWindow,
  onWidth,
  analyzing,
  visibleEdgesRef,
  onAnalyzeWindow,
  onPlacePick,
  onEditPick,
  onEventCommand,
  kinds,
  selected,
  onSelect,
  onOpenHelicorder,
  onRemoveRow,
  onRowKind,
  active,
  locked,
  jobBar,
}: {
  engine: EngineClient
  frame: Frame | null
  arrivedAt: number
  locale: Locale
  filter: WaveFilter
  onFilter: (filter: WaveFilter) => void
  timeWindow: TimeWindow
  onTimeWindow: (window: TimeWindow) => void
  onWidth: (px: number) => void
  analyzing: boolean
  visibleEdgesRef: RefObject<{ left: number; span: number }>
  onAnalyzeWindow: (t0: number, t1: number) => void
  onPlacePick: (row: number, phase: "P" | "S", time: number) => void
  onEditPick: (row: number, command: PickEdit) => void
  onEventCommand: (command: EventCommand) => void
  kinds: RowKind[]
  selected: number | null
  onSelect: (index: number) => void
  onOpenHelicorder: (index: number) => void
  onRemoveRow: (index: number) => void
  onRowKind: (index: number | null, kind: RowKind) => void
  active: boolean
  locked: boolean
  jobBar: ReactNode
}) {
  const t = (key: string) => translate(locale, key)
  const { offsetSeconds } = useTimeZone()
  const [hover, setHover] = useState<number | null>(null)
  const [plotHeight, setPlotHeight] = useState(0)
  const [plotWidth, setPlotWidth] = useState(0)
  const [override, setOverride] = useState<{
    left: number
    span: number
  } | null>(null)
  const [liveTick, setLiveTick] = useState(0)
  const [crosshair, setCrosshair] = useState<{
    x: number
    y: number
    time: number
    row: number
  } | null>(null)
  const [tool, setTool] = useState<"cursor" | "P" | "S">("cursor")
  const [hintDismissed, setHintDismissed] = useState(() => readHintDismissed())
  const spectroCopies = useRef<(SpectroCopy | null)[]>([])
  const [dragPreview, setDragPreview] = useState<{
    row: number
    phase: "P" | "S"
    time: number
  } | null>(null)
  const plotRef = useRef<HTMLDivElement>(null)
  const pickDrag = useRef<{
    row: number
    phase: "P" | "S"
    time: number
    startX: number
  } | null>(null)
  const dragPreviewRef = useRef(dragPreview)
  dragPreviewRef.current = dragPreview
  const crosshairRef = useRef(crosshair)
  crosshairRef.current = crosshair
  const onPlacePickRef = useRef(onPlacePick)
  onPlacePickRef.current = onPlacePick
  const onEditPickRef = useRef(onEditPick)
  onEditPickRef.current = onEditPick
  const onEventCommandRef = useRef(onEventCommand)
  onEventCommandRef.current = onEventCommand
  const frameRef = useRef(frame)
  frameRef.current = frame
  const edgesRef = useRef({ left: 0, span: 120 })
  const drag = useRef<{ x: number; left: number; span: number } | null>(null)
  const [menuRow, setMenuRow] = useState<number | null>(null)
  const [selection, setSelection] = useState<{ x0: number; x1: number } | null>(
    null
  )
  const selectDrag = useRef<{
    pointerId: number
    x0: number
    time0: number
    clientX0: number
    x1: number
    time1: number
    clientX1: number
  } | null>(null)
  const onTimeWindowRef = useRef(onTimeWindow)
  onTimeWindowRef.current = onTimeWindow
  const lockedRef = useRef(locked)
  lockedRef.current = locked

  useEffect(() => {
    if (!frame || timeWindow.kind !== "live") {
      return undefined
    }
    let raf = 0
    const loop = () => {
      setLiveTick((value) => value + 1)
      raf = requestAnimationFrame(loop)
    }
    raf = requestAnimationFrame(loop)
    return () => cancelAnimationFrame(raf)
  }, [arrivedAt, frame, timeWindow])

  useEffect(() => {
    if (!frame || !override || timeWindow.kind === "live") {
      return
    }
    const span = frame.t1 - frame.t0
    if (
      Math.abs(frame.t0 - override.left) < 0.05 &&
      Math.abs(span - override.span) < 0.05
    ) {
      setOverride(null)
    }
  }, [frame, override, timeWindow.kind])

  let edges = {
    left: 0,
    span: timeWindow.kind === "live" ? timeWindow.span_s : 120,
  }
  if (timeWindow.kind === "live" && frame) {
    const elapsed = arrivedAt === 0 ? 0 : (performance.now() - arrivedAt) / 1000
    edges = liveEdgesAt(frame.now, elapsed, timeWindow.span_s)
  } else if (override) {
    edges = override
  } else if (frame) {
    edges = { left: frame.t0, span: Math.max(frame.t1 - frame.t0, 0.05) }
  }
  edgesRef.current = edges
  visibleEdgesRef.current = edges
  void liveTick

  function pauseAt(next: { left: number; span: number }) {
    const span = clampSpan(next.span)
    // The engine shifts a window that ends past now, and a local view left
    // past now would never match the frame it gets back.
    const now = frame ? frame.now + (performance.now() - arrivedAt) / 1000 : NaN
    if (timeWindow.kind === "live" && next.left + span >= now) {
      return
    }
    const view = clampEdgesToNow({ left: next.left, span }, now)
    setOverride(view)
    onTimeWindowRef.current({
      kind: "fixed",
      t0: view.left,
      t1: view.left + span,
    })
  }

  useEffect(() => {
    if (!analyzing) {
      setTool("cursor")
    }
  }, [analyzing])

  const onRowKindRef = useRef(onRowKind)
  onRowKindRef.current = onRowKind
  const selectedRef = useRef(selected)
  selectedRef.current = selected

  useEffect(() => {
    const plot = plotRef.current
    if (!plot) {
      return undefined
    }
    const measure = () => {
      setPlotHeight(plot.clientHeight)
      setPlotWidth(plot.clientWidth)
    }
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(plot)
    return () => observer.disconnect()
  }, [])

  useEffect(() => {
    if (!active) {
      return undefined
    }
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape" && selectDrag.current) {
        const plot = plotRef.current
        const pointerId = selectDrag.current.pointerId
        selectDrag.current = null
        setSelection(null)
        if (plot?.hasPointerCapture(pointerId)) {
          plot.releasePointerCapture(pointerId)
        }
        event.preventDefault()
        return
      }
      if (event.metaKey || event.ctrlKey || event.altKey) {
        return
      }
      const target = event.target
      if (
        target instanceof HTMLElement &&
        (target.tagName === "INPUT" ||
          target.tagName === "TEXTAREA" ||
          target.isContentEditable)
      ) {
        return
      }
      if (event.key === "," || event.key === "w" || event.key === "W") {
        onRowKindRef.current(selectedRef.current, "wave")
        return
      }
      if (event.key === "/" || event.key === "g" || event.key === "G") {
        onRowKindRef.current(selectedRef.current, "spectrogram")
        return
      }
      if (event.key === ".") {
        onRowKindRef.current(selectedRef.current, "spectra")
        return
      }
      if (event.key === ";" || event.key === "o" || event.key === "O") {
        onRowKindRef.current(selectedRef.current, "particle_motion")
      }
    }
    window.addEventListener("keydown", onKey)
    return () => window.removeEventListener("keydown", onKey)
  }, [active])

  useEffect(() => {
    if (!analyzing) {
      return undefined
    }
    const editAtCrosshair = (key: string): PickEdit | null => {
      const hit = crosshairRef.current
      const drawn = frameRef.current
      const plot = plotRef.current
      const span = edgesRef.current.span
      if (!hit || !drawn || !plot || !(span > 0)) {
        return null
      }
      const row = drawn.rows[hit.row]
      if (!row) {
        return null
      }
      const pick = nearestPick(row, hit.time, plot.clientWidth / span)
      if (!pick || (pick.phase !== "P" && pick.phase !== "S")) {
        return null
      }
      const phase = pick.phase
      if (key === "u" || key === "U") {
        return { type: "set_polarity", phase, polarity: "Up" }
      }
      if (key === "d" || key === "D") {
        return { type: "set_polarity", phase, polarity: "Down" }
      }
      if (key === "n" || key === "N") {
        return { type: "set_polarity", phase, polarity: "Unknown" }
      }
      if (key.length === 1 && key >= "0" && key <= "4") {
        return { type: "set_weight", phase, weight: Number(key) }
      }
      if (key === "Delete" || key === "Backspace") {
        return { type: "delete_pick", phase }
      }
      return null
    }
    const onKey = (event: KeyboardEvent) => {
      const target = event.target
      if (
        target instanceof HTMLElement &&
        (target.tagName === "INPUT" ||
          target.tagName === "TEXTAREA" ||
          target.isContentEditable)
      ) {
        return
      }
      if (event.key === "Escape") {
        setTool("cursor")
        return
      }
      if (
        (event.metaKey || event.ctrlKey) &&
        (event.key === "z" || event.key === "Z")
      ) {
        event.preventDefault()
        if (!lockedRef.current) {
          onEventCommandRef.current(
            event.shiftKey ? { type: "redo" } : { type: "undo" }
          )
        }
        return
      }
      if (lockedRef.current) {
        return
      }
      const phase =
        event.key === "p" || event.key === "P"
          ? "P"
          : event.key === "s" || event.key === "S"
            ? "S"
            : null
      const hit = crosshairRef.current
      if (phase) {
        if (!hit) {
          return
        }
        onPlacePickRef.current(hit.row, phase, hit.time)
        return
      }
      const edit = editAtCrosshair(event.key)
      if (edit && hit) {
        onEditPickRef.current(hit.row, edit)
      }
    }
    window.addEventListener("keydown", onKey)
    return () => window.removeEventListener("keydown", onKey)
  }, [analyzing])

  function changeSpan(factor: number) {
    if (timeWindow.kind === "live") {
      onTimeWindow({
        kind: "live",
        span_s: clampSpan(timeWindow.span_s * factor),
      })
      return
    }
    const current = edgesRef.current
    const nextSpan = clampSpan(current.span * factor)
    const mid = current.left + current.span / 2
    pauseAt({ left: mid - nextSpan / 2, span: nextSpan })
  }

  function followLive() {
    setOverride(null)
    onTimeWindow({ kind: "live", span_s: edgesRef.current.span })
  }

  const rowCount = frame?.rows.length ?? 0
  spectroCopies.current = frame
    ? rememberSpectro(spectroCopies.current, frame.rows)
    : []
  const crossRow = frame && crosshair ? frame.rows[crosshair.row] : undefined
  const spectroCross = crossRow?.mode === "spectrogram"
  const xyCross = crossRow?.mode === "xy" ? crossRow.xy : undefined
  const xyHit =
    xyCross && crosshair && frame && plotWidth > 0 && plotHeight > 0
      ? xyFromPointer(
          crosshair.x,
          crosshair.y - (crosshair.row * plotHeight) / frame.rows.length,
          xyPlotRect(
            xyCross.kind === "particle" ? "particle" : "spectra",
            plotWidth,
            plotHeight / frame.rows.length
          ),
          xyCross
        )
      : null
  const rowBand = rowCount > 0 ? plotHeight / rowCount : 0
  const spectroFraction =
    crosshair && rowBand > 0
      ? 1 - (crosshair.y - crosshair.row * rowBand) / rowBand
      : 0
  const spectroRead =
    spectroCross && crossRow?.grid && crosshair && rowBand > 0
      ? spectroReadout(
          crossRow.grid.fMax,
          spectroCopies.current[crosshair.row] ?? null,
          crosshair.time,
          Math.min(1, Math.max(0, spectroFraction))
        )
      : null
  const crossValue =
    frame && crossRow && !spectroCross && !xyCross
      ? sampleValue(frame, crossRow, crosshair?.time ?? 0)
      : null
  const menuKind: RowKind = (menuRow === null ? undefined : kinds[menuRow]) ?? "wave"
  const menuLabel = menuRow === null ? undefined : frame?.rows[menuRow]?.label
  const canRemove =
    !analyzing &&
    kinds.length > 1 &&
    menuRow !== null &&
    menuRow < kinds.length

  const hintTitle = t("hint.title")
  const hintBody = t("hint.body")
  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col">
      {hintDismissed ? null : (
        <div
          data-hint
          title={`${hintTitle} ${hintBody}`}
          className="flex h-[30px] min-w-0 shrink-0 items-center gap-2 overflow-hidden border-b bg-panel px-2 text-[12px]"
        >
          <span data-ui="label" className="shrink-0 font-medium whitespace-nowrap">
            {hintTitle}
          </span>
          <span
            data-ui="label"
            className="min-w-0 flex-1 truncate whitespace-nowrap text-muted-foreground"
          >
            {hintBody}
          </span>
          <Button
            data-ui="control"
            size="xs"
            variant="outline"
            className="shrink-0"
            onClick={() => {
              writeHintDismissed()
              setHintDismissed(true)
            }}
          >
            {t("hint.dismiss")}
          </Button>
        </div>
      )}
      <div
        data-tool-strip
        className="flex h-[30px] shrink-0 items-center gap-1 border-b bg-panel px-2"
      >
        {analyzing ? (
          <div className="flex shrink-0 items-center">
            {(
              [
                ["cursor", t("waves.tool_cursor"), false],
                ["P", "P", true],
                ["S", "S", true],
              ] as const
            ).map(([value, label, key]) => (
              <Button
                key={value}
                size="xs"
                variant={tool === value ? "secondary" : "ghost"}
                data-ui="control"
                data-pick-tool={value}
                aria-pressed={tool === value}
                disabled={locked && key}
                title={locked && key ? t("event.busy") : undefined}
                className={key && tool !== value ? "text-dim" : undefined}
                onClick={() => setTool(value)}
              >
                {label}
              </Button>
            ))}
          </div>
        ) : null}
        <Button
          data-ui="control"
          size="icon-xs"
          variant="ghost"
          aria-label={t("action.zoom_out")}
          onClick={() => changeSpan(2)}
        >
          −
        </Button>
        <span
          data-ui="label"
          data-span
          className="shrink-0 px-1 font-mono whitespace-nowrap tabular-nums"
        >
          {formatSpan(edges.span, t)}
        </span>
        <Button
          data-ui="control"
          size="icon-xs"
          variant="ghost"
          aria-label={t("action.zoom_in")}
          onClick={() => changeSpan(0.5)}
        >
          +
        </Button>
        <Menu.Root>
          <Menu.Trigger
            data-ui="control"
            className={buttonVariants({ variant: "ghost", size: "xs" })}
          >
            {t(`filter.${filter}`)}
          </Menu.Trigger>
          <Menu.Portal>
            <Menu.Positioner>
              <Menu.Popup className="z-50 min-w-36 rounded-lg border bg-popover p-1 text-popover-foreground shadow-md">
                {FILTERS.map((item) => (
                  <Menu.Item
                    key={item}
                    className="cursor-default rounded-md px-2 py-1.5 text-sm outline-none data-highlighted:bg-muted"
                    onClick={() => onFilter(item)}
                  >
                    {t(`filter.${item}`)}
                  </Menu.Item>
                ))}
              </Menu.Popup>
            </Menu.Positioner>
          </Menu.Portal>
        </Menu.Root>
        <div className="min-w-0 flex-1" />
        {analyzing ? null : timeWindow.kind === "live" ? (
          <span
            data-ui="label"
            className="shrink-0 px-1 text-xs whitespace-nowrap text-muted-foreground"
          >
            {t("waves.live")}
          </span>
        ) : (
          <Button
            data-ui="control"
            size="xs"
            variant="ghost"
            onClick={followLive}
          >
            {t("waves.back_to_live")}
          </Button>
        )}
      </div>
      {jobBar}
      <ContextMenu.Root>
      <ContextMenu.Trigger
        className="flex min-h-0 flex-1"
        onContextMenu={(event) => {
          const rect = plotRef.current?.getBoundingClientRect()
          const row = rect
            ? rowAt(event.clientY, rect.top, rect.height, rowCount)
            : null
          setMenuRow(row)
          if (row === null) {
            event.preventDefault()
            event.preventBaseUIHandler()
          }
        }}
      >
        {kinds.length === 0 ? null : (
        <div
          data-row-column
          className="flex w-[112px] shrink-0 flex-col border-r"
        >
          {frame?.rows.map((row, index) => {
            const show = hover === index || selected === index
            const parts = rowParts(row.label)
            const half = Math.abs(row.yMax - row.yMin) / 2
            const latency =
              row.latencyS === null || !Number.isFinite(row.latencyS)
                ? "—"
                : fill(t("status.latency"), {
                    t: `${row.latencyS.toFixed(1)} s`,
                  })
            return (
              <button
                key={`${index}-${row.label}`}
                type="button"
                data-ui="control"
                data-row={row.label}
                data-selected={selected === index ? "true" : "false"}
                title={t("wave.row_menu_hint")}
                className="relative flex min-h-0 w-full flex-1 flex-col justify-center overflow-hidden px-2 text-left"
                onClick={() => onSelect(index)}
                onPointerEnter={() => setHover(index)}
                onPointerLeave={() =>
                  setHover((current) => (current === index ? null : current))
                }
              >
                {selected === index ? (
                  <span
                    data-row-accent
                    className="absolute inset-y-0 left-0 w-[2px] bg-accent"
                  />
                ) : null}
                <span className="flex min-w-0 items-baseline whitespace-nowrap text-[12px]">
                  <span data-row-station className="shrink-0 font-mono">
                    {parts.station}
                  </span>
                  {parts.channel ? (
                    <span data-row-channel className="ml-1 truncate text-dim">
                      {" "}
                      {parts.channel}
                    </span>
                  ) : null}
                </span>
                {show ? (
                  <span
                    data-row-meta
                    className="truncate text-[10px] whitespace-nowrap text-muted-foreground"
                  >
                    {row.rate.toFixed(0)} Hz · {latency} · ±{half.toFixed(2)}
                  </span>
                ) : null}
              </button>
            )
          })}
          <div className="h-5 shrink-0" />
        </div>
        )}
        <div className="flex min-w-0 flex-1 flex-col">
          <div
            ref={plotRef}
            data-plot
            data-locked={locked ? "true" : "false"}
            className={cn(
              "relative min-h-0 flex-1",
              locked && "cursor-progress"
            )}
            onPointerDown={(event) => {
              // Control-click opens the row menu on macOS.
              if (event.button !== 0 || event.ctrlKey) {
                return
              }
              if (locked && event.shiftKey) {
                return
              }
              const rect = event.currentTarget.getBoundingClientRect()
              if (analyzing && tool !== "cursor" && !locked) {
                if (
                  !frame ||
                  rect.width <= 0 ||
                  rect.height <= 0 ||
                  frame.rows.length === 0
                ) {
                  return
                }
                const fraction = (event.clientX - rect.left) / rect.width
                const time =
                  edgesRef.current.left + fraction * edgesRef.current.span
                const row = Math.min(
                  frame.rows.length - 1,
                  Math.max(
                    0,
                    Math.floor(
                      ((event.clientY - rect.top) / rect.height) *
                        frame.rows.length
                    )
                  )
                )
                onPlacePick(row, tool, time)
                return
              }
              if (
                analyzing &&
                tool === "cursor" &&
                frame &&
                rect.width > 0 &&
                rect.height > 0 &&
                frame.rows.length > 0 &&
                edgesRef.current.span > 0
              ) {
                const fraction = (event.clientX - rect.left) / rect.width
                const time =
                  edgesRef.current.left + fraction * edgesRef.current.span
                const row = Math.min(
                  frame.rows.length - 1,
                  Math.max(
                    0,
                    Math.floor(
                      ((event.clientY - rect.top) / rect.height) *
                        frame.rows.length
                    )
                  )
                )
                const pick = nearestPick(
                  frame.rows[row],
                  time,
                  rect.width / edgesRef.current.span
                )
                const phase: "P" | "S" | null =
                  pick?.phase === "P" ? "P" : pick?.phase === "S" ? "S" : null
                if (pick && phase) {
                  if (locked) {
                    return
                  }
                  event.currentTarget.setPointerCapture(event.pointerId)
                  pickDrag.current = {
                    row,
                    phase,
                    time: pick.time,
                    startX: event.clientX,
                  }
                  const preview = { row, phase, time: pick.time }
                  dragPreviewRef.current = preview
                  setDragPreview(preview)
                  return
                }
              }
              if (!analyzing && event.shiftKey && rect.width > 0) {
                event.preventDefault()
                event.currentTarget.setPointerCapture(event.pointerId)
                const fraction = (event.clientX - rect.left) / rect.width
                const time =
                  edgesRef.current.left + fraction * edgesRef.current.span
                const x = event.clientX - rect.left
                selectDrag.current = {
                  pointerId: event.pointerId,
                  x0: x,
                  time0: time,
                  clientX0: event.clientX,
                  x1: x,
                  time1: time,
                  clientX1: event.clientX,
                }
                setSelection({ x0: x, x1: x })
                return
              }
              event.currentTarget.setPointerCapture(event.pointerId)
              drag.current = {
                x: event.clientX,
                left: edgesRef.current.left,
                span: edgesRef.current.span,
              }
            }}
            onPointerMove={(event) => {
              const rect = event.currentTarget.getBoundingClientRect()
              const selecting = selectDrag.current
              if (selecting && rect.width > 0) {
                const fraction = (event.clientX - rect.left) / rect.width
                selecting.time1 =
                  edgesRef.current.left + fraction * edgesRef.current.span
                selecting.clientX1 = event.clientX
                selecting.x1 = event.clientX - rect.left
                setSelection({ x0: selecting.x0, x1: selecting.x1 })
              }
              if (!selecting) {
                const picking = pickDrag.current
                if (picking && locked) {
                  pickDrag.current = null
                  dragPreviewRef.current = null
                  setDragPreview(null)
                } else if (picking && rect.width > 0) {
                  const left = edgesRef.current.left
                  const span = edgesRef.current.span
                  const fraction = (event.clientX - rect.left) / rect.width
                  const time = Math.min(
                    left + span,
                    Math.max(left, left + fraction * span)
                  )
                  const preview = {
                    row: picking.row,
                    phase: picking.phase,
                    time,
                  }
                  dragPreviewRef.current = preview
                  setDragPreview(preview)
                } else {
                  const current = drag.current
                  if (current && rect.width > 0) {
                    const delta =
                      ((event.clientX - current.x) / rect.width) * current.span
                    pauseAt(panBy(current.left, current.span, -delta))
                  }
                }
              }
              if (
                !frame ||
                rect.width <= 0 ||
                rect.height <= 0 ||
                frame.rows.length === 0
              ) {
                return
              }
              const fraction = (event.clientX - rect.left) / rect.width
              const time =
                edgesRef.current.left + fraction * edgesRef.current.span
              const row = Math.min(
                frame.rows.length - 1,
                Math.max(
                  0,
                  Math.floor(
                    ((event.clientY - rect.top) / rect.height) *
                      frame.rows.length
                  )
                )
              )
              const next = {
                x: event.clientX - rect.left,
                y: event.clientY - rect.top,
                time,
                row,
              }
              crosshairRef.current = next
              setCrosshair(next)
            }}
            onPointerUp={(event) => {
              const selecting = selectDrag.current
              if (selecting) {
                selectDrag.current = null
                setSelection(null)
                drag.current = null
                const chosen = analyzeSelection(
                  selecting.time0,
                  selecting.time1,
                  selecting.clientX0,
                  selecting.clientX1
                )
                if (chosen) {
                  onAnalyzeWindow(chosen.t0, chosen.t1)
                }
                return
              }
              const picking = pickDrag.current
              const preview = dragPreviewRef.current
              if (
                picking &&
                preview &&
                !locked &&
                Math.abs(event.clientX - picking.startX) >= 1
              ) {
                onEditPick(picking.row, {
                  type: "move_pick",
                  phase: picking.phase,
                  time: preview.time,
                })
              }
              pickDrag.current = null
              dragPreviewRef.current = null
              setDragPreview(null)
              drag.current = null
            }}
            onPointerLeave={() => {
              if (selectDrag.current) {
                return
              }
              pickDrag.current = null
              dragPreviewRef.current = null
              setDragPreview(null)
              drag.current = null
              crosshairRef.current = null
              setCrosshair(null)
            }}
          >
            <WaveCanvas
              frame={frame}
              edgesRef={edgesRef}
              dimmed={locked}
              onDrawn={(drawn) => {
                void engine.frameDrawn(drawn)
              }}
              onWidth={onWidth}
            />
            {locked ? (
              <div
                data-scan
                className="qn-scan pointer-events-none absolute top-0 bottom-0 z-[2] w-px bg-accent"
              />
            ) : null}
            {selection ? (
              <div
                data-select
                className="pointer-events-none absolute inset-y-0 z-[1] bg-primary/25"
                style={{
                  left: `${Math.min(selection.x0, selection.x1)}px`,
                  width: `${Math.abs(selection.x1 - selection.x0)}px`,
                }}
              />
            ) : null}
            {frame?.rows.map((row, index) => {
              if (row.mode === "xy") {
                return null
              }
              return row.coverage.map((span) => {
                const caption = coverageCaption(span.state)
                if (!caption || edges.span <= 0) {
                  return null
                }
                const left = ((span.t0 - edges.left) / edges.span) * 100
                const width = ((span.t1 - span.t0) / edges.span) * 100
                if (width <= 0) {
                  return null
                }
                const text =
                  caption === "loading"
                    ? t("waves.archive_loading")
                    : caption === "empty"
                      ? t("waves.archive_empty")
                      : t("waves.failed")
                const fraction =
                  (Math.min(left + width, 100) - Math.max(left, 0)) / 100
                if (
                  !captionFits(
                    fraction,
                    plotRef.current?.clientWidth ?? 0,
                    text
                  )
                ) {
                  return null
                }
                return (
                  <div
                    key={`${row.label}-${span.state}-${span.t0}`}
                    data-coverage-label
                    className={cn(
                      "pointer-events-none absolute flex items-center justify-center text-[11px] whitespace-nowrap",
                      caption === "failed"
                        ? "text-destructive"
                        : "text-muted-foreground"
                    )}
                    style={{
                      top: `${(index / rowCount) * 100}%`,
                      height: `${100 / rowCount}%`,
                      left: `${left}%`,
                      width: `${width}%`,
                    }}
                  >
                    {text}
                  </div>
                )
              })
            })}
            {frame?.rows.map((row, index) => {
              if (row.mode === "xy") {
                return null
              }
              const source =
                dragPreview && dragPreview.row === index
                  ? {
                      ...row,
                      picks: row.picks.map((pick) =>
                        pick.phase === dragPreview.phase
                          ? { ...pick, time: dragPreview.time }
                          : pick
                      ),
                    }
                  : row
              return markerLayout(source, edges).map((mark) => {
                const band = {
                  top: `${(index / rowCount) * 100}%`,
                  height: `${100 / rowCount}%`,
                  left: `${mark.leftPercent}%`,
                }
                if (mark.kind === "pick") {
                  const arrow =
                    mark.polarity === "up"
                      ? "▲"
                      : mark.polarity === "down"
                        ? "▼"
                        : ""
                  return (
                    <div
                      key={`${row.label}-pick-${mark.phase}-${mark.leftPercent}`}
                      data-pick={mark.phase}
                      className="pointer-events-none absolute w-[2px]"
                      style={{
                        ...band,
                        backgroundColor:
                          mark.phase === "P" ? "var(--phase-p)" : "var(--phase-s)",
                        color:
                          mark.phase === "P" ? "var(--phase-p)" : "var(--phase-s)",
                      }}
                    >
                      <span className="absolute top-0 left-1 text-[10px] leading-none whitespace-nowrap">
                        {mark.phase}
                        {arrow}
                      </span>
                    </div>
                  )
                }
                return (
                  <div
                    key={`${row.label}-arrival-${mark.phase}-${mark.leftPercent}`}
                    data-arrival={mark.phase}
                    className="pointer-events-none absolute border-l border-dashed"
                    style={{
                      ...band,
                      borderColor:
                        mark.phase === "P" ? "var(--phase-p)" : "var(--phase-s)",
                    }}
                  >
                    {mark.showLabel ? (
                      <span className="absolute top-0 left-1 text-[10px] leading-none whitespace-nowrap">
                        {mark.phase}*
                      </span>
                    ) : null}
                  </div>
                )
              })
            })}
            {frame && plotHeight > 0
              ? frame.rows.map((row, index) => {
                  const grid = row.grid
                  if (row.mode !== "spectrogram" || !grid || rowCount === 0) {
                    return null
                  }
                  const places = freqTickPlaces(
                    grid.freqTicks,
                    grid.fMax,
                    plotHeight / rowCount
                  )
                  return places.map((place) => (
                    <span
                      key={`${index}-${place.text}`}
                      data-ui="label"
                      data-freq
                      className="pointer-events-none absolute left-1 z-10 rounded-sm bg-black/55 px-0.5 text-[10px] leading-[12px] whitespace-nowrap text-white"
                      style={{
                        top: `${((index + place.top) / rowCount) * 100}%`,
                        transform: "translateY(-50%)",
                      }}
                    >
                      {place.text}
                    </span>
                  ))
                })
              : null}
            {frame && plotWidth > 0 && plotHeight > 0
              ? frame.rows.map((row, index) => (
                  <XyChrome
                    key={`${index}-${row.label}-xy`}
                    row={row}
                    index={index}
                    rowCount={rowCount}
                    plotWidth={plotWidth}
                    plotHeight={plotHeight}
                    locale={locale}
                  />
                ))
              : null}
            {crosshair && frame ? (
              <div
                data-readout
                className="pointer-events-none absolute z-10 rounded-md border bg-popover px-2 py-1 text-[11px] whitespace-nowrap text-popover-foreground"
                style={{
                  left: Math.max(
                    4,
                    Math.min(
                      crosshair.x + 12,
                      (plotRef.current?.clientWidth ?? 160) -
                        (xyCross ? 300 : spectroCross ? 260 : 148)
                    )
                  ),
                  top: Math.max(
                    4,
                    Math.min(
                      crosshair.y + 12,
                      (plotRef.current?.clientHeight ?? 40) - 28
                    )
                  ),
                }}
              >
                {xyCross
                  ? xyReadout(locale, xyCross, xyHit)
                  : `${formatClock(crosshair.time, offsetSeconds)}${spectroRead ?? ""}`}
                {spectroCross || xyCross
                  ? null
                  : ` ${crossValue === null ? "—" : formatValue(crossValue)}`}
              </div>
            ) : null}
            {kinds.length === 0 ? (
              <p
                data-ui="label"
                data-waves-empty
                className="pointer-events-none absolute inset-0 z-20 flex items-center justify-center bg-background px-6 text-center text-sm text-muted-foreground"
              >
                {t("waves.empty")}
              </p>
            ) : null}
          </div>
          {kinds.length === 0 ? null : (
          <div className="pointer-events-none relative h-5 shrink-0">
            {axisTicks(frame, edges, plotWidth).map((tick) => (
              <div
                key={`${tick.t}-${tick.major ? "m" : "n"}`}
                className={
                  tick.major
                    ? "absolute top-0 h-full border-l border-foreground/30"
                    : "absolute top-0 h-full border-l border-foreground/10"
                }
                style={{ left: `${tick.at}%` }}
              >
                {tick.showLabel ? (
                  <span
                    data-ui="label"
                    data-tick
                    className="absolute top-0 left-1 text-[10px] leading-5 whitespace-nowrap text-muted-foreground"
                  >
                    {tick.label}
                  </span>
                ) : null}
              </div>
            ))}
          </div>
          )}
        </div>
      </ContextMenu.Trigger>
      <ContextMenu.Portal>
        <ContextMenu.Positioner>
          <ContextMenu.Popup
            data-row-menu
            className="z-50 min-w-40 rounded-lg border bg-popover p-1 text-popover-foreground shadow-md"
          >
            {menuLabel ? (
              <div className="px-2 py-1 text-xs text-muted-foreground">
                {rowLabel(menuLabel)}
              </div>
            ) : null}
            <ContextMenu.RadioGroup
              value={menuKind}
              onValueChange={(value: RowKind) => {
                if (menuRow !== null) {
                  onRowKind(menuRow, value)
                }
              }}
            >
              {(
                [
                  ["wave", t("wave.kind_wave")],
                  ["spectrogram", t("wave.kind_spectrogram")],
                  ["spectra", t("wave.kind_spectra")],
                  ["particle_motion", t("wave.kind_particle")],
                ] as const
              ).map(([value, label]) => (
                <ContextMenu.RadioItem
                  key={value}
                  value={value}
                  closeOnClick
                  data-kind={value}
                  className="flex cursor-default items-center gap-2 rounded-md px-2 py-1.5 text-sm outline-none data-highlighted:bg-muted"
                >
                  <span className="w-3 text-center">
                    <ContextMenu.RadioItemIndicator>✓</ContextMenu.RadioItemIndicator>
                  </span>
                  {label}
                </ContextMenu.RadioItem>
              ))}
            </ContextMenu.RadioGroup>
            {rowCount > 1 ? (
              <>
                <ContextMenu.Separator className="my-1 h-px bg-border" />
                <ContextMenu.Item
                  data-kind-all
                  className="cursor-default rounded-md py-1.5 pr-2 pl-7 text-sm outline-none data-highlighted:bg-muted"
                  onClick={() => onRowKind(null, menuKind)}
                >
                  {t("wave.kind_apply_all")}
                </ContextMenu.Item>
              </>
            ) : null}
            <ContextMenu.Separator className="my-1 h-px bg-border" />
            <ContextMenu.Item
              data-menu="helicorder"
              className="cursor-default rounded-md py-1.5 pr-2 pl-7 text-sm whitespace-nowrap outline-none data-highlighted:bg-muted"
              onClick={() => {
                if (menuRow !== null) {
                  onOpenHelicorder(menuRow)
                }
              }}
            >
              {t("wave.open_helicorder")}
            </ContextMenu.Item>
            {canRemove ? (
              <ContextMenu.Item
                data-menu="remove"
                className="cursor-default rounded-md py-1.5 pr-2 pl-7 text-sm whitespace-nowrap outline-none data-highlighted:bg-muted"
                onClick={() => {
                  if (menuRow !== null) {
                    onRemoveRow(menuRow)
                  }
                }}
              >
                {t("wave.remove_row")}
              </ContextMenu.Item>
            ) : null}
          </ContextMenu.Popup>
        </ContextMenu.Positioner>
      </ContextMenu.Portal>
      </ContextMenu.Root>
    </div>
  )
}

function axisTicks(
  frame: Frame | null,
  edges: { left: number; span: number },
  plotWidth: number
): {
  t: number
  major: boolean
  at: number
  label: string
  showLabel: boolean
}[] {
  if (!frame || !(edges.span > 0)) {
    return []
  }
  const placed = frame.ticks.flatMap((tick) => {
    const at = ((tick.t - edges.left) / edges.span) * 100
    if (at < 0 || at > 92) {
      return []
    }
    return [{ tick, at, x: (at / 100) * plotWidth + 4 }]
  })
  const keep =
    plotWidth > 0
      ? keptTickLabels(
          placed.map((item) => ({ x: item.x, text: item.tick.label ?? "" }))
        )
      : placed.map((item) => (item.tick.label ?? "") !== "")
  return placed.map((item, index) => ({
    t: item.tick.t,
    major: item.tick.major,
    at: item.at,
    label: item.tick.label ?? "",
    showLabel: keep[index] === true,
  }))
}

function spectroReadout(
  fMax: number,
  copy: SpectroCopy | null,
  time: number,
  fraction: number
): string {
  const hz = fraction * fMax
  const db = copy ? spectroCell(copy, time, fraction).db : null
  const freq = Number.isFinite(hz) ? `${hz.toFixed(2)} Hz` : "\u2014"
  const power = db === null ? "\u2014" : `${db.toFixed(1)} dB`
  return ` ${freq} ${power}`
}

function xyReadout(
  locale: Locale,
  xy: XyAxes,
  hit: { x: number; y: number } | null
): string {
  const xText = hit ? formatValue(hit.x) : "—"
  const yText = hit ? formatValue(hit.y) : "—"
  return `${translate(locale, xy.xLabel)} ${xText}  ${translate(locale, xy.yLabel)} ${yText}`
}

function XyChrome({
  row,
  index,
  rowCount,
  plotWidth,
  plotHeight,
  locale,
}: {
  row: Row
  index: number
  rowCount: number
  plotWidth: number
  plotHeight: number
  locale: Locale
}) {
  const xy = row.xy
  if (row.mode !== "xy" || !xy || rowCount <= 0) {
    return null
  }
  const rowH = plotHeight / rowCount
  const rowTop = index * rowH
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
        className="pointer-events-none absolute flex items-center justify-center px-3 text-center text-[11px] text-muted-foreground"
        style={{ top: rowTop, height: rowH, left: 0, width: plotWidth }}
      >
        {text}
      </div>
    )
  }
  const kind = xy.kind === "particle" ? "particle" : "spectra"
  const rect = xyPlotRect(kind, plotWidth, rowH)
  const scale = {
    xMin: xy.xMin,
    xMax: xy.xMax,
    yMin: xy.yMin,
    yMax: xy.yMax,
    xLog: xy.xLog,
  }
  const xTicks = axisTickMarks(
    xy.xTicks,
    "x",
    rect,
    scale,
    plotWidth,
    rowH,
    kind
  )
  const yTicks = axisTickMarks(
    xy.yTicks,
    "y",
    rect,
    scale,
    plotWidth,
    rowH,
    kind
  )
  return (
    <>
      <span
        data-ui="label"
        data-xy-title="y"
        data-xy-row={index}
        className="pointer-events-none absolute text-[10px] leading-3 whitespace-nowrap text-muted-foreground"
        style={{ top: rowTop + 1, left: 4 }}
      >
        {t(xy.yLabel)}
      </span>
      <span
        data-ui="label"
        data-xy-title="x"
        data-xy-row={index}
        className="pointer-events-none absolute text-center text-[10px] leading-3 whitespace-nowrap text-muted-foreground"
        style={{
          top: rowTop + rowH - 13,
          left: rect.left,
          width: rect.width,
        }}
      >
        {t(xy.xLabel)}
      </span>
      {xTicks.map((tick) => (
        <span
          key={`x-${tick.text}-${tick.x}`}
          data-ui="label"
          data-xy-tick="x"
          data-xy-row={index}
          className="pointer-events-none absolute h-3 text-[10px] leading-3 whitespace-nowrap text-muted-foreground"
          style={{
            top: rowTop + tick.y,
            left: tick.x,
            transform: "translate(-50%, 0)",
          }}
        >
          {tick.text}
        </span>
      ))}
      {yTicks.map((tick) => (
        <span
          key={`y-${tick.text}-${tick.y}`}
          data-ui="label"
          data-xy-tick="y"
          data-xy-row={index}
          className="pointer-events-none absolute h-3 text-[10px] leading-3 whitespace-nowrap text-muted-foreground"
          style={{
            top: rowTop + tick.y,
            left: tick.x,
            transform: "translate(-100%, -50%)",
          }}
        >
          {tick.text}
        </span>
      ))}
    </>
  )
}
