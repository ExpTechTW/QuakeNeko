import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type RefObject,
} from "react"

import { FrameDrawnReports } from "@/engine/client.ts"
import type { Frame } from "@/engine/frame.ts"
import { useDocumentVisible } from "@/lib/visibility.ts"
import { useGeneral } from "@/state/config.ts"
import {
  Canvas2dPlot,
  createPlot,
  GlPlot,
  type PlotRenderer,
  type RowLayout,
} from "./draw.ts"
import { livePixel } from "./geometry.ts"
import { msToNextPixel, stepClock } from "./liveClock.ts"
import type { SpectroDbRange, SpectroPalette } from "./spectro.ts"
import type { LiveEdges } from "./stageGeometry.ts"

/**
 * Shared demand-driven plot canvas (WebGL2 with automatic Canvas 2D fallback)
 * for both the wave plot and the helicorder. Paints when `frame`, `paintKey`,
 * size, DPR, scroll, or theme changes, and while `animate` is true (live
 * scroll) each time the plot has moved a whole device pixel (`stepClock`).
 * Nothing else moves with the clock (the loading hatch is static), nothing
 * runs between two steps, and nothing while the page is hidden. Also recovers
 * cleanly from WebGL context loss (Windows GPU reset / sleep-wake / RDP).
 */
export function WaveCanvas({
  mode = "wave",
  frame,
  getEdges,
  onStep,
  layoutRef,
  scrollRef,
  animate = false,
  paintKey,
  spectroPalette = "inferno",
  spectroDb,
  channelSpectroDb,
  onDrawn,
  onWidth,
}: {
  mode?: "wave" | "helicorder"
  frame: Frame | null
  /** The drawn time range of a wave plot, asked for on every paint. */
  getEdges?: () => LiveEdges
  /**
   * Called in the animation frame of a paint, after it, so that what lies over
   * the canvas can move in the same rendering update.
   */
  onStep?: () => void
  layoutRef?: RefObject<RowLayout | null>
  scrollRef?: RefObject<HTMLElement | null>
  /** The time range moves with the clock (`getEdges().clockLeft`). */
  animate?: boolean
  /** Any value whose change requires an immediate repaint (e.g. fixed pan/zoom). */
  paintKey?: string | number
  /** Active spectrogram colormap. */
  spectroPalette?: SpectroPalette
  /** Optional manual dB scale override for spectrograms. */
  spectroDb?: SpectroDbRange
  /** Optional per-channel dB scale overrides keyed by NSLC label. */
  channelSpectroDb?: Record<string, SpectroDbRange>
  /** A frame was drawn: a viewport's first at once, then at most once a second. */
  onDrawn: (frame: Frame) => void
  /** Plot width in device pixels and in CSS pixels, measured together. */
  onWidth: (devicePx: number, cssPx: number) => void
}) {
  const visible = useDocumentVisible()
  // The engine's `general` (docs/STATE.md, "Settings sections"), in every
  // window.
  const hardwareAcceleration = useGeneral().hardware_acceleration
  const canvasRef = useRef<HTMLCanvasElement>(null)
  const plotRef = useRef<PlotRenderer | null>(null)
  const frameRef = useRef(frame)
  const modeRef = useRef(mode)
  const paletteRef = useRef(spectroPalette)
  const spectroDbRef = useRef(spectroDb)
  const channelSpectroDbRef = useRef(channelSpectroDb)
  const getEdgesRef = useRef(getEdges)
  const onStepRef = useRef(onStep)
  const liveRef = useRef(false)
  const onDrawnRef = useRef(onDrawn)
  const onWidthRef = useRef(onWidth)
  const reportedRef = useRef<Frame | null>(null)
  const [reports] = useState(
    () => new FrameDrawnReports((drawn) => onDrawnRef.current(drawn))
  )
  const syncedRef = useRef<Frame | null>(null)
  const contextLostRef = useRef(false)
  const widthRef = useRef(0)
  const cssRef = useRef(0)
  /** Paints and steps now: call it in an animation frame. */
  const stepRef = useRef<() => void>(() => {})
  const stopClockRef = useRef<() => void>(() => {})
  frameRef.current = frame
  modeRef.current = mode
  paletteRef.current = spectroPalette
  spectroDbRef.current = spectroDb
  channelSpectroDbRef.current = channelSpectroDb
  getEdgesRef.current = getEdges
  onStepRef.current = onStep
  // A hidden page has no clock.
  liveRef.current = animate && visible
  onDrawnRef.current = onDrawn
  onWidthRef.current = onWidth

  useEffect(() => {
    const canvas = canvasRef.current
    if (!canvas) {
      return undefined
    }
    contextLostRef.current = false
    const ensure = (): PlotRenderer | null => {
      if (contextLostRef.current) {
        return null
      }
      const existing = plotRef.current
      if (existing) {
        const proto = Object.getPrototypeOf(existing)
        if (proto === GlPlot.prototype || proto === Canvas2dPlot.prototype) {
          return existing
        }
        // Recreate after Vite HMR replaces a renderer class.
        existing.dispose()
        plotRef.current = null
        syncedRef.current = null
      }
      // A zero-size canvas has no drawing buffer. Wait until layout, then try again.
      if (canvas.clientWidth < 1 || canvas.clientHeight < 1) {
        return null
      }
      try {
        const plot = createPlot(canvas, hardwareAcceleration)
        plotRef.current = plot
        return plot
      } catch {
        return null
      }
    }
    const measure = (drawing: PlotRenderer | null) => {
      const { deviceWidth, cssWidth } = drawing
        ? drawing.resize()
        : {
            cssWidth: canvas.clientWidth,
            deviceWidth: Math.round(
              canvas.clientWidth * (window.devicePixelRatio || 1)
            ),
          }
      if (
        deviceWidth > 0 &&
        cssWidth > 0 &&
        (deviceWidth !== widthRef.current || cssWidth !== cssRef.current)
      ) {
        widthRef.current = deviceWidth
        cssRef.current = cssWidth
        onWidthRef.current(deviceWidth, cssWidth)
      }
    }
    /** The device pixel of the left edge last painted; NaN without a frame. */
    let drawnPixel = Number.NaN
    const draw = (resized: boolean) => {
      const drawing = ensure()
      if (resized || widthRef.current === 0) {
        measure(drawing)
      }
      const current = frameRef.current
      if (!current) {
        drawnPixel = Number.NaN
        return
      }
      const edges = getEdgesRef.current?.() ?? {
        left: current.t0,
        span: current.t1 - current.t0,
      }
      // Set even when nothing can be drawn: the clock goes on for `onStep`.
      drawnPixel = livePixel(edges.left, edges.span, widthRef.current)
      if (!drawing) {
        return
      }
      if (syncedRef.current !== current) {
        drawing.sync(current)
        syncedRef.current = current
      }
      let drew = false
      if (modeRef.current === "helicorder") {
        if (!current.helicorder) {
          return
        }
        drew = drawing.drawHelicorder(
          current,
          paletteRef.current,
          spectroDbRef.current
        )
      } else {
        const base = layoutRef?.current ?? null
        const layout = base
          ? {
              rowPx: base.rowPx,
              scrollPx: scrollRef?.current?.scrollTop ?? base.scrollPx,
            }
          : undefined
        drew = drawing.draw(
          current,
          edges.left,
          edges.span,
          layout,
          paletteRef.current,
          spectroDbRef.current,
          channelSpectroDbRef.current
        )
      }
      if (drew && reportedRef.current !== current) {
        reportedRef.current = current
        reports.drawn(current)
      }
    }
    const clock = stepClock(
      () => {
        const view = liveRef.current ? getEdgesRef.current?.() : undefined
        return view
          ? msToNextPixel(
              drawnPixel,
              view.clockLeft,
              view.span,
              widthRef.current
            )
          : Number.POSITIVE_INFINITY
      },
      () => stepRef.current()
    )
    // Every paint, whatever asked for it, sets the clock for the next step.
    const paint = (resized = false) => {
      draw(resized)
      clock.arm()
    }
    stepRef.current = () => {
      paint()
      onStepRef.current?.()
    }
    stopClockRef.current = clock.stop

    // Recover gracefully from WebGL2 context loss (Windows GPU TDR, sleep/wake,
    // monitor dock/undock, or RDP reconnect).
    const onContextLost = (event: Event) => {
      event.preventDefault()
      contextLostRef.current = true
      plotRef.current?.dispose()
      plotRef.current = null
      syncedRef.current = null
    }
    const onContextRestored = () => {
      contextLostRef.current = false
      syncedRef.current = null
      paint(true)
    }
    canvas.addEventListener("webglcontextlost", onContextLost)
    canvas.addEventListener("webglcontextrestored", onContextRestored)

    // Track DPR changes when moving the window between monitors with different
    // scaling factors (e.g. 100% external display <-> 150%/200% laptop screen).
    let dprQuery: MediaQueryList | null = null
    const armDprListener = () => {
      if (dprQuery) {
        dprQuery.removeEventListener("change", onDprChange)
      }
      if (typeof window.matchMedia !== "function") {
        return
      }
      const dpr = window.devicePixelRatio || 1
      dprQuery = window.matchMedia(`(resolution: ${dpr}dppx)`)
      dprQuery.addEventListener("change", onDprChange)
    }
    const onDprChange = () => {
      armDprListener()
      paint(true)
    }
    armDprListener()

    const observer = new ResizeObserver(() => {
      paint(true)
    })
    observer.observe(canvas)
    const themeObserver = new MutationObserver(() => {
      paint()
    })
    themeObserver.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["class"],
    })
    const scroller = scrollRef?.current ?? null
    const onScroll = () => paint()
    scroller?.addEventListener("scroll", onScroll, { passive: true })
    paint(true)
    return () => {
      canvas.removeEventListener("webglcontextlost", onContextLost)
      canvas.removeEventListener("webglcontextrestored", onContextRestored)
      dprQuery?.removeEventListener("change", onDprChange)
      observer.disconnect()
      themeObserver.disconnect()
      scroller?.removeEventListener("scroll", onScroll)
      clock.stop()
      stepRef.current = () => {}
      stopClockRef.current = () => {}
      plotRef.current?.dispose()
      plotRef.current = null
      syncedRef.current = null
      contextLostRef.current = false
      widthRef.current = 0
      cssRef.current = 0
    }
  }, [hardwareAcceleration, layoutRef, reports, scrollRef])

  // Paints when an input changes, on an animation frame, so that WebGL never
  // paints mid-commit out of sync with the compositor. A layout effect asks for
  // the frame that shows this commit; a passive one often runs after it, and
  // the canvas would trail the marks over it. A hidden page paints nothing;
  // showing it paints at once.
  useLayoutEffect(() => {
    if (!visible) {
      return undefined
    }
    const raf = requestAnimationFrame(() => stepRef.current())
    return () => {
      cancelAnimationFrame(raf)
      stopClockRef.current()
    }
  }, [
    animate,
    visible,
    frame,
    paintKey,
    spectroPalette,
    spectroDb,
    channelSpectroDb,
  ])

  return (
    <canvas ref={canvasRef} className="absolute inset-0 block h-full w-full" />
  )
}
