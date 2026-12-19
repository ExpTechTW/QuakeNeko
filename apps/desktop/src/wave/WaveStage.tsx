import {
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
  type Ref,
} from "react"
import { ContextMenu } from "@base-ui/react/context-menu"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import type { MonitorPickItem, RowKind, Station } from "@/engine/client.ts"
import type { Row } from "@/engine/frame.ts"
import { clockMs, signed } from "@/event/format.ts"
import { formatPickMethod } from "@/event/panel.ts"
import { fill } from "@/i18n/index.ts"
import { useRootPx } from "@/lib/density.ts"
import { visibleInterval } from "@/lib/visibility.ts"
import { useSection } from "@/state/config.ts"
import { filterChipText } from "@/state/filters.ts"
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
  type SelectMode,
} from "@/state/workspace.ts"
import { cn } from "cn"
import { usePickCommands } from "./commands.ts"
import type { RowLayout as CanvasLayout } from "./draw.ts"
import { livePixel } from "./geometry.ts"
import { readRow } from "./heads.ts"
import {
  AXIS_CHAR_PX,
  BOX_MIN_PX,
  boxZoomRange,
  captionFits,
  coverageCaption,
  HIT_PX,
  polarityOf,
  type CoverageCaption,
} from "./interact.ts"
import { POPUP, POSITIONER } from "./menu.ts"
import { setWaveReadout } from "./readout.ts"
import {
  hitMark,
  markLabel,
  marksByStation,
  phaseColor,
  probabilityText,
  waveMarks,
  type WaveMark,
} from "./marks.ts"
import { PickMenu, type PickMenuTarget } from "./PickMenu.tsx"
import { RowContextMenu, type RowMenuTarget } from "./RowContextMenu.tsx"
import { RowLabel, type RowLabelActions } from "./RowLabel.tsx"
import { rowMeta, scaleOwnLine } from "./rowAxis.ts"
import {
  CrosshairLayer,
  PlotGrid,
  ReadOverlay,
  RowOverlay,
} from "./RowOverlays.tsx"
import {
  clampRowHeightPx,
  evaluateChannelStatus,
  labelCaption,
  rowAtY,
  rowCoverageFlags,
  rowLayout,
  ROW_MIN_PX,
  stationHasResponse,
  stoppedForS,
  visibleRange,
  type ChannelHealthStatus,
  type ChannelStatusEvaluation,
} from "./rows.ts"
import {
  colourBarLines,
  rememberSpectro,
  spectroAxisLayout,
  spectroCell,
  type SpectroCopy,
} from "./spectro.ts"
import {
  CAPTION_KEY,
  edgesOf,
  heldEdges,
  rateText,
  selectMode,
  stationCoords,
  tipStyle,
} from "./stageGeometry.ts"
import { timeStrip } from "./timeStrip.ts"
import { WaveCanvas } from "./WaveCanvas.tsx"
import { xyReadout } from "./XyChrome.tsx"

type ContextMenuEvent = Parameters<
  NonNullable<ContextMenu.Trigger.Props["onContextMenu"]>
>[0]

/** Window changes from one wheel burst closer together than this are one history entry. */
const GESTURE_MS = 400
const NO_MARKS: WaveMark[] = []
const NO_AUTO_PICKS: MonitorPickItem[] = []

export interface WaveStageHandle {
  /** `Esc`: cancels a box zoom, pick move or pan in progress. */
  cancelDrag: () => boolean
  /** The pick under the pointer (or whose menu is open), for the pick keys. */
  hoveredPick: () => string | null
}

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

type MenuTarget = RowMenuTarget | PickMenuTarget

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
  const filter = useWorkspace((state) => state.filter)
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
  // Channel details asked for in the row menu: opened in the store's modal
  // slot once the menu has closed.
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
  // The crosshair's spectrogram copies, refreshed once per frame. The last
  // copies go back in, so each label's storage is rewritten in place; only
  // this ref holds them, and the readout reads it when the pointer moves.
  const spectroCopies = useRef<(SpectroCopy | null)[]>([])
  spectroCopies.current = useMemo(
    () => (frame ? rememberSpectro(spectroCopies.current, frame.rows) : []),
    [frame]
  )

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

  // The density's row minimum (`--row-min`) and time-axis text size
  // (`--ui-font-micro`): the rows lay out again when the density changes.
  const rowMinPx = useRootPx("--row-min", ROW_MIN_PX)
  const microPx = useRootPx("--ui-font-micro", 10)
  const uiFontPx = useRootPx("--ui-font", 12)
  const axisCharPx = (AXIS_CHAR_PX * microPx) / 10
  /** One micro label's line (`leading-[1.3]`), for the plot's labels. */
  const labelPx = Math.ceil(microPx * 1.3)
  const dpr = window.devicePixelRatio || 1
  const count = frame?.rows.length ?? 0
  const layout = rowLayout(count, viewportPx, {
    minPx: rowMinPx,
    fixedPx: rowHeightPx,
  })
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
      const copy = spectroCopies.current[loc.index] ?? null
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
  // The label column is one Tab stop: the first selected row's label, else
  // the first row's; the arrow keys move the selection and focus with it.
  const tabRow = Math.max(
    0,
    frame?.rows.findIndex((row) => chosen.has(row.label)) ?? 0
  )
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

  // The time axis (docs/CHARTS.md 2.3): gridlines through the rows at its
  // major ticks, clocks and the zone under the plot, the date below them.
  const strip = frame
    ? timeStrip(frame.ticks, edges, plotWidth, {
        offsetSeconds,
        charPx: axisCharPx,
      })
    : null
  const gridXs = (strip?.lines ?? []).flatMap((line) =>
    line.major ? [line.x] : []
  )
  // The filter the plot is drawn with, at its top left; right of the
  // frequency axis when the row at the top is a spectrogram.
  const chipText = filterChipText(
    filter,
    t,
    manualMode || timeWindow.kind === "fixed"
  )
  const topRow = frame?.rows[range.first]
  const chipLeft =
    topRow?.mode === "spectrogram" && topRow.grid
      ? spectroAxisLayout(
          topRow.grid,
          rowPx,
          t("wave.axis_frequency"),
          axisCharPx,
          labelPx
        ).width + 2
      : 4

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
              setTimeout(
                () =>
                  actions.openModal({
                    kind: "channel_details",
                    ...detailsTarget,
                  }),
                0
              )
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
                className="relative w-(--label-col) shrink-0 border-r"
              >
                {frame?.rows.map((row, index) => {
                  const meta = rowMeta(row, t("status.counts"))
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
                    if (
                      (st === "anomaly" || st === "teleseismic") &&
                      statusEval.qcReason
                    ) {
                      return fill(t("wave.status_note"), {
                        status: t(`wave.status_${st}`),
                        note: t(`qc.reason_${statusEval.qcReason}`),
                      })
                    }
                    if (st === "incomplete_data") {
                      return statusEval.hasGaps
                        ? fill(t("wave.status_note"), {
                            status: t("wave.status_incomplete_data"),
                            note: t("wave.status_sub_gaps"),
                          })
                        : t("wave.status_incomplete_data")
                    }
                    if (
                      st === "low_sample_rate" &&
                      statusEval.lowSampleRateHz !== null
                    ) {
                      return fill(t("wave.status_note"), {
                        status: t("wave.status_low_sample_rate"),
                        note: `${rateText(statusEval.lowSampleRateHz)} Hz`,
                      })
                    }
                    return t(`wave.status_${st}`)
                  }
                  const indicatorTip =
                    statusEval.issues.length === 0
                      ? fill(t("wave.status_line"), {
                          status: t("wave.status_ready"),
                          detail: t("wave.status_desc_ready"),
                        })
                      : statusEval.issues.map(formatIssueTip).join("\n")
                  return (
                    <RowLabel
                      key={`${index}-${row.label}`}
                      nslc={row.label}
                      index={index}
                      rowPx={rowPx}
                      selected={chosen.has(row.label)}
                      tabStop={index === tabRow}
                      dragging={
                        rowDrag?.active === true && rowDrag.nslc === row.label
                      }
                      rowCount={storeRows.length}
                      errorTip={failed && read.error ? read.error : null}
                      failed={failed}
                      spinner={read?.spinner === true}
                      scale={meta.scale}
                      meta={meta.rate}
                      metaTip={meta.text}
                      scaleLine={scaleOwnLine(rowPx, uiFontPx, microPx)}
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
                      drawnSpectro={row.mode === "spectrogram"}
                      barLines={colourBarLines(rowPx, microPx)}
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
                {rowDrag?.active &&
                rowDrag.targetIndex !== rowDrag.fromIndex ? (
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
                {frame ? (
                  <PlotGrid
                    rows={frame.rows}
                    first={range.first}
                    last={range.last}
                    rowPx={rowPx}
                    xs={gridXs}
                    dpr={dpr}
                    plotWidth={plotWidth}
                  />
                ) : null}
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
                  {frame && frame.rows.length > 0 ? (
                    <span
                      data-filter-chip={filter.kind}
                      className={cn(
                        "pointer-events-none absolute top-0.5 max-w-[calc(100%-8px)] truncate rounded-[2px] border border-border bg-panel/85 px-1 text-micro leading-[1.3] whitespace-nowrap",
                        filter.kind === "none"
                          ? "text-muted-foreground"
                          : "text-foreground"
                      )}
                      style={{ left: chipLeft }}
                    >
                      {chipText}
                    </span>
                  ) : null}
                </div>
                {rowDrag?.active &&
                rowDrag.targetIndex !== rowDrag.fromIndex ? (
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
                {frame
                  ? frame.rows
                      .slice(range.first, range.last + 1)
                      .map((row, offset) => {
                        const index = range.first + offset
                        const top = index * rowPx
                        const station = stationOf(row.label)
                        // A live row whose data stopped says so (`⚠ 延遲 242 s`).
                        const stopped =
                          mode === "live" && row.mode !== "xy"
                            ? stoppedForS(row.latencyS)
                            : null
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
                            charPx={axisCharPx}
                            labelPx={labelPx}
                            dpr={dpr}
                            stopped={
                              stopped === null
                                ? null
                                : {
                                    seconds: stopped,
                                    text: fill(t("live.health.lag"), {
                                      s: String(stopped),
                                    }),
                                  }
                            }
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
                    className="pointer-events-none absolute z-[6] font-mono text-ui-sm leading-none font-semibold"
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
                    className="pointer-events-none absolute z-[6] rounded-[3px] border bg-popover px-1.5 py-0.5 font-mono text-ui-sm whitespace-nowrap text-foreground tabular-nums shadow-sm"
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
                    className="pointer-events-none absolute z-[6] flex flex-col rounded-[3px] border bg-popover px-1.5 py-0.5 font-mono text-ui-sm whitespace-nowrap text-muted-foreground"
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
                    className="pointer-events-none absolute z-[6] rounded-[3px] border bg-popover px-1.5 py-0.5 text-ui-sm whitespace-nowrap text-muted-foreground"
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
                <RowContextMenu
                  menu={menu}
                  t={t}
                  frame={frame}
                  rowCount={storeRows.length}
                  menuIndex={menuIndex}
                  menuKind={menuKind}
                  menuStation={menuStation}
                  manualMode={manualMode}
                  locked={locked}
                  channelSpectroDb={channelSpectroDb}
                  channelSpectroWindowS={channelSpectroWindowS}
                  edgesRef={edgesRef}
                  actions={actions}
                  engine={engine}
                  picks={picks}
                  onChannelDetails={() => {
                    pendingDetailsRef.current = {
                      nslc: menu.nslc,
                      t0: frame?.t0,
                      t1: frame?.t1,
                    }
                  }}
                  onChannelSettings={() => {
                    pendingDbPopoverRef.current = menu.nslc
                  }}
                />
              ) : null}
            </ContextMenu.Popup>
          </ContextMenu.Positioner>
        </ContextMenu.Portal>
      </ContextMenu.Root>
      <div data-time-axis className="flex shrink-0 border-t">
        <div className="w-(--label-col) shrink-0 border-r" />
        <div
          className="pointer-events-none relative h-[calc(2.6em+4px)] text-micro"
          style={{ width: plotWidth }}
        >
          {(strip?.lines ?? []).map((line) => (
            <div
              key={`${line.t}-${line.major ? "m" : "n"}`}
              className={cn(
                "absolute top-0 w-px",
                line.major
                  ? "h-[3px] bg-chart-axis"
                  : "h-[2px] bg-chart-axis/60"
              )}
              style={{ left: line.x }}
            />
          ))}
          {(strip?.clocks ?? []).map((label) => (
            <span
              key={`c-${label.x}-${label.text}`}
              data-ui="label"
              data-tick
              className="absolute top-[3px] font-mono leading-[1.3] whitespace-nowrap text-muted-foreground"
              style={{ left: label.left }}
            >
              {label.text}
            </span>
          ))}
          {strip ? (
            <span
              data-ui="label"
              data-time-zone
              className="absolute top-[3px] right-0 font-mono leading-[1.3] whitespace-nowrap text-muted-foreground"
            >
              {strip.zone}
            </span>
          ) : null}
          {(strip?.dates ?? []).map((label) => (
            <span
              key={`d-${label.x}-${label.text}`}
              data-ui="label"
              data-tick-date
              className="absolute top-[calc(1.3em+3px)] font-mono leading-[1.3] whitespace-nowrap text-muted-foreground"
              style={{ left: label.left }}
            >
              {label.text}
            </span>
          ))}
        </div>
      </div>
    </div>
  )
}
