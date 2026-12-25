import { afterEach, beforeEach, expect, it, vi } from "vitest"

import { livePixel } from "./geometry.ts"
import { FRAME_WAIT_MS, msToNextPixel, stepClock } from "./liveClock.ts"
import { heldEdges } from "./stageGeometry.ts"

const VSYNC = 1000 / 60

/** A page's timers and animation frames on a clock the test moves. */
class Page {
  now = 0
  /** Milliseconds every timer fires late, or early when negative. */
  late = 0
  /** Timers and animation frames run so far. */
  wakes = 0
  private next = 1
  private readonly jobs = new Map<number, { at: number; run: () => void }>()

  constructor() {
    vi.stubGlobal("setTimeout", (run: () => void, ms: number) =>
      this.add(this.now + Math.max(0, Math.trunc(ms) + this.late), run)
    )
    vi.stubGlobal("requestAnimationFrame", (run: () => void) =>
      this.add((Math.floor(this.now / VSYNC + 1e-9) + 1) * VSYNC, run)
    )
    const drop = (id: number) => this.jobs.delete(id)
    vi.stubGlobal("clearTimeout", drop)
    vi.stubGlobal("cancelAnimationFrame", drop)
  }

  private add(at: number, run: () => void): number {
    const id = this.next
    this.next += 1
    this.jobs.set(id, { at, run })
    return id
  }

  pending(): number {
    return this.jobs.size
  }

  advance(ms: number) {
    const until = this.now + ms
    for (;;) {
      let first: [number, { at: number; run: () => void }] | null = null
      for (const job of this.jobs) {
        if (job[1].at <= until && (first === null || job[1].at < first[1].at)) {
          first = job
        }
      }
      if (first === null) {
        this.now = until
        return
      }
      this.jobs.delete(first[0])
      this.now = Math.max(this.now, first[1].at)
      this.wakes += 1
      first[1].run()
    }
  }
}

/** A live plot wired as `WaveCanvas` and `WaveStage` wire it. */
class Plot {
  span: number
  devicePx: number
  /** The newest frame's now, and when it arrived. */
  frame = { now: 1_794_253_491.805142, arrivedAt: 0 }
  live = true
  drawn = Number.NaN
  readonly draws: { at: number; pixel: number }[] = []
  private shown: { span: number; right: number } | null = null
  readonly page: Page
  readonly clock = stepClock(
    () =>
      this.live
        ? msToNextPixel(this.drawn, this.raw().left, this.span, this.devicePx)
        : Number.POSITIVE_INFINITY,
    () => this.draw()
  )

  constructor(page: Page, span: number, devicePx: number) {
    this.page = page
    this.span = span
    this.devicePx = devicePx
  }

  raw() {
    const right = this.frame.now + (this.page.now - this.frame.arrivedAt) / 1000
    return { left: right - this.span, span: this.span }
  }

  /** The device pixel the plot's left edge is on now. */
  pixel(): number {
    const raw = this.raw()
    const held = heldEdges(raw, this.shown)
    if (!held) {
      this.shown = { span: raw.span, right: raw.left + raw.span }
    }
    return livePixel((held ?? raw).left, raw.span, this.devicePx)
  }

  draw() {
    this.drawn = this.pixel()
    this.draws.push({ at: this.page.now, pixel: this.drawn })
    this.clock.arm()
  }

  /** A frame whose now is `ahead` seconds off what the clock says. */
  arrive(ahead: number) {
    const right = this.raw().left + this.span
    this.frame = { now: right + ahead, arrivedAt: this.page.now }
    this.draw()
  }
}

/** What asking on every animation frame draws: the first one on each pixel. */
function polled(plot: Plot, from: number, until: number) {
  const draws: { at: number; pixel: number }[] = []
  const right = (at: number) =>
    plot.frame.now + (at - plot.frame.arrivedAt) / 1000
  const pixelAt = (at: number) =>
    livePixel(right(at) - plot.span, plot.span, plot.devicePx)
  let last = pixelAt(from)
  for (
    let vsync = Math.floor(from / VSYNC + 1e-9) + 1;
    vsync * VSYNC <= until;
    vsync += 1
  ) {
    const pixel = pixelAt(vsync * VSYNC)
    if (pixel !== last) {
      last = pixel
      draws.push({ at: vsync * VSYNC, pixel })
    }
  }
  return draws
}

let page: Page

beforeEach(() => {
  page = new Page()
})

afterEach(() => {
  vi.unstubAllGlobals()
})

it("gives the time until the edge snaps to the next device pixel", () => {
  // 1 s a pixel: from the middle of pixel 100, half a second to pixel 101.
  expect(msToNextPixel(100, 100, 600, 600)).toBe(500)
  expect(msToNextPixel(100, 100.4, 600, 600)).toBeCloseTo(100, 6)
  expect(msToNextPixel(100, 100.5, 600, 600)).toBe(0)
  expect(livePixel(100.5, 600, 600)).toBe(101)
  // Late, or a clock that moved on: already due.
  expect(msToNextPixel(100, 102, 600, 600)).toBe(-1500)
  // No pixel grid, nothing to wait for.
  expect(msToNextPixel(100, 100, 600, 0)).toBe(Number.POSITIVE_INFINITY)
  expect(msToNextPixel(100, 100, 0, 600)).toBe(Number.POSITIVE_INFINITY)
  expect(msToNextPixel(Number.NaN, 100, 600, 600)).toBeNaN()
})

it("draws every pixel a slow window moves, once, and sleeps in between", () => {
  const plot = new Plot(page, 600, 2700)
  plot.draw()
  page.advance(10_000)
  const want = polled(plot, 0, 10_000)
  expect(want.length).toBeGreaterThanOrEqual(44)
  // The very vsyncs at which asking every time would have drawn.
  expect(plot.draws.slice(1)).toEqual(want)
  // A timer and an animation frame each, not 600 animation frames.
  expect(page.wakes).toBeLessThanOrEqual(3 * want.length)
  expect(page.pending()).toBe(1)
})

it("misses no step and never spins when timers fire early or late", () => {
  let seed = 7
  const random = () => {
    seed = (seed * 48_271) % 2_147_483_647
    return seed / 2_147_483_647
  }
  for (const late of [-20, -3, -1, 0, 1, 7, 40]) {
    for (let round = 0; round < 12; round += 1) {
      page = new Page()
      page.late = late
      const plot = new Plot(page, 300 + 900 * random(), 900 + 2000 * random())
      plot.frame.now += 1000 * random()
      plot.draw()
      page.advance(5_000)
      const steps = plot.draws.map((draw) => draw.pixel)
      // One pixel after the other, up to the one the clock is on now.
      expect(steps).toEqual(steps.map((_, k) => steps[0]! + k))
      expect(plot.pixel() - steps[steps.length - 1]!).toBeLessThanOrEqual(1)
      const want = polled(plot, 0, 5_000)
      for (const [k, draw] of plot.draws.slice(1).entries()) {
        const lag = draw.at - want[k]!.at
        expect(lag).toBeGreaterThanOrEqual(-1e-6)
        expect(lag).toBeLessThanOrEqual(Math.max(0, late) + VSYNC + 1e-6)
      }
      // Early by 20 ms: a second timer or a few animation frames, no more.
      expect(page.wakes).toBeLessThanOrEqual(5 * steps.length + 2)
    }
  }
})

it("draws on every vsync a window that moves faster than the display", () => {
  for (const [span, devicePx] of [
    [10, 2700],
    [30, 2000],
    [60, 2700],
  ] as const) {
    page = new Page()
    // Timers are of no use here: none may be waited for.
    page.late = 500
    const plot = new Plot(page, span, devicePx)
    expect((span / devicePx) * 1000).toBeLessThan(FRAME_WAIT_MS)
    plot.draw()
    page.advance(2_000)
    expect(plot.draws.slice(1)).toEqual(polled(plot, 0, 2_000))
  }
})

it("stands while stopped, and draws again at once when it is armed again", () => {
  const plot = new Plot(page, 600, 2700)
  plot.draw()
  page.advance(1_000)
  // Hidden: WaveCanvas stops the clock, and it has nothing to arm for.
  plot.live = false
  plot.clock.stop()
  expect(page.pending()).toBe(0)
  const { wakes } = page
  page.advance(60_000)
  expect(page.wakes).toBe(wakes)
  // Something painted meanwhile (a resize) does not start it.
  plot.draw()
  expect(page.pending()).toBe(0)

  plot.live = true
  const drawn = plot.draws.length
  page.advance(5_000)
  plot.clock.arm()
  page.advance(VSYNC)
  // The next refresh shows the pixel of now, not the ones passed meanwhile.
  expect(plot.draws.length).toBe(drawn + 1)
  expect(plot.draws[drawn]!.pixel).toBe(plot.pixel())
})

it("has nothing to do without a frame or a width", () => {
  const plot = new Plot(page, 600, 2700)
  plot.clock.arm()
  expect(page.pending()).toBe(0)
  plot.devicePx = 0
  plot.draw()
  expect(page.pending()).toBe(0)
})

it("a new span or width counts from its own pixels at once", () => {
  // Six hours: 8 s a pixel, the next one 4 s away.
  const plot = new Plot(page, 21_600, 2700)
  plot.frame.now = 8 * 224_280_000
  plot.draw()
  page.advance(500)
  expect(plot.draws).toHaveLength(1)
  plot.span = 600
  plot.draw()
  let from = page.now
  page.advance(3_000)
  expect(plot.draws.slice(2)).toEqual(polled(plot, from, page.now))
  plot.devicePx = 1100
  plot.draw()
  const drawn = plot.draws.length
  from = page.now
  page.advance(3_000)
  expect(plot.draws.slice(drawn)).toEqual(polled(plot, from, page.now))
})

it("follows a clock that a new frame moves, forwards at once and never back", () => {
  const plot = new Plot(page, 600, 600)
  plot.draw()
  page.advance(2_000)
  // Three pixels ahead: drawn with the frame, and the next step is on time.
  let last = plot.draws[plot.draws.length - 1]!.pixel
  plot.arrive(3)
  expect(plot.drawn).toBeGreaterThanOrEqual(last + 3)
  let from = page.now
  let drawn = plot.draws.length
  page.advance(3_000)
  expect(plot.draws.slice(drawn)).toEqual(polled(plot, from, page.now))

  // 0.4 s behind: the plot holds until the clock is back where it was, asleep.
  page.advance(100)
  last = plot.drawn
  plot.arrive(-0.4)
  expect(plot.drawn).toBe(last)
  from = page.now
  drawn = plot.draws.length
  const { wakes } = page
  page.advance(5_000)
  const steps = plot.draws.slice(drawn)
  expect(steps.map((draw) => draw.pixel)).toEqual(
    steps.map((_, k) => last + 1 + k)
  )
  expect(steps).toEqual(
    polled(plot, from, page.now).filter((draw) => draw.pixel > last)
  )
  expect(page.wakes - wakes).toBeLessThanOrEqual(3 * steps.length + 1)
})
