import { useEffect, useRef, useState, type RefObject } from "react"

import { FrameDrawnReports } from "@/engine/client.ts"
import type { Frame } from "@/engine/frame.ts"
import { useDocumentVisible } from "@/lib/visibility.ts"
import { useGeneral } from "@/state/config.ts"
import { useFrameStore } from "@/state/provider.tsx"
import {
  Canvas2dPlot,
  createPlot,
  GlPlot,
  type PlotRenderer,
  type RowLayout,
} from "./draw.ts"
import { DrawGate, livePixel } from "./geometry.ts"
import { plotInk } from "./renderer.ts"
import type { SpectroDbRange, SpectroPalette } from "./spectro.ts"

/**
 * Shared demand-driven plot canvas (WebGL2 with automatic Canvas 2D fallback)
 * for both the wave plot and the helicorder. Only runs a continuous
 * `requestAnimationFrame` loop while `animate` is true (live scroll);
 * otherwise paints on demand when `frame`, `paintKey`, size, DPR, scroll, or
 * theme changes. The live loop asks every vsync but draws only when the plot
 * has moved a whole device pixel or an input changed (`DrawGate`). Nothing
 * moves with the clock alone (the loading hatch is static), and nothing runs
 * while the page is hidden. Also recovers cleanly from WebGL context loss
 * (Windows GPU reset / sleep-wake / RDP).
 */
export function WaveCanvas({
  mode = "wave",
  frame,
  edgesRef,
  getEdges,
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
  edgesRef?: RefObject<{ left: number; span: number }>
  /** Optional live edge getter evaluated on every paint (e.g. 60 FPS live scroll). */
  getEdges?: () => { left: number; span: number }
  layoutRef?: RefObject<RowLayout | null>
  scrollRef?: RefObject<HTMLElement | null>
  /** Run continuous rAF when live-scrolling; idle fixed views stay at 0 FPS. */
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
  const frames = useFrameStore()
  const visible = useDocumentVisible()
  // The engine's `general` (docs/STATE.md P18), in every window.
  const hardwareAcceleration = useGeneral().hardware_acceleration
  const canvasRef = useRef<HTMLCanvasElement>(null)
  const plotRef = useRef<PlotRenderer | null>(null)
  const framesRef = useRef(frames)
  const frameRef = useRef(frame)
  const modeRef = useRef(mode)
  const paletteRef = useRef(spectroPalette)
  const spectroDbRef = useRef(spectroDb)
  const channelSpectroDbRef = useRef(channelSpectroDb)
  const getEdgesRef = useRef(getEdges)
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
  /** Paints now; `gated` skips a draw whose inputs equal the last one. */
  const paintRef = useRef<(gated: boolean) => void>(() => {})
  framesRef.current = frames
  frameRef.current = frame
  modeRef.current = mode
  paletteRef.current = spectroPalette
  spectroDbRef.current = spectroDb
  channelSpectroDbRef.current = channelSpectroDb
  getEdgesRef.current = getEdges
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
    // A new renderer starts with an empty gate: its first draw always happens.
    const gate = new DrawGate()
    const paint = (resized = false, gated = false) => {
      const drawing = ensure()
      if (resized || widthRef.current === 0) {
        measure(drawing)
      }
      const current = frameRef.current
      if (!current || !drawing) {
        return
      }
      if (syncedRef.current !== current) {
        drawing.sync(current)
        syncedRef.current = current
        framesRef.current.markSynced(
          modeRef.current === "helicorder" ? "heli" : "wave",
          current
        )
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
        gate.drawn(null)
      } else {
        const edges = getEdgesRef.current
          ? getEdgesRef.current()
          : (edgesRef?.current ?? {
              left: current.t0,
              span: current.t1 - current.t0,
            })
        const base = layoutRef?.current ?? null
        const layout = base
          ? {
              rowPx: base.rowPx,
              scrollPx: scrollRef?.current?.scrollTop ?? base.scrollPx,
            }
          : undefined
        // Everything the draw reads. The edge enters as its device pixel:
        // every layer is placed from the snapped edge, so the same pixel
        // draws the same image.
        const key = [
          current,
          canvas.width,
          canvas.height,
          layout?.rowPx,
          layout?.scrollPx,
          edges.span,
          livePixel(edges.left, edges.span, canvas.width),
          paletteRef.current,
          spectroDbRef.current,
          channelSpectroDbRef.current,
          plotInk(),
        ]
        if (gated && gate.unchanged(key)) {
          return
        }
        drew = drawing.draw(
          current,
          edges.left,
          edges.span,
          layout,
          paletteRef.current,
          spectroDbRef.current,
          channelSpectroDbRef.current
        )
        gate.drawn(drew ? key : null)
      }
      if (drew && reportedRef.current !== current) {
        reportedRef.current = current
        reports.drawn(current)
      }
    }
    paintRef.current = (gated) => paint(false, gated)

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
      paint(false)
    })
    themeObserver.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["class"],
    })
    const scroller = scrollRef?.current ?? null
    const onScroll = () => paint(false)
    scroller?.addEventListener("scroll", onScroll, { passive: true })
    paint(true)
    return () => {
      canvas.removeEventListener("webglcontextlost", onContextLost)
      canvas.removeEventListener("webglcontextrestored", onContextRestored)
      dprQuery?.removeEventListener("change", onDprChange)
      observer.disconnect()
      themeObserver.disconnect()
      scroller?.removeEventListener("scroll", onScroll)
      paintRef.current = () => {}
      plotRef.current?.dispose()
      plotRef.current = null
      syncedRef.current = null
      contextLostRef.current = false
      widthRef.current = 0
      cssRef.current = 0
    }
  }, [edgesRef, hardwareAcceleration, layoutRef, reports, scrollRef])

  // A hidden page runs no loop and paints nothing; showing it paints at once.
  const needsLoop = animate && visible
  useEffect(() => {
    if (!needsLoop) {
      return undefined
    }
    let raf = 0
    const loop = () => {
      // Asked every vsync for smooth live scrolling; draws only on a pixel step.
      paintRef.current(true)
      raf = requestAnimationFrame(loop)
    }
    raf = requestAnimationFrame(loop)
    return () => cancelAnimationFrame(raf)
  }, [needsLoop])

  useEffect(() => {
    // When the rAF loop is active it already reads the latest refs on the next
    // vsync; otherwise coalesce on-demand repaints onto one rAF callback so
    // WebGL never paints mid-commit out of sync with the compositor.
    if (needsLoop || !visible) {
      return undefined
    }
    const raf = requestAnimationFrame(() => {
      paintRef.current(false)
    })
    return () => cancelAnimationFrame(raf)
  }, [
    needsLoop,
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
