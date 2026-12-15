import {
  memo,
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
  type Ref,
  type RefObject,
} from "react"
import { ContextMenu } from "@base-ui/react/context-menu"
import { ChevronRightIcon, InfoIcon, SlidersHorizontalIcon } from "lucide-react"
import { ChannelDetailsModal } from "./ChannelDetailsModal.tsx"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import type {
  MonitorPickItem,
  RowKind,
  Station,
  TimeWindow,
} from "@/engine/client.ts"
import type { Frame, Row, XyAxes } from "@/engine/frame.ts"
import { clockMs, signed } from "@/event/format.ts"
import { formatPickMethod } from "@/event/panel.ts"
import { fill, translate, type Locale } from "@/i18n/index.ts"
import { visibleInterval } from "@/lib/visibility.ts"
import { useSection } from "@/state/config.ts"
import { useChannelPrefs, usePrefsActions } from "@/state/prefs.ts"
import {
  useActions,
  useAppMode,
  useEngine,
  useEngineNow,
  useEventActions,
  useLocale,
  useSessionSelector,
  useWaveFrame,
  useWorkspace,
  useWorkspaceStore,
} from "@/state/provider.tsx"
import {
  clampSpan as clampWindowSpan,
  stationOf,
  type Phase,
  type SelectMode,
} from "@/state/workspace.ts"
import { Spinner } from "@/components/ui/spinner.tsx"
import { cn } from "cn"
import { usePickCommands } from "./commands.ts"
import type { RowLayout as CanvasLayout } from "./draw.ts"
import { livePixel } from "./geometry.ts"
import { readRow, type ReadRow } from "./heads.ts"
import {
  BOX_MIN_PX,
  boxZoomRange,
  captionFits,
  coverageCaption,
  formatScale,
  formatValue,
  HIT_PX,
  liveEdgesAt,
  markerLayout,
  polarityOf,
  rowLabel,
  rowParts,
  timeAxisTicks,
  type CoverageCaption,
} from "./interact.ts"
import { CHECK, ITEM, LABEL, POPUP, POSITIONER, SEPARATOR } from "./menu.ts"
import { setWaveReadout } from "./readout.ts"
import {
  hitMark,
  markLabel,
  marksByStation,
  probabilityText,
  waveMarks,
  type WaveMark,
} from "./marks.ts"
import {
  CHANNEL_STATUS_META,
  clampRowHeightPx,
  evaluateChannelStatus,
  labelCaption,
  rowAtY,
  rowCoverageFlags,
  rowLayout,
  stationHasResponse,
  VIEW_KINDS,
  visibleRange,
  type ChannelHealthStatus,
  type ChannelStatusEvaluation,
} from "./rows.ts"
import {
  formatSpectroWindowS,
  freqTickPlaces,
  rememberSpectro,
  spectroCell,
  type SpectroCopy,
  type SpectroDbRange,
  type SpectroPalette,
} from "./spectro.ts"
import { ChannelSettingsPopover } from "./SpectroDbControl.tsx"
import { WaveCanvas } from "./WaveCanvas.tsx"
import { axisTickMarks, xyFromPointer, xyPlotRect } from "./xy.ts"

type ContextMenuEvent = Parameters<
  NonNullable<ContextMenu.Trigger.Props["onContextMenu"]>
>[0]

/** Window changes from one wheel burst closer together than this are one history entry. */
const GESTURE_MS = 400
const LABEL_PX = 112
const NO_MARKS: WaveMark[] = []
const NO_AUTO_PICKS: MonitorPickItem[] = []
/** Coverage captions, in the plot and on the row label. */
const CAPTION_KEY: Record<CoverageCaption, string> = {
  loading: "waves.archive_loading",
  empty: "waves.archive_empty",
  failed: "waves.failed",
}

/** Positions a floating label near `(x, y)` while flipping inside the plot bounds. */
function tipStyle(
  x: number,
  y: number,
  plotWidth: number,
  contentPx: number,
  gap = 12
): { left?: number; right?: number; top?: number; bottom?: number } {
  const flipX = plotWidth > 0 && x > plotWidth - 200
  const flipY = contentPx > 0 && y > contentPx - 48
  return {
    ...(flipX
      ? { right: Math.max(4, plotWidth - x + gap) }
      : { left: x + gap }),
    ...(flipY
      ? { bottom: Math.max(4, contentPx - y + gap) }
      : { top: y + gap }),
  }
}

export interface WaveStageHandle {
  /** `Esc`: cancels a box zoom, pick move or pan in progress. */
  cancelDrag: () => boolean
  /** The pick under the pointer (or whose menu is open), for the pick keys. */
  hoveredPick: () => string | null
}

type Edges = { left: number; span: number }

type Gesture =
  | {
      kind: "press"
      pointerId: number
      startX: number
      x0: number
      time0: number
      nslc: string
      mode: SelectMode
      boxable: boolean
      /** Pressed on a marker while a job runs: that pick got selected. */
      onPick: boolean
    }
  | {
      kind: "box"
      pointerId: number
      x0: number
      time0: number
      x1: number
      time1: number
    }
  | {
      kind: "pick"
      pointerId: number
      startX: number
      rowNslc: string
      mode: SelectMode
      id: string
      from: number
      time: number
      moved: boolean
    }
  | {
      kind: "pan"
      pointerId: number
      startX: number
      left: number
      span: number
      width: number
      moved: boolean
    }

type MenuTarget =
  | {
      kind: "row"
      nslc: string
      time: number | null
      timeAxis: boolean
    }
  | {
      kind: "pick"
      mark: WaveMark
      rowNslc: string
      polarity: "Up" | "Down" | "Unknown"
      label: string
    }

interface Located {
  x: number
  y: number
  width: number
  time: number
  index: number | null
  row: Row | undefined
  timeAxis: boolean
}

interface Hover {
  x: number
  y: number
  timeAxis: boolean
  /** The marker within 8 px of the pointer, if any. */
  pick: WaveMark | null
}

function selectMode(event: {
  metaKey: boolean
  ctrlKey: boolean
  shiftKey: boolean
}): SelectMode {
  return event.shiftKey
    ? "range"
    : event.metaKey || event.ctrlKey
      ? "toggle"
      : "only"
}

function phaseColor(phase: string): string {
  return phase === "P"
    ? "var(--phase-p)"
    : phase === "S"
      ? "var(--phase-s)"
      : "var(--foreground)"
}

/** Distinct colours for theoretical (predicted) P / S arrivals so they are never confused with picks. */
function arrivalColor(phase: string): string {
  return phase === "P"
    ? "var(--phase-p-pred)"
    : phase === "S"
      ? "var(--phase-s-pred)"
      : "var(--muted-foreground)"
}

/** Unassociated picks are grey whatever their phase. */
function markColor(mark: Pick<WaveMark, "phase" | "owner">): string {
  return mark.owner === "unassociated"
    ? "var(--muted-foreground)"
    : phaseColor(mark.phase)
}

function rateText(rate: number): string {
  if (!Number.isFinite(rate) || rate <= 0) {
    return "—"
  }
  return Number.isInteger(rate) ? String(rate) : rate.toFixed(1)
}

function stationCoords(
  station: Station | undefined
): { lat: number; lon: number } | null {
  if (
    !station ||
    typeof station.lat !== "number" ||
    typeof station.lon !== "number" ||
    !Number.isFinite(station.lat) ||
    !Number.isFinite(station.lon)
  ) {
    return null
  }
  return { lat: station.lat, lon: station.lon }
}

/** The drawn time range: a live window ends at the frame's now plus the time since it arrived. */
function edgesOf(
  window: TimeWindow,
  frame: Frame | null,
  arrivedAt: number,
  clock: number
): Edges {
  if (window.kind === "live") {
    if (frame) {
      const elapsed =
        arrivedAt === 0 ? 0 : (performance.now() - arrivedAt) / 1000
      return liveEdgesAt(frame.now, elapsed, window.span_s)
    }
    return { left: clock - window.span_s, span: window.span_s }
  }
  return { left: window.t0, span: Math.max(window.t1 - window.t0, 1e-3) }
}

/**
 * Live scroll stays monotonic across small IPC delivery jitter: a right edge
 * less than 0.5 s behind the last one (`prev`) holds there, so a newly
 * arrived frame never steps the traces backwards. Null when it moves on.
 */
function heldEdges(
  raw: Edges,
  prev: { span: number; right: number } | null
): Edges | null {
  const right = raw.left + raw.span
  if (
    prev &&
    prev.span === raw.span &&
    right < prev.right &&
    prev.right - right < 0.5
  ) {
    return { left: prev.right - raw.span, span: raw.span }
  }
  return null
}

/**
 * Wave rows: the label column, the plot (WebGL traces, DOM marks, crosshair,
 * box zoom) and the row and pick context menus. Rows are at least 48 px tall
 * and scroll vertically; all rows share one time axis.
 */
export function WaveStage({
  handle,
  onWidth,
}: {
  handle: Ref<WaveStageHandle>
  onWidth: (devicePx: number, cssPx: number) => void
}) {
  const { t, locale } = useLocale()
  const { offsetSeconds } = useTimeZone()
  const mode = useAppMode()
  const manualMode = mode === "manual"
  const engine = useEngine()
  const actions = useActions()
  const store = useWorkspaceStore()
  const now = useEngineNow()
  const picks = usePickCommands()
  const events = useEventActions()
  const { frame, arrivedAt } = useWaveFrame()
  const timeWindow = useWorkspace((state) => state.window)
  const storeRows = useWorkspace((state) => state.rows)
  const selection = useWorkspace((state) => state.selection)
  const armed = useWorkspace((state) => state.armed)
  const selectedPick = useWorkspace((state) => state.selectedPick)
  // The engine's settings, the same in every window (docs/STATE.md P12).
  const prefs = usePrefsActions()
  const {
    pick_display: pickDisplay,
    spectro_palette: spectroPalette,
    spectro_db: spectroDb,
    spectro_window_s: spectroWindowS,
    row_height_px: storedRowHeightPx,
  } = useSection("display")
  const { channelSpectroDb, channelSpectroWindowS } = useChannelPrefs()
  // A row-edge drag draws its height here and saves it once, on release.
  const [resizePx, setResizePx] = useState<number | null>(null)
  const rowHeightPx = resizePx ?? storedRowHeightPx
  const stations = useSessionSelector((state) => state.stations)
  const liveChannels = useSessionSelector((state) => state.liveChannels)
  const stationQc = useSessionSelector((state) => state.stationQc)
  const channelQc = useSessionSelector((state) => state.channelQc)
  const event = useSessionSelector((state) => state.event)
  const jobProgress = useSessionSelector((state) => state.jobProgress)
  const stationById = useMemo(() => {
    const map = new Map<string, Station>()
    for (const station of stations) {
      map.set(`${station.id.net}.${station.id.sta}`, station)
    }
    return map
  }, [stations])
  const monitorScan = useSessionSelector((state) => state.monitorScan)
  const monitorPicks = useSessionSelector((state) => state.monitorPicks)
  const monitorLastCycle = useSessionSelector(
    (state) => state.monitor?.last_cycle_at ?? null
  )
  const locked = picks.locked
  const stale = event?.origin_stale ?? false

  const scrollerRef = useRef<HTMLDivElement>(null)
  const plotRef = useRef<HTMLDivElement>(null)
  const plotRectRef = useRef<DOMRect | null>(null)
  const frameRef = useRef(frame)
  frameRef.current = frame
  const nowRef = useRef(now)
  nowRef.current = now
  const [viewportPx, setViewportPx] = useState(0)
  const [plotWidth, setPlotWidth] = useState(0)
  const [scrollTop, setScrollTop] = useState(0)
  const [hover, setHover] = useState<Hover | null>(null)
  const hoverActiveRef = useRef(false)
  hoverActiveRef.current = hover !== null
  const [box, setBox] = useState<{ x0: number; x1: number } | null>(null)
  const [preview, setPreview] = useState<{
    id: string
    from: number
    time: number
    x: number
    y: number
  } | null>(null)
  const [panning, setPanning] = useState(false)
  const [menu, setMenu] = useState<MenuTarget | null>(null)
  const [dbPopoverRow, setDbPopoverRow] = useState<string | null>(null)
  const pendingDbPopoverRef = useRef<string | null>(null)
  const [detailsModal, setDetailsModal] = useState<{
    nslc: string
    t0?: number
    t1?: number
  } | null>(null)
  const pendingDetailsRef = useRef<{
    nslc: string
    t0?: number
    t1?: number
  } | null>(null)
  const dbPopoverGuardUntilRef = useRef(0)
  const [rowDrag, setRowDrag] = useState<{
    nslc: string
    fromIndex: number
    targetIndex: number
    active: boolean
    startY: number
  } | null>(null)
  const rowDragRef = useRef(rowDrag)
  rowDragRef.current = rowDrag
  const suppressRowClickRef = useRef(false)
  const rowResizeRef = useRef<{
    pointerId: number
    startY: number
    startRowPx: number
    startScrollTop: number
    rowIndex: number
    /** The height drawn so far; null until the pointer moves. */
    lastPx: number | null
  } | null>(null)
  const [, setTick] = useState(0)
  const gesture = useRef<Gesture | null>(null)
  // The pick under the pointer: drawn highlighted, and the pick keys act on it.
  const [hovered, setHovered] = useState<string | null>(null)
  const hoveredRef = useRef<string | null>(null)
  // The pick a context menu is open on stays highlighted until the menu closes.
  const menuPick = useRef<string | null>(null)
  const spectro = useRef<{
    frame: Frame | null
    copies: (SpectroCopy | null)[]
  }>({
    frame: null,
    copies: [],
  })
  if (spectro.current.frame !== frame) {
    spectro.current = {
      frame,
      copies: frame ? rememberSpectro(spectro.current.copies, frame.rows) : [],
    }
  }

  const empty = storeRows.length === 0
  const live = timeWindow.kind === "live"

  const liveClockRef = useRef<{ span: number; right: number } | null>(null)
  const getEdges = () => {
    const raw = edgesOf(timeWindow, frame, arrivedAt, now())
    if (timeWindow.kind !== "live") {
      liveClockRef.current = null
      return raw
    }
    const held = heldEdges(raw, liveClockRef.current)
    if (held) {
      return held
    }
    liveClockRef.current = { span: raw.span, right: raw.left + raw.span }
    return raw
  }
  const edges = getEdges()
  const edgesRef = useRef(edges)
  edgesRef.current = edges
  // The time axis as last drawn. A read head may slide to a new notice's
  // position, but never when the view itself moved (pan, zoom): it would
  // trail the traces.
  const drawnEdges = useRef(edges)
  const viewMoved =
    drawnEdges.current.left !== edges.left ||
    drawnEdges.current.span !== edges.span
  useLayoutEffect(() => {
    drawnEdges.current = edges
  })

  // A live window scrolls. WaveCanvas draws whenever the plot moves a device
  // pixel; the DOM overlays (axis, picks, heads) follow at most 10 times a
  // second, and only when that pixel changed since the last render. Nothing
  // runs while the page is hidden; showing it catches up at once.
  const plotDevicePx = Math.round(plotWidth * (window.devicePixelRatio || 1))
  useEffect(() => {
    if (!frame || timeWindow.kind !== "live") {
      return undefined
    }
    return visibleInterval(() => {
      const raw = edgesOf(timeWindow, frame, arrivedAt, nowRef.current())
      const view = heldEdges(raw, liveClockRef.current) ?? raw
      const shown = drawnEdges.current
      if (
        livePixel(view.left, view.span, plotDevicePx) !==
        livePixel(shown.left, shown.span, plotDevicePx)
      ) {
        setTick((value) => (value + 1) % 1_000_000)
      }
    }, 100)
  }, [frame, timeWindow, arrivedAt, plotDevicePx])

  const count = frame?.rows.length ?? 0
  const layout = rowLayout(count, viewportPx, { fixedPx: rowHeightPx })
  const layoutRef = useRef<CanvasLayout | null>(null)
  layoutRef.current = { rowPx: layout.rowPx, scrollPx: scrollTop }
  const range = visibleRange(scrollTop, viewportPx, layout.rowPx, count)
  useLayoutEffect(() => {
    const el = scrollerRef.current
    if (!el) {
      return
    }
    const maxScroll = Math.max(0, layout.contentPx - viewportPx)
    if (el.scrollTop > maxScroll) {
      el.scrollTop = maxScroll
      setScrollTop(maxScroll)
    }
  }, [layout.contentPx, viewportPx])
  const marks = useMemo(
    () => marksByStation(waveMarks(event, pickDisplay)),
    [event, pickDisplay]
  )
  const marksRef = useRef(marks)
  marksRef.current = marks
  const autoPicksByStation = useMemo(() => {
    const out = new Map<string, MonitorPickItem[]>()
    for (const pick of monitorPicks) {
      if (pickDisplay === "current" && pick.auto_id === null) {
        continue
      }
      const station = stationOf(pick.nslc)
      const list = out.get(station)
      if (list) {
        list.push(pick)
      } else {
        out.set(station, [pick])
      }
    }
    return out
  }, [monitorPicks, pickDisplay])
  // Sweep line across the waveform plot whenever a fast periodic / STA
  // monitor cycle finishes without a long in-window per-station read head.
  const [sweepKey, setSweepKey] = useState(0)
  const prevCycleRef = useRef<number | null>(monitorLastCycle)
  const visibleScanMsRef = useRef(0)
  const scanSeenAtRef = useRef<number | null>(null)
  useEffect(() => {
    if (!monitorScan || locked) {
      if (scanSeenAtRef.current !== null) {
        visibleScanMsRef.current += performance.now() - scanSeenAtRef.current
        scanSeenAtRef.current = null
      }
      return
    }
    const { left, span } = edgesRef.current
    const inView =
      span > 0 &&
      monitorScan.rows.some(
        (r) =>
          r.state === "running" &&
          r.t !== null &&
          r.t >= left &&
          r.t <= left + span * 0.92
      )
    if (inView && scanSeenAtRef.current === null) {
      scanSeenAtRef.current = performance.now()
    }
  }, [monitorScan, locked])
  useEffect(() => {
    const prev = prevCycleRef.current
    prevCycleRef.current = monitorLastCycle
    if (monitorLastCycle === null || monitorLastCycle === prev || locked) {
      return
    }
    if (scanSeenAtRef.current !== null) {
      visibleScanMsRef.current += performance.now() - scanSeenAtRef.current
      scanSeenAtRef.current = null
    }
    const hadLongHead = visibleScanMsRef.current >= 300
    visibleScanMsRef.current = 0
    if (!hadLongHead) {
      setSweepKey((k) => k + 1)
    }
  }, [monitorLastCycle, locked])
  const kindOf = useMemo(
    () => new Map(storeRows.map((row) => [row.nslc, row.kind])),
    [storeRows]
  )

  useEffect(() => {
    const scroller = scrollerRef.current
    const plot = plotRef.current
    if (!scroller || !plot) {
      return undefined
    }
    const measure = () => {
      plotRectRef.current = null
      setViewportPx(scroller.clientHeight)
      setPlotWidth(plot.clientWidth)
      setScrollTop(scroller.scrollTop)
    }
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(scroller)
    observer.observe(plot)
    const invalidate = () => {
      plotRectRef.current = null
    }
    window.addEventListener("resize", invalidate, { passive: true })
    return () => {
      observer.disconnect()
      window.removeEventListener("resize", invalidate)
    }
  }, [empty])

  // Horizontal wheel / trackpad swipe pans time; Ctrl/Cmd+wheel (and trackpad
  // pinch, which sets `ctrlKey`) zooms around the pointer; plain vertical wheel
  // scrolls rows (the browser does that) and never zooms.
  useEffect(() => {
    const scroller = scrollerRef.current
    if (!scroller) {
      return undefined
    }
    let last = 0
    const onWheel = (wheel: WheelEvent) => {
      if ((wheel.ctrlKey || wheel.metaKey) && wheel.deltaY !== 0) {
        const plot = plotRef.current
        if (!plot) {
          return
        }
        const rect = plot.getBoundingClientRect()
        if (!(rect.width > 0)) {
          return
        }
        wheel.preventDefault()
        const frac = Math.min(
          1,
          Math.max(0, (wheel.clientX - rect.left) / rect.width)
        )
        const state = store.getState()
        const view =
          state.window.kind === "fixed"
            ? { left: state.window.t0, span: state.window.t1 - state.window.t0 }
            : edgesRef.current
        const unit =
          wheel.deltaMode === 1 ? 16 : wheel.deltaMode === 2 ? rect.height : 1
        const factor = Math.exp(
          Math.max(-1.2, Math.min(1.2, wheel.deltaY * unit * 0.004))
        )
        const nextSpan = clampWindowSpan(view.span * factor)
        if (Math.abs(nextSpan - view.span) < 1e-6) {
          return
        }
        const at = performance.now()
        const push = at - last > GESTURE_MS
        last = at
        if (state.window.kind === "live") {
          actions.setWindow({ kind: "live", span_s: nextSpan }, { push })
          return
        }
        const anchor = view.left + frac * view.span
        const t0 = anchor - frac * nextSpan
        actions.setWindow(
          { kind: "fixed", t0, t1: t0 + nextSpan },
          { push, now: nowRef.current() }
        )
        return
      }
      const dx =
        Math.abs(wheel.deltaX) > Math.abs(wheel.deltaY)
          ? wheel.deltaX
          : wheel.shiftKey
            ? wheel.deltaY
            : 0
      if (dx === 0) {
        return
      }
      wheel.preventDefault()
      const width = plotRef.current?.clientWidth ?? 0
      if (!(width > 0)) {
        return
      }
      const unit =
        wheel.deltaMode === 1 ? 16 : wheel.deltaMode === 2 ? width : 1
      const state = store.getState()
      const view =
        state.window.kind === "fixed"
          ? { left: state.window.t0, span: state.window.t1 - state.window.t0 }
          : edgesRef.current
      const shift = ((dx * unit) / width) * view.span
      if (state.window.kind === "live" && shift >= 0) {
        return
      }
      const at = performance.now()
      const push = at - last > GESTURE_MS
      last = at
      actions.setWindow(
        {
          kind: "fixed",
          t0: view.left + shift,
          t1: view.left + view.span + shift,
        },
        { push, now: nowRef.current() }
      )
    }
    scroller.addEventListener("wheel", onWheel, { passive: false })
    return () => scroller.removeEventListener("wheel", onWheel)
  }, [actions, empty, store])

  useEffect(() => {
    return () => setWaveReadout(null)
  }, [])

  function locate(clientX: number, clientY: number): Located | null {
    const plot = plotRef.current
    const current = frameRef.current
    if (!plot || !current) {
      return null
    }
    const rect = (plotRectRef.current ??= plot.getBoundingClientRect())
    const x = clientX - rect.left
    const y = clientY - rect.top
    const view = edgesRef.current
    const time =
      rect.width > 0 ? view.left + (x / rect.width) * view.span : Number.NaN
    const index = rowAtY(y, layoutRef.current?.rowPx ?? 0, current.rows.length)
    const row = index === null ? undefined : current.rows[index]
    return {
      x,
      y,
      width: rect.width,
      time,
      index,
      row,
      timeAxis: row !== undefined && row.mode !== "xy",
    }
  }

  /** The marker within 8 px of the pointer on its row's station, if any. */
  function hitPick(loc: Located): WaveMark | null {
    if (!loc.row || !loc.timeAxis || !(loc.width > 0)) {
      return null
    }
    return hitMark(
      marksRef.current.get(stationOf(loc.row.label)) ?? [],
      loc.time,
      loc.width / edgesRef.current.span,
      HIT_PX
    )
  }

  function setHoveredPick(id: string | null) {
    if (hoveredRef.current === id) {
      return
    }
    hoveredRef.current = id
    setHovered(id)
  }

  function releaseMenuPick() {
    menuPick.current = null
  }

  function clearHover() {
    actions.setCursor(null)
    setHoveredPick(null)
    setWaveReadout(null)
    if (hoverActiveRef.current) {
      setHover(null)
    }
  }

  function readoutOf(loc: Located): string | null {
    const row = loc.row
    if (!row || loc.index === null) {
      return null
    }
    const rowPx = layoutRef.current?.rowPx ?? 0
    const localY = loc.y - loc.index * rowPx
    if (row.mode === "spectrogram" && row.grid && rowPx > 0) {
      const fraction = Math.min(1, Math.max(0, 1 - localY / rowPx))
      const fMin = row.grid.fMin ?? 0
      const hz = fMin + fraction * (row.grid.fMax - fMin)
      const copy = spectro.current.copies[loc.index] ?? null
      const db = copy ? spectroCell(copy, loc.time, fraction).db : null
      const freq = Number.isFinite(hz) ? `${hz.toFixed(2)} Hz` : "—"
      return `${freq} ${db === null ? "—" : `${db.toFixed(1)} dB`}`
    }
    if (row.mode === "xy" && row.xy) {
      return xyReadout(locale, row.xy, loc.x, localY, loc.width, rowPx)
    }
    return null
  }

  function onHover(loc: Located | null) {
    if (!loc || loc.index === null || !loc.row) {
      clearHover()
      return
    }
    const row = loc.row
    actions.setCursor({
      t: loc.timeAxis ? loc.time : Number.NaN,
      nslc: row.label,
    })
    const state = store.getState()
    const armedPhase = manualMode ? state.armed : null
    const dragging = gesture.current?.kind === "pick"
    const pick = !armedPhase && !dragging ? hitPick(loc) : null
    if (!dragging) {
      setHoveredPick(pick?.id ?? null)
    }
    setWaveReadout(readoutOf(loc))
    if (armedPhase !== null || pick !== null) {
      setHover({
        x: loc.x,
        y: loc.y,
        timeAxis: loc.timeAxis,
        pick,
      })
    } else if (hoverActiveRef.current) {
      setHover(null)
    }
  }

  function endGesture(target: Element | null) {
    const current = gesture.current
    gesture.current = null
    if (current && target?.hasPointerCapture(current.pointerId)) {
      target.releasePointerCapture(current.pointerId)
    }
    setBox(null)
    setPreview(null)
    setPanning(false)
    return current
  }

  useImperativeHandle(handle, () => ({
    cancelDrag: () => {
      const current = gesture.current
      if (!current || current.kind === "press") {
        return false
      }
      endGesture(plotRef.current)
      if (current.kind === "pan" && current.moved) {
        actions.back()
      }
      return true
    },
    hoveredPick: () => menuPick.current ?? hoveredRef.current,
  }))

  function onPointerDown(down: ReactPointerEvent<HTMLDivElement>) {
    // Right button and Control-click open the context menu.
    if (down.button === 2 || (down.button === 0 && down.ctrlKey)) {
      return
    }
    const loc = locate(down.clientX, down.clientY)
    if (!loc || loc.index === null || !loc.row) {
      return
    }
    const target = down.currentTarget
    if (down.button === 1 || (down.button === 0 && down.altKey)) {
      down.preventDefault()
      if (!loc.timeAxis || !(loc.width > 0)) {
        return
      }
      target.setPointerCapture(down.pointerId)
      gesture.current = {
        kind: "pan",
        pointerId: down.pointerId,
        startX: down.clientX,
        left: edgesRef.current.left,
        span: edgesRef.current.span,
        width: loc.width,
        moved: false,
      }
      setPanning(true)
      return
    }
    if (down.button !== 0) {
      return
    }
    const state = store.getState()
    if (manualMode && state.armed) {
      if (loc.timeAxis && !locked) {
        picks.place(loc.row.label, state.armed, loc.time)
      }
      return
    }
    down.preventDefault()
    target.setPointerCapture(down.pointerId)
    const pick = hitPick(loc)
    if (pick && (!manualMode || locked)) {
      // Auto mode or a running job refuses pick edits, but a pick can still be selected.
      actions.setSelectedPick(pick.id)
    } else if (pick) {
      gesture.current = {
        kind: "pick",
        pointerId: down.pointerId,
        startX: down.clientX,
        rowNslc: loc.row.label,
        mode: selectMode(down),
        id: pick.id,
        from: pick.time,
        time: pick.time,
        moved: false,
      }
      setPreview({
        id: pick.id,
        from: pick.time,
        time: pick.time,
        x: loc.x,
        y: loc.y,
      })
      return
    }
    gesture.current = {
      kind: "press",
      pointerId: down.pointerId,
      startX: down.clientX,
      x0: loc.x,
      time0: loc.time,
      nslc: loc.row.label,
      mode: selectMode(down),
      // A drag that starts on a pick moves it (DESIGN.md), never boxes: while
      // a job runs it does nothing at all.
      boxable: loc.timeAxis && pick === null,
      onPick: pick !== null,
    }
  }

  function onPointerMove(move: ReactPointerEvent<HTMLDivElement>) {
    const loc = locate(move.clientX, move.clientY)
    const current = gesture.current
    if (loc && current) {
      const view = edgesRef.current
      const clampX = Math.min(loc.width, Math.max(0, loc.x))
      const timeAt = (x: number) =>
        loc.width > 0 ? view.left + (x / loc.width) * view.span : Number.NaN
      if (current.kind === "press") {
        if (
          current.boxable &&
          Math.abs(move.clientX - current.startX) >= BOX_MIN_PX
        ) {
          gesture.current = {
            kind: "box",
            pointerId: current.pointerId,
            x0: current.x0,
            time0: current.time0,
            x1: clampX,
            time1: timeAt(clampX),
          }
          setBox({ x0: current.x0, x1: clampX })
        }
      } else if (current.kind === "box") {
        current.x1 = clampX
        current.time1 = timeAt(clampX)
        setBox({ x0: current.x0, x1: clampX })
      } else if (current.kind === "pick") {
        current.time = timeAt(clampX)
        current.moved ||= Math.abs(move.clientX - current.startX) >= 1
        setPreview({
          id: current.id,
          from: current.from,
          time: current.time,
          x: clampX,
          y: loc.y,
        })
      } else if (current.width > 0) {
        const delta =
          ((move.clientX - current.startX) / current.width) * current.span
        const left = current.left - delta
        const state = store.getState()
        // A live window cannot move later; it fixes once it moves into the past.
        if (
          state.window.kind !== "live" ||
          left + current.span < nowRef.current()
        ) {
          actions.setWindow(
            { kind: "fixed", t0: left, t1: left + current.span },
            { push: !current.moved }
          )
          current.moved = true
        }
      }
    }
    onHover(loc)
  }

  function onPointerUp(up: ReactPointerEvent<HTMLDivElement>) {
    const done = endGesture(up.currentTarget)
    if (!done) {
      return
    }
    switch (done.kind) {
      case "press":
        actions.select(done.nslc, done.mode)
        if (!done.onPick) {
          actions.setSelectedPick(null)
        }
        return
      case "box": {
        const chosen = boxZoomRange(done.time0, done.time1, done.x0, done.x1)
        if (chosen) {
          actions.boxZoom(chosen.t0, chosen.t1, nowRef.current())
        }
        return
      }
      case "pick":
        // A click on a marker selects that pick (and its row, as before); a
        // drag moves it and keeps it selected.
        actions.setSelectedPick(done.id)
        if (done.moved && done.time !== done.from) {
          picks.move(done.id, done.time)
        } else {
          clickRow(done.rowNslc, done.mode)
        }
        return
      case "pan": {
        // Past now is allowed while dragging; release clamps it.
        const state = store.getState()
        if (done.moved && state.window.kind === "fixed") {
          actions.setWindow(state.window, { now: nowRef.current() })
        }
        return
      }
    }
  }

  function openDbPopoverFor(nslc: string) {
    dbPopoverGuardUntilRef.current = performance.now() + 180
    setDbPopoverRow(nslc)
  }

  function clickRow(nslc: string, mode: SelectMode) {
    if (suppressRowClickRef.current) {
      suppressRowClickRef.current = false
      return
    }
    if (mode === "only") {
      const current = store.getState().selection
      if (current.length === 1 && current[0] === nslc) {
        actions.clearSelection()
        actions.resetMapFocus()
        return
      }
      actions.select(nslc, mode)
      const coords = stationCoords(stationById.get(stationOf(nslc)))
      if (coords) {
        actions.focusMap(coords)
      }
      return
    }
    actions.select(nslc, mode)
  }

  function rowIndexAtClientY(clientY: number, rowCount: number): number {
    const scroller = scrollerRef.current
    if (!scroller || rowCount <= 0) {
      return 0
    }
    const rect = scroller.getBoundingClientRect()
    const relY = clientY - rect.top + scroller.scrollTop
    return Math.max(0, Math.min(rowCount - 1, Math.floor(relY / rowPx)))
  }

  function onRowPointerDown(
    down: ReactPointerEvent<HTMLDivElement>,
    nslc: string,
    index: number
  ) {
    if (down.button !== 0 || storeRows.length <= 1) {
      return
    }
    if (
      down.target instanceof Element &&
      down.target.closest(
        "[data-channel-spectro-db], [data-channel-spectro-db-menu], [data-channel-settings-menu]"
      ) !== null
    ) {
      return
    }
    down.currentTarget.setPointerCapture(down.pointerId)
    const next = {
      nslc,
      fromIndex: index,
      targetIndex: index,
      active: false,
      startY: down.clientY,
    }
    rowDragRef.current = next
    setRowDrag(next)
  }

  function onRowPointerMove(move: ReactPointerEvent<HTMLDivElement>) {
    const cur = rowDragRef.current
    if (!cur) {
      return
    }
    const active = cur.active || Math.abs(move.clientY - cur.startY) >= 5
    if (!active) {
      return
    }
    const scroller = scrollerRef.current
    if (scroller) {
      const rect = scroller.getBoundingClientRect()
      const edge = 36
      if (move.clientY < rect.top + edge) {
        scroller.scrollTop = Math.max(0, scroller.scrollTop - 12)
      } else if (move.clientY > rect.bottom - edge) {
        scroller.scrollTop += 12
      }
    }
    const count = frame?.rows.length ?? storeRows.length
    const targetIndex = rowIndexAtClientY(move.clientY, count)
    if (cur.active && cur.targetIndex === targetIndex) {
      return
    }
    const next = { ...cur, active: true, targetIndex }
    rowDragRef.current = next
    setRowDrag(next)
  }

  function finishRowDrag(
    end: ReactPointerEvent<HTMLDivElement>,
    commit: boolean
  ) {
    const cur = rowDragRef.current
    if (!cur) {
      return
    }
    if (end.currentTarget.hasPointerCapture(end.pointerId)) {
      end.currentTarget.releasePointerCapture(end.pointerId)
    }
    rowDragRef.current = null
    setRowDrag(null)
    if (cur.active) {
      suppressRowClickRef.current = true
      setTimeout(() => {
        suppressRowClickRef.current = false
      }, 0)
      if (commit && cur.targetIndex !== cur.fromIndex) {
        actions.reorderRow(cur.nslc, cur.targetIndex)
      }
    }
  }

  function onContextMenu(open: ContextMenuEvent) {
    pendingDbPopoverRef.current = null
    pendingDetailsRef.current = null
    setDbPopoverRow(null)
    const loc = locate(open.clientX, open.clientY)
    const inPlot =
      open.target instanceof Element &&
      open.target.closest("[data-plot]") !== null
    if (!loc || loc.index === null || !loc.row || gesture.current) {
      open.preventDefault()
      open.preventBaseUIHandler()
      return
    }
    const row = loc.row
    if (manualMode && inPlot && loc.timeAxis && !store.getState().armed) {
      const pick = hitPick(loc)
      if (pick) {
        menuPick.current = pick.id
        setHoveredPick(pick.id)
        setMenu({
          kind: "pick",
          mark: pick,
          rowNslc: row.label,
          polarity: polarityOf(pick.polarity),
          label: markLabel(pick),
        })
        return
      }
    }
    releaseMenuPick()
    setMenu({
      kind: "row",
      nslc: row.label,
      time: inPlot && loc.timeAxis ? loc.time : null,
      timeAxis: loc.timeAxis,
    })
  }

  // The label column calls back through this one stable object, refreshed
  // below on every render, so a memoised row label keeps its props equal.
  const rowActions = useRef<RowLabelActions | null>(null)
  const closeDetails = useCallback(() => setDetailsModal(null), [])

  if (empty) {
    return (
      <div className="relative flex min-h-0 flex-1 items-center justify-center px-6">
        <p
          data-ui="label"
          data-waves-empty
          className="text-center text-muted-foreground"
        >
          {t("waves.empty")}
        </p>
      </div>
    )
  }

  const rowPx = layout.rowPx
  const contentPx = Math.max(layout.contentPx, viewportPx)
  rowActions.current = {
    pointerDown: onRowPointerDown,
    pointerMove: onRowPointerMove,
    finishDrag: finishRowDrag,
    click: clickRow,
    settingsOpenChange: (nslc, nextOpen) => {
      if (!nextOpen && performance.now() < dbPopoverGuardUntilRef.current) {
        return
      }
      setDbPopoverRow((cur) => (nextOpen ? nslc : cur === nslc ? null : cur))
    },
    resizeStart: (ev, index) => {
      if (ev.button !== 0) {
        return
      }
      ev.stopPropagation()
      ev.preventDefault()
      ev.currentTarget.setPointerCapture(ev.pointerId)
      rowResizeRef.current = {
        pointerId: ev.pointerId,
        startY: ev.clientY,
        startRowPx: rowPx,
        startScrollTop: scrollerRef.current?.scrollTop ?? 0,
        rowIndex: index,
        lastPx: null,
      }
    },
    resizeMove: (ev) => {
      const drag = rowResizeRef.current
      if (!drag || drag.pointerId !== ev.pointerId) {
        return
      }
      ev.stopPropagation()
      const nextPx = clampRowHeightPx(
        drag.startRowPx + (ev.clientY - drag.startY)
      )
      drag.lastPx = nextPx
      setResizePx(nextPx)
      const scroller = scrollerRef.current
      if (scroller && drag.rowIndex > 0) {
        const nextScroll = Math.max(
          0,
          drag.startScrollTop + drag.rowIndex * (nextPx - drag.startRowPx)
        )
        scroller.scrollTop = nextScroll
        setScrollTop(nextScroll)
      }
    },
    resizeEnd: (ev) => {
      const drag = rowResizeRef.current
      if (drag?.pointerId === ev.pointerId) {
        ev.stopPropagation()
        rowResizeRef.current = null
        if (ev.currentTarget.hasPointerCapture(ev.pointerId)) {
          ev.currentTarget.releasePointerCapture(ev.pointerId)
        }
        // The drawn height stays until the engine's view holds it.
        if (drag.lastPx !== null) {
          void prefs
            .setDisplay({ row_height_px: drag.lastPx })
            .finally(() => setResizePx(null))
        }
      }
    },
    resizeCancel: (ev) => {
      if (rowResizeRef.current?.pointerId === ev.pointerId) {
        ev.stopPropagation()
        rowResizeRef.current = null
        setResizePx(null)
      }
    },
    resizeReset: () => void prefs.setDisplay({ row_height_px: null }),
  }
  const chosen = new Set(selection)
  // Read heads: per-row state from the engine's `progress.rows` while locked,
  // or from the live auto monitor's `monitorScan` (without row spinners).
  const monitorScanning = !locked && monitorScan !== null
  const scanProgress = locked
    ? jobProgress
    : monitorScan
      ? {
          stage: "monitor",
          done: 0,
          total: monitorScan.rows.length,
          rows: monitorScan.rows,
        }
      : null
  const scanScope = locked
    ? (event?.scope ?? null)
    : monitorScan
      ? { t0: edges.left, t1: monitorScan.t1 }
      : null
  const reads = (frame?.rows ?? []).map((row) => {
    const read = readRow(
      row.label,
      row.mode !== "xy",
      locked || monitorScanning,
      scanProgress,
      edges,
      scanScope
    )
    if (read && monitorScanning) {
      // Background auto-monitor scans run every few seconds; dimming the full
      // row on each cycle flashes every spectrogram dark -> bright. Keep only
      // the subtle live read-head line without row-wide dim overlays.
      return { ...read, dims: [], spinner: false }
    }
    return read
  })
  const pointerMode = panning
    ? "pan"
    : !hover
      ? "idle"
      : manualMode && armed
        ? hover.timeAxis && !locked
          ? "armed"
          : "blocked"
        : hover.pick && !locked
          ? "pick"
          : "idle"
  const captionText = (caption: CoverageCaption) => t(CAPTION_KEY[caption])

  /** Coverage captions per row: placed in the plot, or on the label when they do not fit. */
  const captions = (frame?.rows ?? []).map((row) => {
    if (row.mode === "xy" || !(edges.span > 0)) {
      return { placed: [], label: null }
    }
    const items = row.coverage.flatMap((span) => {
      const caption = coverageCaption(span.state)
      if (!caption) {
        return []
      }
      // On spectrograms, the diagonal hatch pattern alone indicates loading.
      if (row.mode === "spectrogram" && caption === "loading") {
        return []
      }
      const left = ((span.t0 - edges.left) / edges.span) * 100
      const width = ((span.t1 - span.t0) / edges.span) * 100
      const visible = (Math.min(left + width, 100) - Math.max(left, 0)) / 100
      if (width <= 0 || visible <= 0) {
        return []
      }
      return [
        {
          caption,
          left,
          width,
          t0: span.t0,
          fits: captionFits(visible, plotWidth, captionText(caption)),
        },
      ]
    })
    return {
      placed: items.filter((item) => item.fits),
      label: labelCaption(items),
    }
  })

  const menuNslc = menu?.kind === "row" ? menu.nslc : null
  const menuIndex = menuNslc
    ? storeRows.findIndex((row) => row.nslc === menuNslc)
    : -1
  const menuKind: RowKind =
    (menuNslc ? kindOf.get(menuNslc) : undefined) ?? "wave"
  const menuStation = menuNslc
    ? stationById.get(stationOf(menuNslc))
    : undefined

  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col">
      <ContextMenu.Root
        onOpenChange={(open) => {
          if (!open) {
            releaseMenuPick()
            const target = pendingDbPopoverRef.current
            if (target) {
              pendingDbPopoverRef.current = null
              setTimeout(() => openDbPopoverFor(target), 0)
            }
            const detailsTarget = pendingDetailsRef.current
            if (detailsTarget) {
              pendingDetailsRef.current = null
              setTimeout(() => setDetailsModal(detailsTarget), 0)
            }
          }
        }}
      >
        <ContextMenu.Trigger
          className="flex min-h-0 flex-1 flex-col"
          onContextMenu={onContextMenu}
        >
          <div
            ref={scrollerRef}
            data-wave-rows
            data-scroll={layout.scrolls ? "true" : "false"}
            className="relative min-h-0 flex-1 overflow-x-hidden overflow-y-auto"
            onScroll={(scroll) => {
              plotRectRef.current = null
              setScrollTop(scroll.currentTarget.scrollTop)
            }}
          >
            <div className="flex" style={{ height: contentPx }}>
              <div
                data-row-column
                className="relative shrink-0 border-r"
                style={{ width: LABEL_PX }}
              >
                {frame?.rows.map((row, index) => {
                  const timeRow =
                    row.mode === "columns" || row.mode === "polyline"
                  const half = Math.abs(row.yMax - row.yMin) / 2
                  const meta = timeRow
                    ? `${rateText(row.rate)} Hz · ±${formatScale(half)}`
                    : `${rateText(row.rate)} Hz`
                  const read = reads[index] ?? null
                  const failed = read?.state === "failed"
                  const stationKey = stationOf(row.label)
                  const station = stationById.get(stationKey)
                  const qcReason =
                    channelQc[row.label] ?? stationQc[stationKey] ?? null
                  const coords = stationCoords(station)
                  const covFlags = rowCoverageFlags(row, failed)
                  const statusEval: ChannelStatusEvaluation =
                    evaluateChannelStatus({
                      mode,
                      station,
                      nslc: row.label,
                      liveChannels,
                      qcReason,
                      rate: row.rate,
                      noData: covFlags.noData,
                      hasGaps: covFlags.hasGaps,
                      latencyS: row.latencyS,
                    })
                  const formatIssueTip = (st: ChannelHealthStatus): string => {
                    if (st === "anomaly" && statusEval.qcReason) {
                      return `${t("wave.status_anomaly")}（${t(`qc.reason_${statusEval.qcReason}`)}）`
                    }
                    if (st === "incomplete_data") {
                      return statusEval.hasGaps
                        ? `${t("wave.status_incomplete_data")}（${t("wave.status_sub_gaps")}）`
                        : t("wave.status_incomplete_data")
                    }
                    if (
                      st === "low_sample_rate" &&
                      statusEval.lowSampleRateHz !== null
                    ) {
                      return `${t("wave.status_low_sample_rate")}（${rateText(statusEval.lowSampleRateHz)} Hz）`
                    }
                    return t(`wave.status_${st}`)
                  }
                  const indicatorTip =
                    statusEval.issues.length === 0
                      ? `${t("wave.status_ready")}：${t("wave.status_desc_ready")}`
                      : statusEval.issues.map(formatIssueTip).join("\n")
                  return (
                    <RowLabel
                      key={`${index}-${row.label}`}
                      nslc={row.label}
                      index={index}
                      rowPx={rowPx}
                      selected={chosen.has(row.label)}
                      dragging={
                        rowDrag?.active === true && rowDrag.nslc === row.label
                      }
                      rowCount={storeRows.length}
                      errorTip={failed && read.error ? read.error : null}
                      failed={failed}
                      spinner={read?.spinner === true}
                      meta={meta}
                      customWinS={
                        row.mode === "spectrogram"
                          ? channelSpectroWindowS[row.label]
                          : undefined
                      }
                      caption={captions[index]?.label ?? null}
                      qcReason={qcReason}
                      hasLocation={coords !== null}
                      hasResponse={stationHasResponse(station, row.label)}
                      status={statusEval.primary}
                      issues={statusEval.issues.join(",")}
                      indicatorTip={indicatorTip}
                      kind={kindOf.get(row.label) ?? "wave"}
                      rate={row.rate}
                      autoMin={row.grid?.dbMin ?? Number.NaN}
                      autoMax={row.grid?.dbMax ?? Number.NaN}
                      palette={spectroPalette}
                      globalRange={spectroDb}
                      customRange={channelSpectroDb[row.label]}
                      globalWindowS={spectroWindowS}
                      customWindowS={channelSpectroWindowS[row.label]}
                      lat={coords?.lat ?? null}
                      lon={coords?.lon ?? null}
                      settingsOpen={dbPopoverRow === row.label}
                      actions={rowActions}
                    />
                  )
                })}
                {rowDrag?.active && rowDrag.targetIndex !== rowDrag.fromIndex ? (
                  <div
                    data-row-drop-line
                    aria-hidden="true"
                    className="pointer-events-none absolute inset-x-0 z-30 h-[2px] bg-accent shadow-[0_0_6px_var(--accent)]"
                    style={{
                      top:
                        (rowDrag.targetIndex > rowDrag.fromIndex
                          ? rowDrag.targetIndex + 1
                          : rowDrag.targetIndex) *
                          rowPx -
                        1,
                    }}
                  />
                ) : null}
              </div>
              <div
                ref={plotRef}
                data-plot
                data-locked={locked ? "true" : "false"}
                data-pointer={pointerMode}
                className={cn(
                  "relative min-w-0 flex-1 overflow-x-clip",
                  pointerMode === "pan" && "cursor-grabbing",
                  pointerMode === "pick" && "cursor-ew-resize",
                  pointerMode === "armed" && "cursor-crosshair",
                  pointerMode === "blocked" && "cursor-not-allowed",
                  pointerMode === "idle" &&
                    (locked ? "cursor-progress" : "cursor-default")
                )}
                style={{ height: contentPx }}
                onPointerEnter={() => {
                  plotRectRef.current = null
                }}
                onPointerDown={onPointerDown}
                onPointerMove={onPointerMove}
                onPointerUp={onPointerUp}
                onPointerCancel={(cancel) => endGesture(cancel.currentTarget)}
                onPointerLeave={() => {
                  if (!gesture.current) {
                    clearHover()
                  }
                }}
              >
                <div className="sticky top-0" style={{ height: viewportPx }}>
                  <WaveCanvas
                    frame={frame}
                    edgesRef={edgesRef}
                    getEdges={getEdges}
                    layoutRef={layoutRef}
                    scrollRef={scrollerRef}
                    animate={live}
                    paintKey={`${edges.left}:${edges.span}:${rowPx}`}
                    spectroPalette={spectroPalette}
                    spectroDb={spectroDb}
                    channelSpectroDb={channelSpectroDb}
                    onDrawn={(drawn) => {
                      void engine.frameDrawn(drawn)
                    }}
                    onWidth={onWidth}
                  />
                </div>
                {rowDrag?.active && rowDrag.targetIndex !== rowDrag.fromIndex ? (
                  <div
                    aria-hidden="true"
                    className="pointer-events-none absolute inset-x-0 z-30 h-[2px] bg-accent/80 shadow-[0_0_6px_var(--accent)]"
                    style={{
                      top:
                        (rowDrag.targetIndex > rowDrag.fromIndex
                          ? rowDrag.targetIndex + 1
                          : rowDrag.targetIndex) *
                          rowPx -
                        1,
                    }}
                  />
                ) : null}
                {reads
                  .slice(range.first, range.last + 1)
                  .map((read, offset) => {
                    const index = range.first + offset
                    return read ? (
                      <ReadOverlay
                        key={`read-${index}-${read.station}`}
                        label={frame?.rows[index]?.label ?? ""}
                        read={read}
                        top={index * rowPx}
                        rowPx={rowPx}
                        moving={(!live && !viewMoved) || monitorScanning}
                      />
                    ) : null
                  })}
                {sweepKey > 0 && !locked && frame ? (
                  <div
                    key={`sweep-${sweepKey}`}
                    data-monitor-sweep
                    aria-hidden
                    className="qn-scan-sweep pointer-events-none absolute inset-x-0 top-0 z-[3] motion-reduce:hidden"
                    style={{ height: contentPx }}
                    onAnimationEnd={() => setSweepKey(0)}
                  >
                    <span className="absolute inset-y-0 right-full w-10 bg-gradient-to-r from-transparent to-accent/15" />
                    <span className="absolute inset-y-0 left-0 w-px bg-accent" />
                  </div>
                ) : null}
                {frame
                  ? frame.rows
                      .slice(range.first, range.last + 1)
                      .map((row, offset) => {
                        const index = range.first + offset
                        const top = index * rowPx
                        const station = stationOf(row.label)
                        return (
                          <RowOverlay
                            key={`${index}-${row.label}`}
                            row={row}
                            index={index}
                            top={top}
                            rowPx={rowPx}
                            plotWidth={plotWidth}
                            edges={edges}
                            placed={captions[index]?.placed ?? []}
                            captionText={captionText}
                            marks={marks.get(station) ?? NO_MARKS}
                            autoPicks={
                              autoPicksByStation.get(station) ?? NO_AUTO_PICKS
                            }
                            hovered={menuPick.current ?? hovered}
                            selected={selectedPick}
                            preview={preview}
                            stale={stale}
                            locale={locale}
                          />
                        )
                      })
                  : null}
                {frame ? (
                  <CrosshairLayer
                    rows={frame.rows}
                    first={range.first}
                    last={range.last}
                    rowPx={rowPx}
                    edges={edges}
                  />
                ) : null}
                {box ? (
                  <div
                    data-box
                    className="pointer-events-none absolute top-0 z-[4] border-x border-accent/70 bg-accent/15"
                    style={{
                      height: contentPx,
                      left: Math.min(box.x0, box.x1),
                      width: Math.abs(box.x1 - box.x0),
                    }}
                  />
                ) : null}
                {pointerMode === "armed" && hover && armed ? (
                  <span
                    data-armed-cursor={armed}
                    className="pointer-events-none absolute z-[6] font-mono text-[11px] leading-none font-semibold"
                    style={{
                      ...tipStyle(hover.x, hover.y, plotWidth, contentPx, 8),
                      color: phaseColor(armed),
                    }}
                  >
                    {armed}
                  </span>
                ) : null}
                {preview && preview.time !== preview.from ? (
                  <span
                    data-ui="label"
                    data-pick-drag-readout
                    className="pointer-events-none absolute z-[6] rounded-[3px] border bg-popover px-1.5 py-0.5 font-mono text-[11px] whitespace-nowrap text-foreground tabular-nums shadow-sm"
                    style={tipStyle(preview.x, preview.y, plotWidth, contentPx)}
                  >
                    {clockMs(preview.time, offsetSeconds)}{" "}
                    <span className="text-muted-foreground">
                      ({signed(preview.time - preview.from, 2)}s)
                    </span>
                  </span>
                ) : null}
                {hover?.pick &&
                (hover.pick.owner !== "current" || locked) &&
                !preview ? (
                  <span
                    data-ui="label"
                    data-pick-tip={hover.pick.id}
                    className="pointer-events-none absolute z-[6] flex flex-col rounded-[3px] border bg-popover px-1.5 py-0.5 font-mono text-[11px] whitespace-nowrap text-muted-foreground"
                    style={tipStyle(hover.x, hover.y, plotWidth, contentPx)}
                  >
                    {hover.pick.owner !== "current" ? (
                      <span>
                        {fill(t("pick.tip"), {
                          owner:
                            hover.pick.owner === "unassociated"
                              ? t("pick.unassociated")
                              : fill(t("pick.event"), {
                                  number: String(hover.pick.number ?? "?"),
                                }),
                          method: formatPickMethod(hover.pick.method, t),
                          probability: probabilityText(hover.pick.probability),
                        })}
                      </span>
                    ) : null}
                    {/* The engine refuses pick edits while a job runs. */}
                    {locked ? (
                      <span data-busy-reason className="font-sans">
                        {t("events.busy")}
                      </span>
                    ) : null}
                  </span>
                ) : null}
                {pointerMode === "blocked" && hover ? (
                  <span
                    data-ui="label"
                    className="pointer-events-none absolute z-[6] rounded-[3px] border bg-popover px-1.5 py-0.5 text-[11px] whitespace-nowrap text-muted-foreground"
                    style={tipStyle(hover.x, hover.y, plotWidth, contentPx)}
                  >
                    {t("wave.no_time")}
                  </span>
                ) : null}
                {!frame ? (
                  <p
                    data-ui="label"
                    className="pointer-events-none absolute inset-x-0 top-0 flex items-center justify-center text-muted-foreground"
                    style={{ height: viewportPx }}
                  >
                    {t("wave.waiting")}
                  </p>
                ) : null}
              </div>
            </div>
          </div>
        </ContextMenu.Trigger>
        <ContextMenu.Portal>
          <ContextMenu.Positioner className={POSITIONER}>
            <ContextMenu.Popup
              data-row-menu={menu?.kind === "row" ? "" : undefined}
              data-pick-menu={menu?.kind === "pick" ? "" : undefined}
              className={POPUP}
            >
              {menu?.kind === "pick" ? (
                <PickMenu
                  target={menu}
                  locked={locked}
                  locale={locale}
                  onSwitch={(id) =>
                    events.command({ type: "select_event", id })
                  }
                />
              ) : menu?.kind === "row" ? (
                <>
                  <div className={cn(LABEL, "font-mono")}>
                    {rowLabel(menu.nslc)}
                  </div>
                  <ContextMenu.Item
                    data-menu="channel-details"
                    className={ITEM}
                    onClick={() => {
                      pendingDetailsRef.current = {
                        nslc: menu.nslc,
                        t0: frame?.t0,
                        t1: frame?.t1,
                      }
                    }}
                  >
                    <InfoIcon className="size-3 text-muted-foreground" />
                    <span>{t("wave.channel_details_menu")}</span>
                  </ContextMenu.Item>
                  <ContextMenu.Item
                    data-menu="channel-settings"
                    className={ITEM}
                    onClick={() => {
                      pendingDbPopoverRef.current = menu.nslc
                    }}
                  >
                    <SlidersHorizontalIcon className="size-3 text-muted-foreground" />
                    <span>{t("wave.channel_settings_menu")}</span>
                    {channelSpectroDb[menu.nslc] !== undefined ||
                    channelSpectroWindowS[menu.nslc] !== undefined ? (
                      <span className="ml-auto rounded-[2px] border border-accent/40 bg-accent/15 px-1 py-px text-[9px] font-medium text-accent">
                        {t("wave.channel_settings_customized")}
                      </span>
                    ) : null}
                  </ContextMenu.Item>
                  <ContextMenu.SubmenuRoot>
                    <ContextMenu.SubmenuTrigger
                      data-menu="view"
                      className={cn(ITEM, "justify-between")}
                    >
                      {t("wave.view")}
                      <ChevronRightIcon className="size-3 text-dim" />
                    </ContextMenu.SubmenuTrigger>
                    <ContextMenu.Portal>
                      <ContextMenu.Positioner
                        className={POSITIONER}
                        alignOffset={-4}
                        sideOffset={2}
                      >
                        <ContextMenu.Popup className={POPUP}>
                          <ContextMenu.RadioGroup
                            value={menuKind}
                            onValueChange={(value: RowKind) =>
                              actions.setKind([menu.nslc], value)
                            }
                          >
                            {VIEW_KINDS.map((item) => (
                              <ContextMenu.RadioItem
                                key={item.kind}
                                value={item.kind}
                                closeOnClick
                                data-kind={item.kind}
                                className={ITEM}
                              >
                                <span className={CHECK}>
                                  <ContextMenu.RadioItemIndicator>
                                    ✓
                                  </ContextMenu.RadioItemIndicator>
                                </span>
                                {t(item.label)}
                                <span className="ml-auto pl-4 font-mono text-dim">
                                  {item.letter}
                                </span>
                              </ContextMenu.RadioItem>
                            ))}
                          </ContextMenu.RadioGroup>
                        </ContextMenu.Popup>
                      </ContextMenu.Positioner>
                    </ContextMenu.Portal>
                  </ContextMenu.SubmenuRoot>
                  {storeRows.length > 1 ? (
                    <ContextMenu.Item
                      data-menu="view-apply-all"
                      className={ITEM}
                      onClick={() => actions.setAllKind(menuKind)}
                    >
                      {t("wave.view_apply_all")}
                    </ContextMenu.Item>
                  ) : null}
                  <ContextMenu.Separator className={SEPARATOR} />
                  {manualMode ? (
                    (["P", "S"] as const).map((phase) => (
                      <ContextMenu.Item
                        key={phase}
                        data-menu={`place-${phase}`}
                        className={ITEM}
                        disabled={
                          menu.time === null || !menu.timeAxis || locked
                        }
                        title={locked ? t("events.busy") : undefined}
                        onClick={() => {
                          if (menu.time !== null) {
                            picks.place(menu.nslc, phase, menu.time)
                          }
                        }}
                      >
                        {t(phase === "P" ? "wave.place_p" : "wave.place_s")}
                      </ContextMenu.Item>
                    ))
                  ) : (
                    <ContextMenu.Item
                      data-menu="open-manual-window"
                      className={ITEM}
                      onClick={() => {
                        const t0 = edgesRef.current.left
                        const span = Math.min(
                          Math.max(edgesRef.current.span, 300),
                          7200
                        )
                        const t1 = t0 + span
                        void engine
                          .openManualWindow({
                            tab: "history",
                            t0: Number.isFinite(t0) ? t0 : undefined,
                            t1: Number.isFinite(t1) ? t1 : undefined,
                          })
                          .catch(() => undefined)
                      }}
                    >
                      {t("mode.analyze_window_manual")}
                    </ContextMenu.Item>
                  )}
                  <ContextMenu.Separator className={SEPARATOR} />
                  <ContextMenu.Item
                    data-menu="up"
                    className={ITEM}
                    disabled={menuIndex <= 0}
                    onClick={() => actions.moveRow(menu.nslc, -1)}
                  >
                    {t("wave.move_up")}
                  </ContextMenu.Item>
                  <ContextMenu.Item
                    data-menu="down"
                    className={ITEM}
                    disabled={
                      menuIndex < 0 || menuIndex >= storeRows.length - 1
                    }
                    onClick={() => actions.moveRow(menu.nslc, 1)}
                  >
                    {t("wave.move_down")}
                  </ContextMenu.Item>
                  <ContextMenu.Separator className={SEPARATOR} />
                  <ContextMenu.Item
                    data-menu="analysis"
                    className={ITEM}
                    onClick={() => {
                      void engine
                        .openAnalysisWindow(
                          menu.nslc,
                          frame?.t0,
                          frame?.t1
                        )
                        .catch(() => undefined)
                    }}
                  >
                    {t("wave.open_analysis")}
                  </ContextMenu.Item>
                  <ContextMenu.Item
                    data-menu="helicorder"
                    className={ITEM}
                    onClick={() => {
                      void engine
                        .openHelicorderWindow(menu.nslc)
                        .catch(() => undefined)
                    }}
                  >
                    {t("wave.show_helicorder")}
                  </ContextMenu.Item>
                  <ContextMenu.Item
                    data-menu="map"
                    className={ITEM}
                    onClick={() => actions.showOnMap(stationCoords(menuStation))}
                  >
                    {t("wave.show_map")}
                  </ContextMenu.Item>
                  <ContextMenu.Separator className={SEPARATOR} />
                  <ContextMenu.Item
                    data-menu="remove"
                    className={ITEM}
                    onClick={() => actions.removeRows([menu.nslc])}
                  >
                    {t("wave.remove_row")}
                  </ContextMenu.Item>
                </>
              ) : null}
            </ContextMenu.Popup>
          </ContextMenu.Positioner>
        </ContextMenu.Portal>
      </ContextMenu.Root>
      <div className="flex h-5 shrink-0 border-t">
        <div className="shrink-0 border-r" style={{ width: LABEL_PX }} />
        <div
          className="pointer-events-none relative h-full"
          style={{ width: plotWidth }}
        >
          {(frame ? timeAxisTicks(frame.ticks, edges, plotWidth) : []).map(
            (tick) => (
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
                    className="absolute top-0 left-1 font-mono text-[10px] leading-5 whitespace-nowrap text-muted-foreground"
                  >
                    {tick.label}
                  </span>
                ) : null}
              </div>
            )
          )}
        </div>
      </div>
      {detailsModal ? (
        <ChannelDetailsModal
          nslc={detailsModal.nslc}
          t0={detailsModal.t0}
          t1={detailsModal.t1}
          onClose={closeDetails}
        />
      ) : null}
    </div>
  )
}

/** What a row label calls back into the stage with (see `rowActions`). */
interface RowLabelActions {
  pointerDown(
    down: ReactPointerEvent<HTMLDivElement>,
    nslc: string,
    index: number
  ): void
  pointerMove(move: ReactPointerEvent<HTMLDivElement>): void
  finishDrag(end: ReactPointerEvent<HTMLDivElement>, commit: boolean): void
  click(nslc: string, mode: SelectMode): void
  settingsOpenChange(nslc: string, open: boolean): void
  resizeStart(ev: ReactPointerEvent<HTMLDivElement>, index: number): void
  resizeMove(ev: ReactPointerEvent<HTMLDivElement>): void
  resizeEnd(ev: ReactPointerEvent<HTMLDivElement>): void
  resizeCancel(ev: ReactPointerEvent<HTMLDivElement>): void
  resizeReset(): void
}

/**
 * One row of the label column: station and channel, status bar, the second
 * line (rate, scale, spectrogram window, coverage caption), the channel
 * settings popover and the height handle. Memoised on plain values and one
 * stable callback object, so the stage's live overlay renders (up to 10 a
 * second) leave the labels and their popovers alone.
 */
const RowLabel = memo(function RowLabel({
  nslc,
  index,
  rowPx,
  selected,
  dragging,
  rowCount,
  errorTip,
  failed,
  spinner,
  meta,
  customWinS,
  caption,
  qcReason,
  hasLocation,
  hasResponse,
  status,
  issues,
  indicatorTip,
  kind,
  rate,
  autoMin,
  autoMax,
  palette,
  globalRange,
  customRange,
  globalWindowS,
  customWindowS,
  lat,
  lon,
  settingsOpen,
  actions,
}: {
  nslc: string
  index: number
  rowPx: number
  selected: boolean
  dragging: boolean
  rowCount: number
  /** The read failure, shown as the label's tooltip. */
  errorTip: string | null
  failed: boolean
  spinner: boolean
  meta: string
  customWinS: number | undefined
  caption: CoverageCaption | null
  qcReason: string | null
  hasLocation: boolean
  hasResponse: boolean
  status: ChannelHealthStatus
  /** Every active issue, comma separated. */
  issues: string
  indicatorTip: string
  kind: RowKind
  rate: number
  autoMin: number
  autoMax: number
  palette: SpectroPalette
  globalRange: SpectroDbRange
  customRange: SpectroDbRange | undefined
  globalWindowS: number
  customWindowS: number | undefined
  lat: number | null
  lon: number | null
  settingsOpen: boolean
  actions: RefObject<RowLabelActions | null>
}) {
  const { t } = useLocale()
  const engine = useEngine()
  const parts = rowParts(nslc)
  const coords = useMemo(
    () => (lat !== null && lon !== null ? { lat, lon } : null),
    [lat, lon]
  )
  const onSettingsOpenChange = useCallback(
    (open: boolean) => actions.current?.settingsOpenChange(nslc, open),
    [actions, nslc]
  )
  const qcTip = qcReason
    ? `${t("wave.status_anomaly")}：${t(`qc.reason_${qcReason}`)}`
    : null
  const draggable = rowCount > 1
  return (
    <div
      role="button"
      tabIndex={-1}
      data-ui="control"
      data-row={nslc}
      data-selected={selected ? "true" : "false"}
      data-dragging={dragging ? "true" : undefined}
      title={errorTip ?? t("wave.label_tip")}
      className={cn(
        "group absolute inset-x-0 flex items-center justify-between gap-1 overflow-hidden border-b border-border/60 pr-1 pl-1.5 select-none",
        dragging
          ? "z-20 cursor-grabbing bg-raised/95 ring-1 ring-accent/70"
          : draggable
            ? selected
              ? "cursor-grab bg-raised"
              : "cursor-grab hover:bg-raised/40"
            : selected
              ? "cursor-default bg-raised"
              : "cursor-default hover:bg-raised/40"
      )}
      style={{ top: index * rowPx, height: rowPx }}
      onPointerDown={(down) => actions.current?.pointerDown(down, nslc, index)}
      onPointerMove={(move) => actions.current?.pointerMove(move)}
      onPointerUp={(up) => actions.current?.finishDrag(up, true)}
      onPointerCancel={(cancel) => actions.current?.finishDrag(cancel, false)}
      onClick={(click) => {
        if (
          click.target instanceof Node &&
          !click.currentTarget.contains(click.target)
        ) {
          return
        }
        actions.current?.click(nslc, selectMode(click))
      }}
      onDoubleClick={(ev) => {
        if (
          ev.target instanceof Node &&
          !ev.currentTarget.contains(ev.target)
        ) {
          return
        }
        if (
          ev.target instanceof Element &&
          ev.target.closest(
            'button, input, select, textarea, [data-ui="control"]'
          )
        ) {
          return
        }
        void engine.openHelicorderWindow(nslc).catch(() => undefined)
      }}
    >
      {selected ? (
        <span
          data-row-accent
          className="absolute inset-y-0 left-0 w-[2px] bg-accent"
        />
      ) : null}
      <div className="relative flex min-w-0 flex-1 items-center gap-1.5">
        <span
          data-row-location={hasLocation ? "known" : "unknown"}
          data-row-response={hasResponse ? "known" : "unknown"}
          data-row-status={status}
          data-row-issues={issues}
          data-row-qc={qcReason ?? undefined}
          title={indicatorTip}
          className={cn(
            "h-6 w-[2px] shrink-0 rounded-full",
            CHANNEL_STATUS_META[status].barClass
          )}
        />
        <div className="flex min-w-0 flex-1 flex-col justify-center">
          <span className="flex min-w-0 items-center gap-1 whitespace-nowrap">
            <span
              data-row-station
              className={cn(
                "shrink-0 font-mono",
                failed || qcReason ? "text-danger" : "text-foreground"
              )}
            >
              {parts.station}
            </span>
            {parts.channel ? (
              <span data-row-channel className="truncate font-mono text-dim">
                {parts.channel}
              </span>
            ) : null}
            {qcReason ? (
              <span
                data-row-qc-badge
                title={qcTip ?? undefined}
                className="shrink-0 rounded-[2px] bg-danger/20 px-1 font-mono text-[9px] leading-tight font-semibold text-danger"
              >
                QC
              </span>
            ) : null}
            {spinner ? (
              <Spinner className="size-2.5 self-center text-muted-foreground" />
            ) : null}
          </span>
          <span
            data-row-meta
            className="truncate font-mono text-[10px] leading-[13px] whitespace-nowrap text-muted-foreground"
          >
            <span>{meta}</span>
            {customWinS !== undefined ? (
              <span data-row-spectro-window className="text-accent/90">
                {" · "}
                {formatSpectroWindowS(customWinS)}
              </span>
            ) : null}
            {caption ? (
              <span
                data-row-caption={caption}
                className={caption === "failed" ? "text-danger" : undefined}
              >
                {" · "}
                {t(CAPTION_KEY[caption])}
              </span>
            ) : null}
          </span>
        </div>
      </div>
      <ChannelSettingsPopover
        nslc={nslc}
        label={rowLabel(nslc)}
        kind={kind}
        rowCount={rowCount}
        rate={rate}
        autoMin={autoMin}
        autoMax={autoMax}
        palette={palette}
        globalRange={globalRange}
        customRange={customRange}
        globalWindowS={globalWindowS}
        customWindowS={customWindowS}
        coords={coords}
        open={settingsOpen}
        onOpenChange={onSettingsOpenChange}
      />
      <div
        data-ui="control"
        data-row-resize-handle
        title={t("wave.row_height_resize_tip")}
        className="absolute inset-x-0 bottom-0 z-20 h-[5px] cursor-ns-resize transition-colors hover:bg-accent/55"
        onPointerDown={(ev) => actions.current?.resizeStart(ev, index)}
        onPointerMove={(ev) => actions.current?.resizeMove(ev)}
        onPointerUp={(ev) => actions.current?.resizeEnd(ev)}
        onPointerCancel={(ev) => actions.current?.resizeCancel(ev)}
        onClick={(ev) => ev.stopPropagation()}
        onDoubleClick={(ev) => {
          ev.stopPropagation()
          actions.current?.resizeReset()
        }}
      />
    </div>
  )
})

/**
 * One row's read state while a job runs (DESIGN.md "Read heads"): the parts
 * the engine has not read are drawn at 70% (a 30% veil of the plot
 * background, which is what dimming the canvas did), and the head is a 1 px
 * accent line at the reported position. It sits right above the canvas and
 * under every mark. It moves only when a notice moves it; `moving` allows a
 * 120 ms slide then (none while live or while the view moves, where it would
 * trail the traces, and none under reduced motion).
 */
function ReadOverlay({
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
function CrosshairLayer({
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
function RowOverlay({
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
}) {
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
              (m) => m.phase === pick.phase && Math.abs(m.time - pick.time) <= 0.5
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
      {placed.map((item) => (
        <div
          key={`cov-${item.caption}-${item.t0}`}
          data-coverage-label
          className={cn(
            "pointer-events-none absolute flex items-center justify-center text-[11px] whitespace-nowrap",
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
              className="pointer-events-none absolute left-1 z-[5] rounded-sm bg-black/55 px-0.5 font-mono text-[10px] leading-[12px] whitespace-nowrap text-white"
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
              className="absolute top-[2px] left-[3px] rounded-[2px] px-[3px] font-mono text-[10px] leading-[13px] font-semibold whitespace-nowrap"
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
              opacity: stale ? 0.45 : 0.9,
            }}
          >
            {mark.showLabel ? (
              <span
                className="absolute bottom-[3px] left-[3px] font-mono text-[10px] leading-none font-medium"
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
        className="absolute top-[2px] left-[3px] rounded-[2px] px-[3px] font-mono text-[10px] leading-[13px] font-semibold whitespace-nowrap"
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

const POLARITIES: {
  value: "Up" | "Down" | "Unknown"
  label: string
  glyph: string
}[] = [
  { value: "Up", label: "wave.polarity_up", glyph: "▲" },
  { value: "Down", label: "wave.polarity_down", glyph: "▼" },
  { value: "Unknown", label: "wave.polarity_unknown", glyph: "" },
]

function PickMenu({
  target,
  locked,
  locale,
  onSwitch,
}: {
  target: Extract<MenuTarget, { kind: "pick" }>
  locked: boolean
  locale: Locale
  onSwitch: (eventId: string) => void
}) {
  const picks = usePickCommands()
  const t = (key: string) => translate(locale, key)
  const mark = target.mark
  const id = mark.id
  const owner =
    mark.owner === "unassociated"
      ? t("pick.unassociated")
      : mark.owner === "other"
        ? fill(t("pick.event"), { number: String(mark.number ?? "?") })
        : null
  return (
    <>
      <div className={cn(LABEL, "flex items-center gap-2")}>
        <span
          className="font-mono font-semibold"
          style={{ color: markColor(mark) }}
        >
          {target.label}
        </span>
        <span className="font-mono">{rowLabel(mark.nslc)}</span>
        {owner ? (
          <span data-pick-owner className="ml-auto pl-2">
            {owner}
          </span>
        ) : null}
      </div>
      {/* The engine refuses pick edits while a job runs. */}
      {locked ? (
        <div data-busy-reason className={LABEL}>
          {t("events.busy")}
        </div>
      ) : null}
      <ContextMenu.SubmenuRoot disabled={locked}>
        <ContextMenu.SubmenuTrigger
          data-menu="phase"
          className={cn(ITEM, "justify-between")}
        >
          {t("wave.phase")}
          <span className="flex items-center gap-1">
            <span className="font-mono text-dim">{mark.phase}</span>
            <ChevronRightIcon className="size-3 text-dim" />
          </span>
        </ContextMenu.SubmenuTrigger>
        <ContextMenu.Portal>
          <ContextMenu.Positioner
            className={POSITIONER}
            alignOffset={-4}
            sideOffset={2}
          >
            <ContextMenu.Popup className={POPUP}>
              <ContextMenu.RadioGroup
                value={mark.phase}
                onValueChange={(value: Phase) => {
                  if (value !== mark.phase) {
                    picks.phase(id, value)
                  }
                }}
              >
                {(["P", "S"] as const).map((phase) => (
                  <ContextMenu.RadioItem
                    key={phase}
                    value={phase}
                    closeOnClick
                    data-phase={phase}
                    className={ITEM}
                  >
                    <span className={CHECK}>
                      <ContextMenu.RadioItemIndicator>
                        ✓
                      </ContextMenu.RadioItemIndicator>
                    </span>
                    <span
                      className="font-mono"
                      style={{ color: phaseColor(phase) }}
                    >
                      {phase}
                    </span>
                  </ContextMenu.RadioItem>
                ))}
              </ContextMenu.RadioGroup>
            </ContextMenu.Popup>
          </ContextMenu.Positioner>
        </ContextMenu.Portal>
      </ContextMenu.SubmenuRoot>
      <ContextMenu.SubmenuRoot disabled={locked}>
        <ContextMenu.SubmenuTrigger
          data-menu="polarity"
          className={cn(ITEM, "justify-between")}
        >
          {t("wave.polarity")}
          <ChevronRightIcon className="size-3 text-dim" />
        </ContextMenu.SubmenuTrigger>
        <ContextMenu.Portal>
          <ContextMenu.Positioner
            className={POSITIONER}
            alignOffset={-4}
            sideOffset={2}
          >
            <ContextMenu.Popup className={POPUP}>
              <ContextMenu.RadioGroup
                value={target.polarity}
                onValueChange={(value: "Up" | "Down" | "Unknown") =>
                  picks.polarity(id, value)
                }
              >
                {POLARITIES.map((item) => (
                  <ContextMenu.RadioItem
                    key={item.value}
                    value={item.value}
                    closeOnClick
                    data-polarity={item.value}
                    className={ITEM}
                  >
                    <span className={CHECK}>
                      <ContextMenu.RadioItemIndicator>
                        ✓
                      </ContextMenu.RadioItemIndicator>
                    </span>
                    {t(item.label)}
                    <span className="ml-auto pl-4 text-dim">{item.glyph}</span>
                  </ContextMenu.RadioItem>
                ))}
              </ContextMenu.RadioGroup>
            </ContextMenu.Popup>
          </ContextMenu.Positioner>
        </ContextMenu.Portal>
      </ContextMenu.SubmenuRoot>
      <ContextMenu.SubmenuRoot disabled={locked}>
        <ContextMenu.SubmenuTrigger
          data-menu="weight"
          className={cn(ITEM, "justify-between")}
        >
          {t("wave.weight")}
          <span className="flex items-center gap-1">
            <span className="font-mono text-dim">{mark.weight}</span>
            <ChevronRightIcon className="size-3 text-dim" />
          </span>
        </ContextMenu.SubmenuTrigger>
        <ContextMenu.Portal>
          <ContextMenu.Positioner
            className={POSITIONER}
            alignOffset={-4}
            sideOffset={2}
          >
            <ContextMenu.Popup className={POPUP}>
              <ContextMenu.RadioGroup
                value={mark.weight}
                onValueChange={(value: number) => picks.weight(id, value)}
              >
                {[0, 1, 2, 3, 4].map((weight) => (
                  <ContextMenu.RadioItem
                    key={weight}
                    value={weight}
                    closeOnClick
                    data-weight={weight}
                    className={ITEM}
                  >
                    <span className={CHECK}>
                      <ContextMenu.RadioItemIndicator>
                        ✓
                      </ContextMenu.RadioItemIndicator>
                    </span>
                    <span className="font-mono">{weight}</span>
                  </ContextMenu.RadioItem>
                ))}
              </ContextMenu.RadioGroup>
            </ContextMenu.Popup>
          </ContextMenu.Positioner>
        </ContextMenu.Portal>
      </ContextMenu.SubmenuRoot>
      <ContextMenu.Separator className={SEPARATOR} />
      <ContextMenu.Item
        data-menu="associate"
        className={ITEM}
        disabled={locked || mark.owner === "current"}
        onClick={() => picks.associate(id)}
      >
        {t("pick.associate")}
        <span className="ml-auto pl-4 font-mono text-dim">A</span>
      </ContextMenu.Item>
      <ContextMenu.Item
        data-menu="unassociate"
        className={ITEM}
        disabled={locked || mark.owner === "unassociated"}
        onClick={() => picks.unassociate(id)}
      >
        {t("pick.unassociate")}
        <span className="ml-auto pl-4 font-mono text-dim">U</span>
      </ContextMenu.Item>
      {mark.owner === "other" && mark.eventId !== null ? (
        <ContextMenu.Item
          data-menu="switch-event"
          className={ITEM}
          disabled={locked}
          onClick={() => {
            if (mark.eventId !== null) {
              onSwitch(mark.eventId)
            }
          }}
        >
          {fill(t("pick.switch_event"), {
            number: String(mark.number ?? "?"),
          })}
        </ContextMenu.Item>
      ) : null}
      <ContextMenu.Separator className={SEPARATOR} />
      <ContextMenu.Item
        data-menu="delete-pick"
        className={cn(ITEM, "text-danger")}
        disabled={locked}
        onClick={() => picks.remove(id)}
      >
        {t("wave.delete_pick")}
      </ContextMenu.Item>
    </>
  )
}

function xyReadout(
  locale: Locale,
  xy: XyAxes,
  x: number,
  localY: number,
  plotWidth: number,
  rowPx: number
): string {
  const rect = xyPlotRect(
    xy.kind === "particle" ? "particle" : "spectra",
    plotWidth,
    rowPx
  )
  const hit = xyFromPointer(x, localY, rect, {
    xMin: xy.xMin,
    xMax: xy.xMax,
    yMin: xy.yMin,
    yMax: xy.yMax,
    xLog: xy.xLog,
  })
  const xText = hit ? formatValue(hit.x) : "—"
  const yText = hit ? formatValue(hit.y) : "—"
  return `${translate(locale, xy.xLabel)} ${xText}  ${translate(locale, xy.yLabel)} ${yText}`
}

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
        style={{ top: rowTop + rowH - 13, left: rect.left, width: rect.width }}
      >
        {t(xy.xLabel)}
      </span>
      {xTicks.map((tick) => (
        <span
          key={`x-${tick.text}-${tick.x}`}
          data-ui="label"
          data-xy-tick="x"
          data-xy-row={index}
          className="pointer-events-none absolute h-3 font-mono text-[10px] leading-3 whitespace-nowrap text-muted-foreground"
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
          className="pointer-events-none absolute h-3 font-mono text-[10px] leading-3 whitespace-nowrap text-muted-foreground"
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
