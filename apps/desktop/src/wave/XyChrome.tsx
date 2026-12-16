import type { Row, XyAxes } from "@/engine/frame.ts"
import { fill, translate, type Locale } from "@/i18n/index.ts"
import { formatValue } from "./interact.ts"
import { axisTickMarks, xyFromPointer, xyPlotRect } from "./xy.ts"

/** The hover readout of an XY row: both axes' values under the pointer. */
export function xyReadout(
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

/** Axis titles and tick labels of an XY row (particle motion or spectra). */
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
