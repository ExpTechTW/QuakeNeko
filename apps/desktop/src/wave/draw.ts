import { Canvas2dPlot } from "./canvas2dPlot.ts"
import { GlPlot } from "./glPlot.ts"
import type { PlotRenderer, RowLayout } from "./renderer.ts"

export { Canvas2dPlot, GlPlot, type PlotRenderer, type RowLayout }

/**
 * Creates a WebGL2 renderer and automatically falls back to Canvas 2D when
 * WebGL2 is unavailable (e.g. headless VMs, RDP sessions, or disabled GPU
 * drivers without a working software WebGL2 backend).
 */
export function createPlot(
  canvas: HTMLCanvasElement,
  hardwareAcceleration = true
): PlotRenderer {
  try {
    return new GlPlot(canvas, hardwareAcceleration)
  } catch {
    return new Canvas2dPlot(canvas)
  }
}
