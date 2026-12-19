import { describe, expect, it } from "vitest"

import {
  META_SIDE_PX,
  PARTICLE_MIN_SIDE_PX,
  PARTICLE_TICK_MIN_PX,
  SPECTRA_PLOT_MIN_PX,
  axisTickMarks,
  freeBox,
  particleMarks,
  polylineAt,
  spectraMarks,
  xFraction,
  xyFromPointer,
  xyGridLines,
  xyLayout,
  xyMetrics,
  xyPlotRect,
  xyTicks,
  xyTitlePlaces,
  xyToPixel,
  yFraction,
  type AxisTickMark,
  type XyKind,
  type XyLayout,
  type XyScale,
} from "./xy.ts"

/** The micro type size at the compact density, which the e2e harness uses. */
const MICRO = 10

const logScale: XyScale = {
  xMin: 1,
  xMax: 100,
  yMin: -40,
  yMax: 0,
  xLog: true,
}

const linear: XyScale = {
  xMin: -10,
  xMax: 10,
  yMin: 0,
  yMax: 100,
  xLog: false,
}

const square: XyScale = {
  xMin: -7423,
  xMax: 7423,
  yMin: -7423,
  yMax: 7423,
  xLog: false,
}

/** A label's box as `XyChrome` draws it: mono characters of `charPx`. */
function tickBox(mark: AxisTickMark, axis: "x" | "y", layout: XyLayout) {
  const m = layout.metrics
  const width = mark.text.length * m.charPx
  if (axis === "y") {
    return {
      left: mark.x - width,
      right: mark.x,
      top: mark.y - m.labelH / 2,
      bottom: mark.y + m.labelH / 2,
    }
  }
  const left =
    mark.anchor === "start"
      ? mark.x
      : mark.anchor === "end"
        ? mark.x - width
        : mark.x - width / 2
  return { left, right: left + width, top: mark.y, bottom: mark.y + m.labelH }
}

function marksOf(kind: XyKind, width: number, height: number, scale: XyScale) {
  const layout = xyLayout(kind, width, height, MICRO)
  const ticks = xyTicks(scale, layout)
  return {
    layout,
    ticks,
    x: axisTickMarks(ticks, "x", layout, scale, width),
    y: axisTickMarks(ticks, "y", layout, scale, width),
  }
}

function overlapping(
  boxes: { left: number; right: number; top: number; bottom: number }[]
): string[] {
  const piled: string[] = []
  boxes.forEach((a, i) => {
    boxes.slice(i + 1).forEach((b, j) => {
      const x = Math.min(a.right, b.right) - Math.max(a.left, b.left)
      const y = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top)
      if (x > 0.5 && y > 0.5) {
        piled.push(`${i} over ${i + 1 + j}`)
      }
    })
  })
  return piled
}

it("maps linear axes and log10 frequency", () => {
  expect(xFraction(-10, linear)).toBeCloseTo(0)
  expect(xFraction(0, linear)).toBeCloseTo(0.5)
  expect(xFraction(10, linear)).toBeCloseTo(1)
  expect(yFraction(0, linear)).toBeCloseTo(0)
  expect(yFraction(100, linear)).toBeCloseTo(1)
  expect(yFraction(50, linear)).toBeCloseTo(0.5)

  expect(xFraction(1, logScale)).toBeCloseTo(0)
  expect(xFraction(10, logScale)).toBeCloseTo(0.5)
  expect(xFraction(100, logScale)).toBeCloseTo(1)
  expect(xFraction(0, logScale)).toBeNull()
  expect(xFraction(-3, logScale)).toBeNull()
  expect(yFraction(-40, logScale)).toBeCloseTo(0)
  expect(yFraction(0, logScale)).toBeCloseTo(1)
})

it("reads the pointer back through the same mapping", () => {
  const rect = xyPlotRect("spectra", 400, 120, MICRO)
  const mid = xyFromPointer(
    rect.left + rect.width / 2,
    rect.top + rect.height / 2,
    rect,
    logScale
  )
  expect(mid?.x).toBeCloseTo(10)
  expect(mid?.y).toBeCloseTo(-20)
  expect(xyFromPointer(rect.left - 2, rect.top, rect, logScale)).toBeNull()
  const corner = xyFromPointer(rect.left, rect.top + rect.height, rect, linear)
  expect(corner?.x).toBeCloseTo(-10)
  expect(corner?.y).toBeCloseTo(0)
  const pixel = xyToPixel(10, -20, rect, logScale)
  expect(pixel?.[0]).toBeCloseTo(rect.left + rect.width / 2)
  expect(pixel?.[1]).toBeCloseTo(rect.top + rect.height / 2)
  expect(xyToPixel(0, -20, rect, logScale)).toBeNull()
})

describe("xyLayout", () => {
  it("builds its sizes from the micro type size", () => {
    expect(xyMetrics(10)).toEqual({ line: 14, charPx: 6.5, labelH: 12 })
    expect(xyMetrics(12)).toMatchObject({ line: 17, labelH: 15 })
    expect(xyMetrics(12).charPx).toBeCloseTo(7.8)
    expect(xyMetrics(0).line).toBe(14)
  })

  it("spans a spectrum across the row inside a dB gutter, under a header line", () => {
    const layout = xyLayout("spectra", 800, 200, MICRO)
    expect(layout.rect).toEqual({ left: 44, top: 20, width: 744, height: 148 })
    expect(layout).toMatchObject({
      xTicks: "full",
      yTicks: "full",
      compact: false,
      meta: "header",
    })
    // A larger type grows the gutter, the header and the label rows.
    const large = xyLayout("spectra", 800, 200, 12)
    expect(large.rect.left).toBeGreaterThan(44)
    expect(large.rect.top).toBeGreaterThan(20)
    expect(large.rect.height).toBeLessThan(148)
  })

  it("goes compact, with only the end labels, below the plot minimum", () => {
    const short = xyLayout("spectra", 800, 60, MICRO)
    expect(short.compact).toBe(true)
    expect(short.xTicks).toBe("ends")
    expect(short.yTicks).toBe("ends")
    expect(short.rect.top).toBe(18)
    expect(short.rect.height).toBe(60 - 18 - 16)
    const shortest = 14 + 6 + 2 * 14 + 4 + SPECTRA_PLOT_MIN_PX
    expect(xyLayout("spectra", 800, shortest, MICRO).compact).toBe(false)
    expect(xyLayout("spectra", 800, shortest - 1, MICRO).compact).toBe(true)
    // The 48 px minimum row still has a plot.
    expect(xyLayout("spectra", 800, 48, MICRO).rect.height).toBeGreaterThan(10)
  })

  it("centres a particle square and puts the metadata beside it when the row is wide", () => {
    const wide = xyLayout("particle", 1200, 300, MICRO)
    expect(wide.rect).toEqual({ left: 476, top: 20, width: 248, height: 248 })
    expect(wide.meta).toBe("side")
    expect(wide.xTicks).toBe("full")
    const narrow = xyLayout("particle", 400, 300, MICRO)
    expect(narrow.meta).toBe("header")
    expect(narrow.rect.top).toBe(34)
    expect(narrow.rect.width).toBe(narrow.rect.height)
    expect(narrow.rect.left + narrow.rect.width / 2).toBeCloseTo(200)
    const sideRoom = (1200 - wide.rect.width) / 2 - Math.ceil(10 + 6 * 6.5) - 12
    expect(sideRoom).toBeGreaterThanOrEqual(META_SIDE_PX)
  })

  it("keeps the end ticks of a small particle square instead of dropping them", () => {
    const small = xyLayout("particle", 1200, 130, MICRO)
    expect(small.rect.width).toBeLessThan(PARTICLE_TICK_MIN_PX)
    expect(small.rect.width).toBeGreaterThanOrEqual(PARTICLE_MIN_SIDE_PX)
    expect(small).toMatchObject({ xTicks: "ends", compact: false })
    const tiny = xyLayout("particle", 1200, 60, MICRO)
    expect(tiny.compact).toBe(true)
    expect(tiny.xTicks).toBe("ends")
    expect(tiny.rect.width).toBeGreaterThan(0)
  })

  it("has nothing to lay out in an empty row", () => {
    expect(xyLayout("particle", 0, 100, MICRO).rect.width).toBe(0)
    expect(xyLayout("spectra", 300, 0, MICRO).rect.height).toBe(0)
  })
})

describe("ticks and labels", () => {
  it("gives a spectrum log decades with 2 and 5 and the minor 2–9 when there is room", () => {
    const layout = xyLayout("spectra", 1000, 200, MICRO)
    const ticks = xyTicks({ ...logScale, xMin: 0.1, xMax: 50 }, layout)
    expect(ticks.x.map((tick) => tick.label)).toEqual([
      "0.1",
      "0.2",
      "0.5",
      "1",
      "2",
      "5",
      "10",
      "20",
      "50",
    ])
    expect(ticks.xMinor).toContain(0.3)
    expect(ticks.xMinor).not.toContain(0.5)
    expect(ticks.y.length).toBeGreaterThanOrEqual(4)
    expect(ticks.y.length).toBeLessThanOrEqual(7)
  })

  it("gives particle motion the same nice ticks on both axes", () => {
    const layout = xyLayout("particle", 1200, 300, MICRO)
    const ticks = xyTicks(square, layout)
    expect(ticks.x).toEqual(ticks.y)
    expect(ticks.x.map((tick) => tick.value)).toContain(0)
    expect(
      ticks.x.find((tick) => tick.value < 0)?.label.startsWith("\u2212")
    ).toBe(true)
  })

  it("never lets two tick labels cover each other, at any row size", () => {
    for (const kind of ["spectra", "particle"] as const) {
      const scale = kind === "spectra" ? { ...logScale, xMax: 50 } : square
      for (const width of [220, 400, 640, 1280, 1920]) {
        for (const height of [48, 60, 90, 130, 200, 400]) {
          const { layout, x, y } = marksOf(kind, width, height, scale)
          const boxes = [
            ...x.map((mark) => tickBox(mark, "x", layout)),
            ...y.map((mark) => tickBox(mark, "y", layout)),
          ]
          expect(overlapping(boxes), `${kind} ${width}x${height}`).toEqual([])
          for (const box of boxes) {
            expect(box.left).toBeGreaterThanOrEqual(-0.5)
            expect(box.right).toBeLessThanOrEqual(width + 0.5)
            expect(box.top).toBeGreaterThanOrEqual(-0.5)
            expect(box.bottom).toBeLessThanOrEqual(height + 0.5)
          }
        }
      }
    }
  })

  it("keeps the y labels inside the plot's height, clear of the titles above and below", () => {
    const { layout, y } = marksOf("particle", 1280, 260, square)
    expect(y.length).toBeGreaterThanOrEqual(3)
    for (const mark of y) {
      const box = tickBox(mark, "y", layout)
      expect(box.top).toBeGreaterThanOrEqual(layout.rect.top - 0.5)
      expect(box.bottom).toBeLessThanOrEqual(
        layout.rect.top + layout.rect.height + 0.5
      )
      expect(box.right).toBeLessThanOrEqual(layout.rect.left)
    }
  })

  it("reduces a short axis to its two outermost labels rather than none", () => {
    const small = marksOf("particle", 1280, 130, square)
    expect(small.layout.xTicks).toBe("ends")
    expect(small.x.map((mark) => mark.text)).toEqual([
      small.ticks.x[0]?.label,
      small.ticks.x[small.ticks.x.length - 1]?.label,
    ])
    expect(small.y).toHaveLength(2)
    const tiny = marksOf("particle", 1280, 56, square)
    expect(tiny.layout.compact).toBe(true)
    expect(tiny.x.length).toBeGreaterThan(0)
    expect(tiny.y.length).toBeGreaterThan(0)
    const flat = marksOf("spectra", 1280, 48, logScale)
    expect(flat.x.map((mark) => mark.text)).toEqual(["1", "100"])
    expect(flat.y.map((mark) => mark.text)).toHaveLength(2)
  })

  it("anchors a label at the plot's ends instead of letting it spill out", () => {
    const { layout, x } = marksOf("spectra", 640, 200, logScale)
    const first = x[0]
    const last = x[x.length - 1]
    expect(first?.anchor).toBe("start")
    expect(first?.x).toBeCloseTo(layout.rect.left)
    expect(last?.anchor).toBe("end")
    expect(last?.x).toBeCloseTo(layout.rect.left + layout.rect.width)
    expect(x.slice(1, -1).every((mark) => mark.anchor === "middle")).toBe(true)
  })
})

describe("xyTitlePlaces", () => {
  it("opens a spectrum's header with the y title and centres the x title under its labels", () => {
    const layout = xyLayout("spectra", 800, 200, MICRO)
    const places = xyTitlePlaces(layout, 800, 200)
    expect(places.header).toBe(2)
    expect(places.y).toEqual({ left: 4, top: 2 })
    expect(places.side).toBeNull()
    expect(places.x).toMatchObject({
      align: "center",
      center: 44 + 744 / 2,
      top: 20 + 148 + 3 + 14,
    })
    expect(places.x.top + 14).toBeLessThanOrEqual(200)
  })

  it("puts a wide particle row's metadata in a block left of the square", () => {
    const layout = xyLayout("particle", 1200, 300, MICRO)
    const places = xyTitlePlaces(layout, 1200, 300)
    expect(places.header).toBeNull()
    expect(places.side?.left).toBe(8)
    expect(places.side?.width).toBeGreaterThanOrEqual(META_SIDE_PX)
    expect((places.side?.left ?? 0) + (places.side?.width ?? 0)).toBeLessThan(
      layout.rect.left - 40
    )
    expect(places.y).toEqual({ left: layout.rect.left, top: 4 })
  })

  it("moves a compact square's x title beside it", () => {
    const layout = xyLayout("particle", 1200, 56, MICRO)
    const places = xyTitlePlaces(layout, 1200, 56)
    expect(places.x.align).toBe("left")
    if (places.x.align === "left") {
      expect(places.x.left).toBeGreaterThan(
        layout.rect.left + layout.rect.width
      )
    }
  })
})

it("reads a polyline between its points, in log x when asked", () => {
  const points = [1, -10, 10, -20, 100, -40]
  expect(polylineAt(points, 1, true)).toBeCloseTo(-10)
  expect(polylineAt(points, Math.sqrt(10), true)).toBeCloseTo(-15)
  expect(polylineAt(points, 5.5, false)).toBeCloseTo(-15)
  expect(polylineAt(points, 100, true)).toBeCloseTo(-40)
  expect(polylineAt(points, 0.5, true)).toBeNull()
  expect(polylineAt(points, 200, true)).toBeNull()
  expect(polylineAt([], 1, true)).toBeNull()
  expect(polylineAt(new Float32Array([2, 7]), 2, false)).toBeCloseTo(7)
})

describe("xyGridLines", () => {
  it("frames the plot, grids the major ticks and adds the log minors", () => {
    const layout = xyLayout("spectra", 1000, 200, MICRO)
    const lines = xyGridLines({ ...logScale, xMin: 0.1, xMax: 50 }, layout)
    expect(lines.axisX).toEqual([0, 1])
    expect(lines.axisY).toEqual([0, 1])
    expect(lines.majorX.length).toBe(9 - 2)
    expect(lines.minorX.length).toBeGreaterThan(10)
    for (const fraction of [
      ...lines.majorX,
      ...lines.minorX,
      ...lines.majorY,
    ]) {
      expect(fraction).toBeGreaterThan(0)
      expect(fraction).toBeLessThan(1)
    }
  })

  it("draws a particle square's zero lines in the axis colour", () => {
    const layout = xyLayout("particle", 1200, 300, MICRO)
    const lines = xyGridLines(square, layout)
    expect(lines.axisX).toEqual([0, 1, 0.5])
    expect(lines.axisY).toEqual([0, 1, 0.5])
    expect(lines.minorX).toEqual([])
  })
})

it("finds the first label box inside the plot that covers no other", () => {
  const rect = { left: 0, top: 0, width: 100, height: 50 }
  const taken = [{ left: 10, top: 10, width: 20, height: 10 }]
  const a = { left: 15, top: 12, width: 10, height: 10 }
  const b = { left: 95, top: 10, width: 10, height: 10 }
  const c = { left: 50, top: 10, width: 10, height: 10 }
  expect(freeBox([a, b, c], taken, rect)).toEqual(c)
  expect(freeBox([a, b], taken, rect)).toBeNull()
})

describe("spectraMarks", () => {
  const scale: XyScale = {
    xMin: 0.1,
    xMax: 50,
    yMin: -200,
    yMax: -80,
    xLog: true,
  }
  const nhnm: [number, number][] = [
    [0.1, -130],
    [1, -125],
    [10, -92],
  ]
  const nlnm: [number, number][] = [
    [0.1, -185],
    [1, -167],
    [10, -168],
  ]

  it("names each reference at its end, the upper above its line and the lower below", () => {
    const layout = xyLayout("spectra", 1000, 260, MICRO)
    const marks = spectraMarks(
      scale,
      layout,
      [
        { name: "NLNM", points: nlnm },
        { name: "NHNM", points: nhnm },
      ],
      null,
      ""
    )
    expect(marks.peak).toBeNull()
    expect(marks.references.map((mark) => mark.name)).toEqual(["NLNM", "NHNM"])
    const [low, high] = marks.references
    const lowEnd = xyToPixel(10, -168, layout.rect, scale)!
    const highEnd = xyToPixel(10, -92, layout.rect, scale)!
    expect(low?.path).toHaveLength(3)
    expect(low?.path[2]?.[0]).toBeCloseTo(lowEnd[0])
    expect(low?.label?.top).toBeCloseTo(lowEnd[1] + 2)
    expect(low?.label?.left).toBeCloseTo(lowEnd[0] + 4)
    expect(high?.label?.top).toBeCloseTo(highEnd[1] - 2 - 14)
    expect(high?.label?.text).toBe("NHNM")
  })

  it("ends a label before the plot's right edge when the curve runs to it", () => {
    const layout = xyLayout("spectra", 1000, 260, MICRO)
    const marks = spectraMarks(
      { ...scale, xMax: 10 },
      layout,
      [{ name: "NHNM", points: nhnm }],
      null,
      ""
    )
    const label = marks.references[0]?.label
    const right = layout.rect.left + layout.rect.width
    expect(label).not.toBeNull()
    expect((label?.left ?? 0) + (label?.width ?? 0)).toBeLessThanOrEqual(right)
  })

  it("marks the peak and keeps its label inside the plot, off the reference names", () => {
    const layout = xyLayout("spectra", 1000, 260, MICRO)
    const text = "Peak 9.5 Hz · −95.0 dB"
    const marks = spectraMarks(
      scale,
      layout,
      [
        { name: "NLNM", points: nlnm },
        { name: "NHNM", points: nhnm },
      ],
      [9.5, -95],
      text
    )
    const peak = marks.peak
    expect(peak?.at).toEqual(xyToPixel(9.5, -95, layout.rect, scale))
    const label = peak?.label
    expect(label?.text).toBe(text)
    const rect = layout.rect
    expect(label!.left).toBeGreaterThanOrEqual(rect.left)
    expect(label!.left + label!.width).toBeLessThanOrEqual(
      rect.left + rect.width
    )
    expect(label!.top).toBeGreaterThanOrEqual(rect.top)
    expect(label!.top + label!.height).toBeLessThanOrEqual(
      rect.top + rect.height
    )
    for (const mark of marks.references) {
      if (!mark.label) {
        continue
      }
      const x =
        Math.min(
          mark.label.left + mark.label.width,
          label!.left + label!.width
        ) - Math.max(mark.label.left, label!.left)
      const y =
        Math.min(
          mark.label.top + mark.label.height,
          label!.top + label!.height
        ) - Math.max(mark.label.top, label!.top)
      expect(x > 0 && y > 0).toBe(false)
    }
  })

  it("draws nothing in an empty plot", () => {
    const layout = xyLayout("spectra", 0, 0, MICRO)
    expect(spectraMarks(scale, layout, [], [1, -100], "Peak")).toEqual({
      references: [],
      peak: null,
    })
  })
})

describe("particleMarks", () => {
  const layout = xyLayout("particle", 1200, 300, MICRO)
  const rect = layout.rect
  const samples = [-100, -200, 50, 60, 7000, -3000]

  it("marks the first and last points drawn", () => {
    const marks = particleMarks(square, layout, samples, 3, null, "")
    expect(marks.start).toEqual(xyToPixel(-100, -200, rect, square))
    expect(marks.end).toEqual(xyToPixel(7000, -3000, rect, square))
    expect(marks.baz).toBeNull()
    expect(particleMarks(square, layout, samples, 1, null, "").end).toBeNull()
  })

  it("draws the back azimuth from north clockwise through the origin, named near the epicentre's end", () => {
    const centreX = rect.left + rect.width / 2
    const centreY = rect.top + rect.height / 2
    const north = particleMarks(square, layout, samples, 3, 0, "BAZ 0°").baz
    expect(north?.from[0]).toBeCloseTo(centreX)
    expect(north?.from[1]).toBeCloseTo(rect.top + rect.height)
    expect(north?.to[0]).toBeCloseTo(centreX)
    expect(north?.to[1]).toBeCloseTo(rect.top)
    expect(north?.label?.top).toBeLessThan(centreY)

    const east = particleMarks(square, layout, samples, 3, 90, "BAZ 90°").baz
    expect(east?.to[0]).toBeCloseTo(rect.left + rect.width)
    expect(east?.to[1]).toBeCloseTo(centreY)
    expect(east?.label?.left).toBeGreaterThan(centreX)

    const southWest = particleMarks(
      square,
      layout,
      samples,
      3,
      225,
      "BAZ 225°"
    ).baz
    expect(southWest?.to[0]).toBeCloseTo(rect.left)
    expect(southWest?.to[1]).toBeCloseTo(rect.top + rect.height)
    const label = southWest?.label
    expect(label).not.toBeNull()
    expect(label!.left).toBeGreaterThanOrEqual(rect.left)
    expect(label!.top + label!.height).toBeLessThanOrEqual(
      rect.top + rect.height
    )
  })

  it("keeps the line but leaves out a label the square has no room for", () => {
    const tiny = xyLayout("particle", 1200, 56, MICRO)
    const marks = particleMarks(square, tiny, samples, 3, 123, "BAZ 123°")
    expect(marks.baz).not.toBeNull()
    expect(marks.baz?.label).toBeNull()
  })
})
