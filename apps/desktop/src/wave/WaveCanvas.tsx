import { useEffect, useRef, type RefObject } from "react"

import type { Frame } from "@/engine/frame.ts"
import { cn } from "cn"
import { GlPlot } from "./draw.ts"

export function WaveCanvas({
  frame,
  edgesRef,
  onDrawn,
  onWidth,
  dimmed = false,
}: {
  frame: Frame | null
  edgesRef: RefObject<{ left: number; span: number }>
  onDrawn: (frame: Frame) => void
  onWidth: (px: number) => void
  dimmed?: boolean
}) {
  const canvasRef = useRef<HTMLCanvasElement>(null)
  const plotRef = useRef<GlPlot | null>(null)
  const frameRef = useRef(frame)
  const onDrawnRef = useRef(onDrawn)
  const onWidthRef = useRef(onWidth)
  const reportedRef = useRef<Frame | null>(null)
  const syncedRef = useRef<Frame | null>(null)
  const widthRef = useRef(0)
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
      // A zero-size canvas has no drawing buffer. Wait until layout, then try again.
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
    const reportWidth = (drawing: GlPlot | null) => {
      const width = drawing
        ? drawing.resize()
        : Math.round(canvas.clientWidth * (window.devicePixelRatio || 1))
      if (width > 0 && width !== widthRef.current) {
        widthRef.current = width
        onWidthRef.current(width)
      }
    }
    const paint = () => {
      const drawing = ensure()
      reportWidth(drawing)
      const current = frameRef.current
      if (!current || !drawing) {
        return
      }
      if (syncedRef.current !== current) {
        drawing.sync(current)
        syncedRef.current = current
      }
      const edges = edgesRef.current
      if (
        drawing.draw(current, edges.left, edges.span, performance.now()) &&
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
      widthRef.current = 0
    }
  }, [edgesRef])

  useEffect(() => {
    paintRef.current()
  }, [frame])

  return (
    <canvas
      ref={canvasRef}
      className={cn(
        "absolute inset-0 block h-full w-full",
        dimmed && "opacity-70"
      )}
    />
  )
}
