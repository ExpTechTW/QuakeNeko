import {
  memo,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react"
import { Menu } from "@base-ui/react/menu"
import { ChevronLeftIcon, ChevronRightIcon } from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button, buttonVariants } from "@/components/ui/button.tsx"
import { Segmented, SegmentedItem } from "@/components/ui/segmented.tsx"
import { HELICORDER_ID, type RowKind, type Station } from "@/engine/client.ts"
import type { Frame } from "@/engine/frame.ts"
import { fill } from "@/i18n/index.ts"
import { useRootPx } from "@/lib/density.ts"
import { visibleInterval } from "@/lib/visibility.ts"
import { MENU_ITEM, MENU_LABEL, MENU_POPUP } from "@/shell/menu.ts"
import { useSection } from "@/state/config.ts"
import { filterChipText } from "@/state/filters.ts"
import { getKeybindingOverrides, matchesBinding } from "@/state/keybindings.ts"
import { useChannelPrefs } from "@/state/prefs.ts"
import {
  useActions,
  useEngine,
  useEngineNow,
  useHeliFrame,
  useLocale,
  usePaneKeys,
  useSessionSelector,
  useWorkspace,
  useWorkspaceStore,
} from "@/state/provider.tsx"
import {
  LINE_SECONDS,
  nslcKey,
  SPAN_HOURS,
  toNslc,
  windowEdges,
  windowSpan,
} from "@/state/workspace.ts"
import { cn } from "cn"
import { reportOperationFailure } from "@/state/operationError.tsx"
import { FilterControl } from "./FilterControl.tsx"
import { AXIS_CHAR_PX } from "./interact.ts"
import { VIEW_KINDS } from "./rows.ts"
import { labelWidthPx, resolveSpectroDb } from "./spectro.ts"
import { SpectroDbControl } from "./SpectroDbControl.tsx"
import { gridLines } from "./timeStrip.ts"
import { WaveCanvas } from "./WaveCanvas.tsx"
import { XyChrome, XyGrid } from "./XyChrome.tsx"
import {
  bandSegments,
  channelText,
  heliChannel,
  heliHeader,
  heliSpanSeconds,
  labelStep,
  lineCount,
  markAt,
  minuteAxis,
  nowOffset,
  pointerTime,
  scrollEnd,
  WAVE_ANCHOR,
  windowAt,
} from "./helicorder.ts"

const LABEL_PX = 10
/** A drag moves the wave window at most this often (about 25 Hz). */
const DRAG_MS = 40
/** How often a live wave window's band, and the live now line, move. */
const LIVE_BAND_MS = 500
/** How often the now line moves otherwise. */
const NOW_LINE_MS = 1000

/** True once every line is a confirmed gap, with no held or loading span. */
function confirmedGap(frame: Frame): boolean {
  return (
    frame.rows.length > 0 &&
    frame.rows.every(
      (row) =>
        row.coverage.length > 0 &&
        row.coverage.every(
          (span) => span.state === "empty" || span.state === "failed"
        )
    )
  )
}

/**
 * Re-renders every `ms` while `active` and the page is visible, for drawings
 * that follow the clock; showing the page again re-renders at once.
 */
function useTicker(active: boolean, ms: number): void {
  const [, setTick] = useState(0)
  useEffect(() => {
    if (!active) {
      return undefined
    }
    return visibleInterval(() => setTick((n) => n + 1), ms)
  }, [active, ms])
}

/**
 * 連續記錄圖 (docs/DESIGN.md, "Helicorder window"). Reads and writes
 * `workspace.heli`; a click or drag on the lines moves the wave pane's window,
 * which is drawn back here as an accent band.
 */
export const HelicorderStage = memo(function HelicorderStage({
  toolbarStart = null,
  toolbarEnd = null,
  standalone = false,
  viewportId = HELICORDER_ID,
}: {
  /** The window's name, drawn at the toolbar's left. */
  toolbarStart?: ReactNode
  /** Buttons for the chosen time, drawn at the toolbar's right. */
  toolbarEnd?: ReactNode
  /** True when mounted in the dedicated Helicorder window (no paired WavePane). */
  standalone?: boolean
  /** Unique engine viewport ID (supports multiple Helicorder windows simultaneously). */
  viewportId?: string
}) {
  const { t, locale } = useLocale()
  const engine = useEngine()
  const store = useWorkspaceStore()
  const actions = useActions()
  const now = useEngineNow()
  const { offsetSeconds } = useTimeZone()
  const heli = useWorkspace((state) => state.heli)
  // The engine's settings, the same in every window (docs/STATE.md,
  // "Settings sections").
  const display = useSection("display")
  const { channelSpectroDb, channelSpectroWindowS } = useChannelPrefs()
  const rows = useWorkspace((state) => state.rows)
  const selection = useWorkspace((state) => state.selection)
  const waveWindow = useWorkspace((state) => state.window)
  const stations = useSessionSelector((state) => state.stations)
  const event = useSessionSelector((state) => state.event)
  const { frame, arrivedAt } = useHeliFrame()
  const [width, setWidth] = useState({ device: 0, css: 0 })
  const [plotHeight, setPlotHeight] = useState(0)
  const microPx = useRootPx("--ui-font-micro", 10)
  const axisCharPx = (AXIS_CHAR_PX * microPx) / 10
  const plotRef = useRef<HTMLDivElement>(null)
  const nowRef = useRef<HTMLDivElement>(null)
  const dragRef = useRef<{
    pointer: number
    last: number
    pending: number | null
    timer: number
  } | null>(null)
  const channelKey = heliChannel(heli, selection, rows)
  const lineMinutes = heli.line_s / 60
  const isXy = heli.kind === "spectra" || heli.kind === "particle_motion"
  const isSpectro = heli.kind === "spectrogram"
  const effectiveSpectroDb =
    (channelKey ? channelSpectroDb[channelKey] : undefined) ??
    display.spectro_db
  const effectiveSpectroWindowS =
    (channelKey ? channelSpectroWindowS[channelKey] : undefined) ??
    display.spectro_window_s
  const spectroPaintKey = isSpectro
    ? `${display.spectro_palette}|${effectiveSpectroDb.mode}|${effectiveSpectroDb.min}|${effectiveSpectroDb.max}`
    : heli.kind

  // While following, remember the followed row so turning follow off keeps it.
  const followed = !standalone && heli.follow ? selection[0] : undefined
  useEffect(() => {
    if (followed !== undefined && followed !== heli.nslc) {
      actions.setHeli({ nslc: followed })
    }
  }, [actions, followed, heli.nslc])

  useEffect(() => {
    const nslc = channelKey ? toNslc(channelKey) : null
    if (!nslc || width.device <= 0 || width.css <= 0) {
      return undefined
    }
    const id = window.setTimeout(() => {
      void engine
        .setHelicorder({
          id: viewportId,
          nslc,
          line_s: heli.line_s,
          lines: lineCount(heli.span_h, lineMinutes),
          end: heli.end,
          px_width: width.device,
          display: {
            utc_offset_secs: offsetSeconds,
            filter: heli.filter,
            axis_px_width: width.css,
          },
          kind: heli.kind,
          spectro_window_s:
            heli.kind === "spectrogram" ? effectiveSpectroWindowS : undefined,
        })
        .catch((error: unknown) =>
          reportOperationFailure("helicorder", error)
        )
    }, 80)
    return () => window.clearTimeout(id)
  }, [
    channelKey,
    effectiveSpectroWindowS,
    engine,
    heli.end,
    heli.filter,
    heli.kind,
    heli.line_s,
    heli.span_h,
    lineMinutes,
    offsetSeconds,
    viewportId,
    width.css,
    width.device,
  ])

  useEffect(() => {
    return () => {
      void engine.removeViewport(viewportId).catch(() => undefined)
    }
  }, [engine, viewportId])

  useEffect(() => {
    const node = plotRef.current
    if (!node) {
      return undefined
    }
    const update = () => setPlotHeight(node.clientHeight)
    update()
    const observer = new ResizeObserver(update)
    observer.observe(node)
    return () => observer.disconnect()
  }, [channelKey])

  useEffect(() => {
    return () => {
      const drag = dragRef.current
      if (drag) {
        window.clearTimeout(drag.timer)
      }
    }
  }, [])

  function scroll(direction: -1 | 1) {
    const state = store.getState().heli
    actions.setHeli({
      end: scrollEnd(
        state.end,
        now(),
        heliSpanSeconds(state.span_h, state.line_s),
        direction
      ),
    })
  }

  usePaneKeys("top", (key) => {
    const overrides = getKeybindingOverrides()
    if (matchesBinding("heli.scroll_left", key, overrides)) {
      scroll(-1)
      return true
    }
    if (matchesBinding("heli.scroll_right", key, overrides)) {
      scroll(1)
      return true
    }
    if (matchesBinding("heli.now", key, overrides)) {
      actions.setHeli({ end: null })
      return true
    }
    return false
  })

  const layout = frame?.helicorder
  const rowCount = frame?.rows.length ?? 0
  const lines = layout?.lines ?? []
  const lineS = layout?.lineS ?? 0
  const showNow =
    layout !== undefined &&
    layout.nowLine !== null &&
    layout.nowOffsetS !== null &&
    layout.lineS > 0 &&
    layout.nowLine >= 0 &&
    layout.nowLine < rowCount
  const nowOrigin = showNow && layout ? layout.nowOffsetS : null
  const liveClock = waveWindow.kind === "live" && rowCount > 0
  // The band is drawn in the main window, or for a picked (fixed) window.
  const showBand = !standalone || waveWindow.kind === "fixed"
  // A live window moves the now line twice a second (it used to ride on the
  // band's re-render), otherwise once a second; nothing moves while hidden.
  const nowLineMs = liveClock ? LIVE_BAND_MS : NOW_LINE_MS

  useEffect(() => {
    const node = nowRef.current
    if (!node || !layout || nowOrigin === null || !(layout.lineS > 0)) {
      return undefined
    }
    const lineLength = layout.lineS
    const update = () => {
      const elapsed =
        arrivedAt === 0 ? 0 : (performance.now() - arrivedAt) / 1000
      const offset = nowOffset(nowOrigin, elapsed, lineLength)
      node.style.left = `${(offset / lineLength) * 100}%`
    }
    update()
    return visibleInterval(update, nowLineMs)
  }, [arrivedAt, layout, nowOrigin, nowLineMs])

  // Only a band that follows the live clock needs the stage re-rendered.
  useTicker(liveClock && showBand && !isXy, LIVE_BAND_MS)

  /** Time under the pointer, from the frame's lines. */
  function timeAt(clientX: number, clientY: number): number | null {
    const node = plotRef.current
    const rect = node?.getBoundingClientRect()
    if (!rect || rect.width <= 0 || rect.height <= 0) {
      return null
    }
    return pointerTime(
      lines,
      lineS,
      (clientX - rect.left) / rect.width,
      (clientY - rect.top) / rect.height
    )
  }

  /** Moves the wave window so `time` sits at 25%, keeping its span. No history. */
  function follow(time: number) {
    const span = windowSpan(store.getState().window)
    const next = windowAt(time, span, now(), WAVE_ANCHOR)
    if (next) {
      actions.setWindow(next)
    }
  }

  function dragTo(time: number) {
    const drag = dragRef.current
    if (!drag) {
      return
    }
    const at = performance.now()
    if (at - drag.last >= DRAG_MS) {
      drag.last = at
      drag.pending = null
      follow(time)
      return
    }
    drag.pending = time
    if (drag.timer === 0) {
      drag.timer = window.setTimeout(
        () => {
          const current = dragRef.current
          if (!current) {
            return
          }
          current.timer = 0
          if (current.pending !== null) {
            current.last = performance.now()
            follow(current.pending)
            current.pending = null
          }
        },
        DRAG_MS - (at - drag.last)
      )
    }
  }

  function endDrag(pointer: number) {
    const drag = dragRef.current
    if (!drag || drag.pointer !== pointer) {
      return
    }
    window.clearTimeout(drag.timer)
    if (drag.pending !== null) {
      follow(drag.pending)
    }
    dragRef.current = null
    const node = plotRef.current
    if (node?.hasPointerCapture(pointer)) {
      node.releasePointerCapture(pointer)
    }
  }

  const clock = now()
  const edges = windowEdges(waveWindow, clock)
  const band = showBand ? bandSegments(lines, lineS, edges.t0, edges.t1) : []
  const ticks = [
    { kind: "reference", mark: markAt(lines, lineS, event?.reference?.time) },
    { kind: "origin", mark: markAt(lines, lineS, event?.origin?.time) },
  ].flatMap((item) => (item.mark ? [{ kind: item.kind, ...item.mark }] : []))
  const elapsed = arrivedAt === 0 ? 0 : (performance.now() - arrivedAt) / 1000
  const offset =
    showNow && layout && nowOrigin !== null
      ? nowOffset(nowOrigin, elapsed, layout.lineS)
      : null
  const step = labelStep(rowCount > 0 ? plotHeight / rowCount : 0)
  const rowPct = rowCount > 0 ? 100 / rowCount : 0
  // The minute axis (docs/CHARTS.md 2.3): gridlines down the lines at its
  // major ticks, labels through the collision filter, its title at the end.
  const minutesTitle = t("heli.axis_minutes")
  const axis = minuteAxis(frame?.ticks ?? [], lineS, width.css, {
    charPx: axisCharPx,
    reservePx: labelWidthPx(minutesTitle, axisCharPx),
  })
  const grid =
    !isXy && !isSpectro
      ? gridLines(axis.lines, window.devicePixelRatio || 1)
      : []
  const spectroGrid = isSpectro ? frame?.rows[0]?.grid : undefined
  const spectroRange = spectroGrid
    ? resolveSpectroDb(spectroGrid.dbMin, spectroGrid.dbMax, effectiveSpectroDb)
    : null
  const header = heliHeader(t, {
    kind: heli.kind,
    half: layout && layout.half > 0 ? layout.half : null,
    db: spectroRange
      ? { min: spectroRange.dbMin, max: spectroRange.dbMax }
      : null,
    lineS: lineS > 0 ? lineS : heli.line_s,
    offsetSeconds,
    filter: filterChipText(heli.filter, t, heli.end !== null),
  })
  const rowNslcs = useMemo(() => rows.map((row) => row.nslc), [rows])
  const pickChannel = useCallback(
    (nslc: string) => actions.setHeli({ nslc, follow: false }),
    [actions]
  )

  return (
    <div
      data-heli
      data-arrived={arrivedAt}
      data-channel={channelKey ?? ""}
      className="flex h-full min-h-0 flex-col"
    >
      <div className="flex h-(--toolbar-h) shrink-0 items-center gap-1 border-b bg-panel px-2">
        {toolbarStart}
        <ChannelSelect
          channel={channelKey}
          stations={stations}
          rows={rowNslcs}
          onPick={pickChannel}
        />
        {!standalone ? (
          <label
            data-ui="control"
            title={t("heli.follow_tip")}
            className="flex h-(--control-h) shrink-0 items-center gap-1 px-1 whitespace-nowrap text-muted-foreground"
          >
            <input
              type="checkbox"
              data-heli-follow
              className="size-3 accent-[var(--accent)]"
              checked={heli.follow}
              onChange={(change) =>
                actions.setHeli({ follow: change.target.checked })
              }
            />
            {t("heli.follow")}
          </label>
        ) : null}
        <ChoiceMenu
          data="line"
          label={t("heli.line_length")}
          value={heli.line_s}
          choices={LINE_SECONDS}
          text={(seconds) =>
            fill(t("heli.minutes"), { n: String(seconds / 60) })
          }
          onChoose={(seconds) => actions.setHeli({ line_s: seconds })}
        />
        <ChoiceMenu
          data="span"
          label={t("heli.span")}
          value={heli.span_h}
          choices={SPAN_HOURS}
          text={(hours) => fill(t("heli.hours"), { n: String(hours) })}
          onChoose={(hours) => actions.setHeli({ span_h: hours })}
        />
        <Button
          data-ui="control"
          data-heli-scroll="back"
          size="icon-xs"
          variant="ghost"
          aria-label={t("heli.back")}
          title={t("heli.back")}
          onClick={() => scroll(-1)}
        >
          <ChevronLeftIcon />
        </Button>
        <span title={heli.end === null ? t("heli.at_now") : t("heli.forward")}>
          <Button
            data-ui="control"
            data-heli-scroll="forward"
            size="icon-xs"
            variant="ghost"
            aria-label={t("heli.forward")}
            disabled={heli.end === null}
            onClick={() => scroll(1)}
          >
            <ChevronRightIcon />
          </Button>
        </span>
        {heli.end !== null ? (
          <Button
            data-ui="control"
            data-heli-now
            size="xs"
            variant="ghost"
            title={t("heli.now_tip")}
            onClick={() => actions.setHeli({ end: null })}
          >
            {t("heli.now")}
          </Button>
        ) : null}
        <FilterControl
          scope="heli"
          filter={heli.filter}
          allowZeroPhase={heli.end !== null}
          onFilter={(filter) => actions.setHeli({ filter })}
        />
        <span aria-hidden className="mx-0.5 h-4 w-px shrink-0 bg-border" />
        <Segmented<RowKind>
          aria-label={t("wave.view")}
          data-heli-kinds
          value={heli.kind}
          className="flex shrink-0 items-center rounded-[3px] border p-px"
        >
          {VIEW_KINDS.map((item) => (
            <SegmentedItem
              key={item.kind}
              value={item.kind}
              variant="ghost"
              data-ui="control"
              data-heli-kind={item.kind}
              className={(pressed) =>
                cn(
                  "h-[calc(var(--control-h)-2px)] w-[calc(var(--control-h)+2px)] px-0 font-mono",
                  pressed && "bg-accent/15 text-accent"
                )
              }
              aria-label={t(item.label)}
              title={t(item.label)}
              onClick={() => actions.setHeli({ kind: item.kind })}
            >
              {item.letter}
            </SegmentedItem>
          ))}
        </Segmented>
        {isSpectro ? <SpectroDbControl /> : null}
        <div className="min-w-0 flex-1" />
        {toolbarEnd}
      </div>
      {channelKey !== null && !isXy ? (
        <div
          data-heli-header
          className="flex h-[1.7em] shrink-0 items-center border-b px-2 text-micro whitespace-nowrap text-muted-foreground"
        >
          <span data-ui="label" className="min-w-0 truncate">
            {header.join(" · ")}
          </span>
        </div>
      ) : null}
      {channelKey === null ? (
        <div className="flex min-h-0 flex-1 items-center justify-center">
          <p data-heli-empty className="text-muted-foreground">
            {t("heli.waiting")}
          </p>
        </div>
      ) : (
        <div className="flex min-h-0 flex-1">
          {!isXy ? (
            <div className="relative w-(--label-col) shrink-0 border-r">
              {frame && plotHeight > 0
                ? frame.rows.map((row, index) => {
                    if (index % step !== 0) {
                      return null
                    }
                    const centre = ((index + 0.5) / rowCount) * plotHeight
                    const top = Math.max(
                      0,
                      Math.min(plotHeight - LABEL_PX, centre - LABEL_PX / 2)
                    )
                    return (
                      <span
                        key={`${index}-${row.label}`}
                        data-ui="label"
                        className="absolute left-0 max-w-full truncate px-0.5 font-mono text-micro leading-[10px] text-muted-foreground tabular-nums"
                        style={{ top }}
                      >
                        {row.label}
                      </span>
                    )
                  })
                : null}
            </div>
          ) : null}
          <div className="flex min-w-0 flex-1 flex-col">
            <div
              ref={plotRef}
              data-plot
              className={cn(
                "relative min-h-0 flex-1 touch-none",
                isXy ? "cursor-default" : "cursor-crosshair"
              )}
              onPointerDown={(down) => {
                if (isXy || down.button !== 0) {
                  return
                }
                const time = timeAt(down.clientX, down.clientY)
                if (time === null) {
                  return
                }
                down.preventDefault()
                if (standalone) {
                  const t0 = time - 60
                  const t1 = time + 240
                  actions.setWindow({ kind: "fixed", t0, t1 })
                  return
                }
                down.currentTarget.setPointerCapture(down.pointerId)
                dragRef.current = {
                  pointer: down.pointerId,
                  last: performance.now(),
                  pending: null,
                  timer: 0,
                }
                actions.goTo(time, now(), WAVE_ANCHOR)
              }}
              onDoubleClick={(click) => {
                if (isXy || !standalone) {
                  return
                }
                const time = timeAt(click.clientX, click.clientY)
                if (time === null) {
                  return
                }
                const t0 = time - 60
                const t1 = time + 240
                actions.setWindow({ kind: "fixed", t0, t1 })
                void engine
                  .openManualWindow({ tab: "history", t0, t1 })
                  .catch((error: unknown) =>
                    reportOperationFailure("open_window", error)
                  )
              }}
              onPointerMove={(move) => {
                if (isXy) {
                  return
                }
                const time = timeAt(move.clientX, move.clientY)
                if (time === null) {
                  return
                }
                actions.setCursor({ t: time, nslc: channelKey })
                if (dragRef.current?.pointer === move.pointerId) {
                  dragTo(time)
                }
              }}
              onPointerUp={(up) => endDrag(up.pointerId)}
              onPointerCancel={(cancel) => endDrag(cancel.pointerId)}
              onPointerLeave={() => {
                if (!dragRef.current) {
                  actions.setCursor(null)
                }
              }}
            >
              <div
                data-heli-grid
                aria-hidden
                className="pointer-events-none absolute inset-0"
              >
                {grid.map((line) => (
                  <div
                    key={line.t}
                    className="absolute inset-y-0 w-px bg-chart-grid"
                    style={{ left: line.left }}
                  />
                ))}
              </div>
              {isXy && frame?.rows[0] ? (
                <XyGrid
                  row={frame.rows[0]}
                  rowTop={0}
                  rowH={plotHeight}
                  plotWidth={width.css}
                  dpr={window.devicePixelRatio || 1}
                />
              ) : null}
              <WaveCanvas
                mode="helicorder"
                frame={frame}
                paintKey={spectroPaintKey}
                spectroPalette={display.spectro_palette}
                spectroDb={effectiveSpectroDb}
                onDrawn={(drawn) => {
                  void engine.frameDrawn(drawn).catch(() => undefined)
                }}
                onWidth={(device, css) => {
                  setWidth((current) =>
                    current.device === device && current.css === css
                      ? current
                      : { device, css }
                  )
                }}
              />
              {isXy && frame?.rows[0] ? (
                <XyChrome
                  row={frame.rows[0]}
                  index={0}
                  rowTop={0}
                  rowH={plotHeight}
                  plotWidth={width.css}
                  locale={locale}
                />
              ) : null}
              {!isXy
                ? band.map((segment) => (
                    <div
                      key={segment.line}
                      data-heli-band={segment.line}
                      aria-hidden
                      className="pointer-events-none absolute z-10 min-w-[2px] border-x border-accent/70 bg-accent/20"
                      style={{
                        left: `${segment.x0 * 100}%`,
                        width: `${(segment.x1 - segment.x0) * 100}%`,
                        top: `${segment.line * rowPct}%`,
                        height: `${rowPct}%`,
                      }}
                    />
                  ))
                : null}
              {!isXy
                ? ticks.map((tick) => (
                    <div
                      key={tick.kind}
                      data-heli-tick={tick.kind}
                      aria-hidden
                      className={cn(
                        "pointer-events-none absolute z-10 w-[3px] -translate-x-1/2",
                        tick.kind === "origin"
                          ? "bg-accent"
                          : "border border-accent bg-transparent"
                      )}
                      style={{
                        left: `${tick.x * 100}%`,
                        top: `${tick.line * rowPct}%`,
                        height: `${rowPct}%`,
                        minHeight: 6,
                      }}
                    />
                  ))
                : null}
              {!isXy && frame && confirmedGap(frame) ? (
                <div className="pointer-events-none absolute inset-0 z-20 flex items-center justify-center p-6">
                  <p
                    data-ui="label"
                    data-heli-nodata
                    className="max-w-sm rounded-[3px] bg-background/85 px-3 py-2 text-center text-muted-foreground"
                  >
                    {fill(t("heli.no_data"), {
                      channel: channelText(channelKey),
                    })}
                  </p>
                </div>
              ) : null}
              {!isXy &&
              offset !== null &&
              layout &&
              showNow &&
              layout.nowLine !== null ? (
                <div
                  ref={nowRef}
                  data-now
                  className="pointer-events-none absolute z-10 w-px bg-foreground"
                  style={{
                    left: `${(offset / layout.lineS) * 100}%`,
                    top: `${layout.nowLine * rowPct}%`,
                    height: `${rowPct}%`,
                  }}
                />
              ) : null}
            </div>
            {!isXy ? (
              <div
                data-heli-axis
                className="pointer-events-none relative h-[calc(1.3em+5px)] shrink-0 text-micro"
              >
                {axis.lines.map((line) => (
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
                {axis.labels.map((label) => (
                  <span
                    key={`${label.x}-${label.text}`}
                    data-ui="label"
                    data-tick
                    className="absolute top-[3px] font-mono leading-[1.3] whitespace-nowrap text-muted-foreground"
                    style={{ left: label.left }}
                  >
                    {label.text}
                  </span>
                ))}
                {layout && layout.lineS > 0 ? (
                  <span
                    data-ui="label"
                    data-heli-axis-title
                    className="absolute top-[3px] right-0 leading-[1.3] whitespace-nowrap text-muted-foreground"
                  >
                    {minutesTitle}
                  </span>
                ) : null}
              </div>
            ) : null}
          </div>
        </div>
      )}
    </div>
  )
})

const TRIGGER = cn(
  buttonVariants({ variant: "ghost", size: "xs" }),
  "font-mono tabular-nums data-popup-open:bg-raised"
)

const ChannelSelect = memo(function ChannelSelect({
  channel,
  stations,
  rows,
  onPick,
}: {
  channel: string | null
  stations: Station[]
  rows: string[]
  onPick: (nslc: string) => void
}) {
  const { t } = useLocale()
  const groups = useMemo(
    () =>
      stations.length > 0
        ? stations.map((station) => ({
            id: `${station.id.net}.${station.id.sta}`,
            name: station.name,
            channels: station.channels.map((item) =>
              nslcKey({
                net: station.id.net,
                sta: station.id.sta,
                loc: item.loc,
                cha: item.cha,
              })
            ),
          }))
        : [{ id: "", name: "", channels: rows }],
    [rows, stations]
  )
  return (
    <Menu.Root>
      <Menu.Trigger
        data-ui="control"
        data-heli-channel
        aria-label={t("heli.channel")}
        title={t("heli.channel")}
        className={cn(TRIGGER, "max-w-44 border-border")}
      >
        <span className="truncate">
          {channel ? channelText(channel) : t("heli.channel_none")}
        </span>
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner align="start" sideOffset={2} className="z-50">
          <Menu.Popup className={cn(MENU_POPUP, "max-h-80 overflow-y-auto")}>
            {groups.map((group) => (
              <Menu.Group key={group.id || "rows"}>
                {group.id ? (
                  <Menu.GroupLabel
                    className={cn(MENU_LABEL, "max-w-64 truncate")}
                  >
                    <span className="font-mono">{group.id}</span>
                    {group.name && group.name !== group.id.split(".")[1]
                      ? ` ${group.name}`
                      : ""}
                  </Menu.GroupLabel>
                ) : null}
                {group.channels.map((nslc) => (
                  <Menu.Item
                    key={nslc}
                    data-heli-channel-item={nslc}
                    className={MENU_ITEM}
                    onClick={() => onPick(nslc)}
                  >
                    <span className="w-3 text-center">
                      {nslc === channel ? "✓" : ""}
                    </span>
                    <span className="font-mono">{channelText(nslc)}</span>
                  </Menu.Item>
                ))}
              </Menu.Group>
            ))}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  )
})

function ChoiceMenu({
  data,
  label,
  value,
  choices,
  text,
  onChoose,
}: {
  data: string
  label: string
  value: number
  choices: number[]
  text: (value: number) => string
  onChoose: (value: number) => void
}) {
  return (
    <Menu.Root>
      <Menu.Trigger
        data-ui="control"
        data-heli-choice={data}
        aria-label={`${label}: ${text(value)}`}
        title={label}
        className={TRIGGER}
      >
        {text(value)}
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner align="start" sideOffset={2} className="z-50">
          <Menu.Popup className={MENU_POPUP}>
            <div className={MENU_LABEL}>{label}</div>
            {choices.map((choice) => (
              <Menu.Item
                key={choice}
                data-heli-choice-item={choice}
                className={MENU_ITEM}
                onClick={() => onChoose(choice)}
              >
                <span className="w-3 text-center">
                  {choice === value ? "✓" : ""}
                </span>
                <span className="font-mono tabular-nums">{text(choice)}</span>
              </Menu.Item>
            ))}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  )
}
