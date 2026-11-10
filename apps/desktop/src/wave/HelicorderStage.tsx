import { useEffect, useRef, useState, type ReactNode } from "react"
import { Menu } from "@base-ui/react/menu"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { buttonVariants } from "@/components/ui/button.tsx"
import {
  HELICORDER_ID,
  type EngineClient,
  type Nslc,
  type Station,
} from "@/engine/client.ts"
import type { Frame } from "@/engine/frame.ts"
import { fill, translate, type Locale } from "@/i18n/index.ts"
import { cn } from "cn"
import { GlPlot } from "./draw.ts"
import {
  labelStep,
  lineCount,
  lineTime,
  nowOffset,
} from "./helicorder.ts"
import { formatClock, rowLabel } from "./interact.ts"

const LINE_MINUTES = [5, 10, 15, 30, 60]
const SPAN_HOURS = [6, 12, 24]
const LABEL_PX = 10

function channelName(nslc: Nslc): string {
  return rowLabel(`${nslc.net}.${nslc.sta}.${nslc.loc}.${nslc.cha}`)
}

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

function HelicorderCanvas({
  frame,
  onDrawn,
  onWidth,
}: {
  frame: Frame | null
  onDrawn: (frame: Frame) => void
  onWidth: (devicePx: number, cssPx: number) => void
}) {
  const canvasRef = useRef<HTMLCanvasElement>(null)
  const plotRef = useRef<GlPlot | null>(null)
  const frameRef = useRef(frame)
  const onDrawnRef = useRef(onDrawn)
  const onWidthRef = useRef(onWidth)
  const reportedRef = useRef<Frame | null>(null)
  const syncedRef = useRef<Frame | null>(null)
  const paintRef = useRef<() => void>(() => {})
  frameRef.current = frame
  onDrawnRef.current = onDrawn
  onWidthRef.current = onWidth

  useEffect(() => {
    const canvas = canvasRef.current
    if (!canvas) {
      return undefined
    }
    const ensure = (): GlPlot | null => {
      const existing = plotRef.current
      if (existing) {
        return existing
      }
      if (canvas.clientWidth < 1 || canvas.clientHeight < 1) {
        return null
      }
      try {
        const plot = new GlPlot(canvas)
        plotRef.current = plot
        return plot
      } catch {
        return null
      }
    }
    const paint = () => {
      const drawing = ensure()
      const css = canvas.clientWidth
      const device = drawing
        ? drawing.resize()
        : Math.round(css * (window.devicePixelRatio || 1))
      if (device > 0 && css > 0) {
        onWidthRef.current(device, css)
      }
      const current = frameRef.current
      if (!current?.helicorder || !drawing) {
        return
      }
      if (syncedRef.current !== current) {
        drawing.sync(current)
        syncedRef.current = current
      }
      if (
        drawing.drawHelicorder(current, performance.now()) &&
        reportedRef.current !== current
      ) {
        reportedRef.current = current
        onDrawnRef.current(current)
      }
    }
    paintRef.current = paint
    const observer = new ResizeObserver(() => {
      paint()
    })
    observer.observe(canvas)
    paint()
    let raf = 0
    const loop = () => {
      paint()
      raf = requestAnimationFrame(loop)
    }
    raf = requestAnimationFrame(loop)
    return () => {
      cancelAnimationFrame(raf)
      observer.disconnect()
      paintRef.current = () => {}
      plotRef.current?.dispose()
      plotRef.current = null
      syncedRef.current = null
    }
  }, [])

  useEffect(() => {
    paintRef.current()
  }, [frame])

  return (
    <canvas ref={canvasRef} className="absolute inset-0 block h-full w-full" />
  )
}

export function HelicorderStage({
  engine,
  frame,
  arrivedAt,
  locale,
  stations,
  channel,
  onPick,
  onOpenWaves,
  jobBar = null,
}: {
  engine: EngineClient
  frame: Frame | null
  arrivedAt: number
  locale: Locale
  stations: Station[]
  channel: Nslc | null
  onPick: (nslc: Nslc) => void
  onOpenWaves: (t: number) => void
  jobBar?: ReactNode
}) {
  const t = (key: string) => translate(locale, key)
  const { offsetSeconds } = useTimeZone()
  const [lineMinutes, setLineMinutes] = useState(15)
  const [spanHours, setSpanHours] = useState(12)
  const [width, setWidth] = useState({ device: 0, css: 0 })
  const [plotHeight, setPlotHeight] = useState(0)
  const [hover, setHover] = useState<{
    x: number
    y: number
    time: number
  } | null>(null)
  const plotRef = useRef<HTMLDivElement>(null)
  const nowRef = useRef<HTMLDivElement>(null)

  useEffect(() => {
    if (!channel || width.device <= 0 || width.css <= 0) {
      return undefined
    }
    const nslc = channel
    const id = window.setTimeout(() => {
      void engine.setHelicorder({
        id: HELICORDER_ID,
        nslc,
        line_s: lineMinutes * 60,
        lines: lineCount(spanHours, lineMinutes),
        end: null,
        px_width: width.device,
        display: {
          utc_offset_secs: offsetSeconds,
          axis_px_width: width.css,
        },
      })
    }, 80)
    return () => window.clearTimeout(id)
  }, [channel, engine, lineMinutes, offsetSeconds, spanHours, width.css, width.device])

  useEffect(() => {
    return () => {
      void engine.removeViewport(HELICORDER_ID)
    }
  }, [engine])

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
  }, [channel])

  const heli = frame?.helicorder
  const rowCount = frame?.rows.length ?? 0
  const showNow =
    heli !== undefined &&
    heli.nowLine !== null &&
    heli.nowOffsetS !== null &&
    heli.lineS > 0 &&
    heli.nowLine >= 0 &&
    heli.nowLine < rowCount
  const nowOrigin = showNow && heli ? heli.nowOffsetS : null

  useEffect(() => {
    const node = nowRef.current
    if (!node || !heli || nowOrigin === null || !(heli.lineS > 0)) {
      return undefined
    }
    const lineS = heli.lineS
    let raf = 0
    const tick = () => {
      const elapsed = arrivedAt === 0 ? 0 : (performance.now() - arrivedAt) / 1000
      const offset = nowOffset(nowOrigin, elapsed, lineS)
      node.style.left = `${(offset / lineS) * 100}%`
      raf = requestAnimationFrame(tick)
    }
    raf = requestAnimationFrame(tick)
    return () => cancelAnimationFrame(raf)
  }, [arrivedAt, heli, nowOrigin])

  if (!channel) {
    return (
      <div data-heli className="flex h-full min-h-0 flex-col">
        {jobBar}
        <div className="flex min-h-0 flex-1 items-center justify-center">
          <p className="text-sm text-muted-foreground">{t("heli.waiting")}</p>
        </div>
      </div>
    )
  }

  const elapsed = arrivedAt === 0 ? 0 : (performance.now() - arrivedAt) / 1000
  const offset =
    showNow && heli && nowOrigin !== null
      ? nowOffset(nowOrigin, elapsed, heli.lineS)
      : null
  const step = labelStep(rowCount > 0 ? plotHeight / rowCount : 0)

  function atPointer(event: {
    clientX: number
    clientY: number
    currentTarget: HTMLDivElement
  }): { x: number; y: number; time: number } | null {
    const layout = frame?.helicorder
    const count = frame?.rows.length ?? 0
    const rect = event.currentTarget.getBoundingClientRect()
    if (!layout || count === 0 || rect.width <= 0 || rect.height <= 0) {
      return null
    }
    const fraction = (event.clientX - rect.left) / rect.width
    const row = Math.min(
      count - 1,
      Math.max(0, Math.floor(((event.clientY - rect.top) / rect.height) * count))
    )
    const start = layout.lines[row]
    if (start === undefined || !(layout.lineS > 0)) {
      return null
    }
    return {
      x: event.clientX - rect.left,
      y: event.clientY - rect.top,
      time: lineTime(start, fraction, layout.lineS),
    }
  }

  return (
    <div
      data-heli
      data-arrived={arrivedAt}
      className="flex h-full min-h-0 flex-col"
    >
      <div className="flex h-[30px] shrink-0 items-center gap-2 border-b bg-panel px-2">
        <span data-ui="label" className="text-xs text-muted-foreground">
          {t("heli.channel")}
        </span>
        <Menu.Root>
          <Menu.Trigger
            data-ui="control"
            data-heli-channel
            className={buttonVariants({ variant: "outline", size: "xs" })}
          >
            {channelName(channel)}
          </Menu.Trigger>
          <Menu.Portal>
            <Menu.Positioner>
              <Menu.Popup className="z-50 max-h-72 min-w-40 overflow-y-auto rounded-lg border bg-popover p-1 text-popover-foreground shadow-md">
                {stations.map((station) => {
                  const id = `${station.id.net}.${station.id.sta}`
                  return (
                    <Menu.Group key={id}>
                      <Menu.GroupLabel className="max-w-64 truncate px-2 pt-1 text-[10px] text-muted-foreground">
                        {id}
                        {station.name ? ` ${station.name}` : ""}
                      </Menu.GroupLabel>
                      {station.channels.map((item) => {
                        const nslc: Nslc = {
                          net: station.id.net,
                          sta: station.id.sta,
                          loc: item.loc,
                          cha: item.cha,
                        }
                        return (
                          <Menu.Item
                            key={`${id}.${item.loc}.${item.cha}`}
                            className="cursor-default rounded-md px-2 py-1 text-xs outline-none data-highlighted:bg-muted"
                            onClick={() => onPick(nslc)}
                          >
                            {channelName(nslc)}
                          </Menu.Item>
                        )
                      })}
                    </Menu.Group>
                  )
                })}
              </Menu.Popup>
            </Menu.Positioner>
          </Menu.Portal>
        </Menu.Root>
        <span data-ui="label" className="text-xs text-muted-foreground">
          {t("heli.line_length")}
        </span>
        <Menu.Root>
          <Menu.Trigger
            data-ui="control"
            className={buttonVariants({ variant: "outline", size: "xs" })}
          >
            {fill(t("heli.minutes"), { n: String(lineMinutes) })}
          </Menu.Trigger>
          <Menu.Portal>
            <Menu.Positioner>
              <Menu.Popup className="z-50 min-w-28 rounded-lg border bg-popover p-1 text-popover-foreground shadow-md">
                {LINE_MINUTES.map((minutes) => (
                  <Menu.Item
                    key={minutes}
                    className="cursor-default rounded-md px-2 py-1 text-xs outline-none data-highlighted:bg-muted"
                    onClick={() => setLineMinutes(minutes)}
                  >
                    {fill(t("heli.minutes"), { n: String(minutes) })}
                  </Menu.Item>
                ))}
              </Menu.Popup>
            </Menu.Positioner>
          </Menu.Portal>
        </Menu.Root>
        <span data-ui="label" className="text-xs text-muted-foreground">
          {t("heli.span")}
        </span>
        <Menu.Root>
          <Menu.Trigger
            data-ui="control"
            className={buttonVariants({ variant: "outline", size: "xs" })}
          >
            {fill(t("heli.hours"), { n: String(spanHours) })}
          </Menu.Trigger>
          <Menu.Portal>
            <Menu.Positioner>
              <Menu.Popup className="z-50 min-w-24 rounded-lg border bg-popover p-1 text-popover-foreground shadow-md">
                {SPAN_HOURS.map((hours) => (
                  <Menu.Item
                    key={hours}
                    className="cursor-default rounded-md px-2 py-1 text-xs outline-none data-highlighted:bg-muted"
                    onClick={() => setSpanHours(hours)}
                  >
                    {fill(t("heli.hours"), { n: String(hours) })}
                  </Menu.Item>
                ))}
              </Menu.Popup>
            </Menu.Positioner>
          </Menu.Portal>
        </Menu.Root>
      </div>
      {jobBar}
      <div className="flex min-h-0 flex-1">
        <div className="relative w-[72px] shrink-0 border-r">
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
                    className="absolute left-0 max-w-full truncate px-1 text-[10px] leading-[10px] text-muted-foreground"
                    style={{ top }}
                  >
                    {row.label}
                  </span>
                )
              })
            : null}
        </div>
        <div className="flex min-w-0 flex-1 flex-col">
          <div
            ref={plotRef}
            data-plot
            className="relative min-h-0 flex-1"
            onPointerMove={(event) => {
              setHover(atPointer(event))
            }}
            onPointerLeave={() => setHover(null)}
            onClick={(event) => {
              if (event.button !== 0) {
                return
              }
              const hit = atPointer(event)
              if (hit) {
                onOpenWaves(hit.time)
              }
            }}
          >
            <HelicorderCanvas
              frame={frame}
              onDrawn={(drawn) => {
                void engine.frameDrawn(drawn)
              }}
              onWidth={(device, css) => {
                setWidth((current) =>
                  current.device === device && current.css === css
                    ? current
                    : { device, css }
                )
              }}
            />
            {frame && confirmedGap(frame) ? (
              <div className="pointer-events-none absolute inset-0 z-20 flex items-center justify-center p-6">
                <p
                  data-ui="label"
                  data-heli-empty
                  className="max-w-sm rounded-md bg-background/85 px-3 py-2 text-center text-sm text-muted-foreground"
                >
                  {fill(t("heli.no_data"), { channel: channelName(channel) })}
                </p>
              </div>
            ) : null}
            {offset !== null && heli && showNow && heli.nowLine !== null ? (
              <div
                ref={nowRef}
                data-now
                className="pointer-events-none absolute z-10 w-px bg-foreground"
                style={{
                  left: `${(offset / heli.lineS) * 100}%`,
                  top: `${(heli.nowLine / rowCount) * 100}%`,
                  height: `${100 / rowCount}%`,
                }}
              />
            ) : null}
            {hover ? (
              <div
                className="pointer-events-none absolute z-20 rounded-md border bg-popover px-2 py-1 text-[11px] whitespace-nowrap text-popover-foreground"
                style={{
                  left: Math.max(
                    4,
                    Math.min(
                      hover.x + 12,
                      Math.max(4, (plotRef.current?.clientWidth ?? 180) - 88)
                    )
                  ),
                  top: Math.max(
                    4,
                    Math.min(
                      hover.y + 12,
                      Math.max(4, (plotRef.current?.clientHeight ?? 40) - 28)
                    )
                  ),
                }}
              >
                {formatClock(hover.time, offsetSeconds)}
              </div>
            ) : null}
          </div>
          <div className="relative h-[20px] shrink-0">
            {heli && heli.lineS > 0
              ? frame?.ticks.map((tick) => {
                  const at = (tick.t / heli.lineS) * 100
                  if (at < 0 || at > 100) {
                    return null
                  }
                  return (
                    <div
                      key={`${tick.t}-${tick.major ? "m" : "n"}`}
                      className={cn(
                        "absolute top-0 h-full border-l",
                        tick.major
                          ? "border-foreground/30"
                          : "border-foreground/10"
                      )}
                      style={{ left: `${at}%` }}
                    >
                      {tick.label && at <= 97 ? (
                        <span
                          data-ui="label"
                          data-tick
                          className="absolute top-0 left-1 text-[10px] leading-5 whitespace-nowrap text-muted-foreground"
                        >
                          {tick.label}
                        </span>
                      ) : null}
                    </div>
                  )
                })
              : null}
          </div>
        </div>
      </div>
    </div>
  )
}
