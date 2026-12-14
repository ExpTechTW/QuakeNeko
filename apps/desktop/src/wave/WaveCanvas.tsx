import { useEffect, useRef, type RefObject } from "react"

import type { Frame } from "@/engine/frame.ts"
import { useWorkspace } from "@/state/provider.tsx"
import { GlPlot, type RowLayout } from "./draw.ts"
import { hasLoadingCoverage } from "./geometry.ts"
import type { SpectroDbRange, SpectroPalette } from "./spectro.ts"

/**
 * Shared demand-driven WebGL canvas for both the wave plot and the helicorder.
 * Only runs a continuous `requestAnimationFrame` loop while `animate` is true
 * (live scroll) or while a coverage span is actively loading; otherwise paints
 * on demand when `frame`, `paintKey`, size, scroll, or theme changes.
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
  /** Optional live edge getter evaluated on every WebGL paint (e.g. 60 FPS live scroll). */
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
  onDrawn: (frame: Frame) => void
  /** Plot width in device pixels and in CSS pixels, measured together. */
  onWidth: (devicePx: number, cssPx: number) => void
}) {
  const hardwareAcceleration = useWorkspace(
    (state) => state.prefs.hardwareAcceleration
  )
  const canvasRef = useRef<HTMLCanvasElement>(null)
  const plotRef = useRef<GlPlot | null>(null)
  const frameRef = useRef(frame)
  const modeRef = useRef(mode)
  const paletteRef = useRef(spectroPalette)
  const spectroDbRef = useRef(spectroDb)
  const channelSpectroDbRef = useRef(channelSpectroDb)
  const getEdgesRef = useRef(getEdges)
  const onDrawnRef = useRef(onDrawn)
  const onWidthRef = useRef(onWidth)
  const reportedRef = useRef<Frame | null>(null)
  const syncedRef = useRef<Frame | null>(null)
  const widthRef = useRef(0)
  const cssRef = useRef(0)
  const paintRef = useRef<() => void>(() => {})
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
    const ensure = (): GlPlot | null => {
      const existing = plotRef.current
      if (existing) {
        if (Object.getPrototypeOf(existing) === GlPlot.prototype) {
          return existing
        }
        // Recreate after Vite HMR replaces `GlPlot` in `draw.ts`.
        existing.dispose()
        plotRef.current = null
        syncedRef.current = null
      }
      // A zero-size canvas has no drawing buffer. Wait until layout, then try again.
      if (canvas.clientWidth < 1 || canvas.clientHeight < 1) {
        return null
      }
      try {
        const plot = new GlPlot(canvas, hardwareAcceleration)
        plotRef.current = plot
        return plot
      } catch {
        return null
      }
    }
    const measure = (drawing: GlPlot | null) => {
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
    const paint = (resized = false) => {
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
      }
      let drew = false
      if (modeRef.current === "helicorder") {
        if (!current.helicorder) {
          return
        }
        drew = drawing.drawHelicorder(current, performance.now())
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
        drew = drawing.draw(
          current,
          edges.left,
          edges.span,
          performance.now(),
          layout,
          paletteRef.current,
          spectroDbRef.current,
          channelSpectroDbRef.current
        )
      }
      if (drew && reportedRef.current !== current) {
        reportedRef.current = current
        onDrawnRef.current(current)
      }
    }
    paintRef.current = () => paint(false)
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
      observer.disconnect()
      themeObserver.disconnect()
      scroller?.removeEventListener("scroll", onScroll)
      paintRef.current = () => {}
      plotRef.current?.dispose()
      plotRef.current = null
      syncedRef.current = null
      widthRef.current = 0
      cssRef.current = 0
    }
  }, [edgesRef, hardwareAcceleration, layoutRef, scrollRef])

  const needsLoop = animate || hasLoadingCoverage(frame)
  useEffect(() => {
    if (!needsLoop) {
      return undefined
    }
    let raf = 0
    const loop = () => {
      paintRef.current()
      raf = requestAnimationFrame(loop)
    }
    raf = requestAnimationFrame(loop)
    return () => cancelAnimationFrame(raf)
  }, [needsLoop])

  useEffect(() => {
    // When the rAF loop is active it already reads the latest refs on the next
    // vsync; otherwise coalesce on-demand repaints onto one rAF callback so
    // WebGL never paints mid-commit out of sync with the compositor.
    if (needsLoop) {
      return undefined
    }
    const raf = requestAnimationFrame(() => {
      paintRef.current()
    })
    return () => cancelAnimationFrame(raf)
  }, [needsLoop, frame, paintKey, spectroPalette, spectroDb, channelSpectroDb])

  return (
    <canvas ref={canvasRef} className="absolute inset-0 block h-full w-full" />
  )
}
