import { afterEach, beforeEach, expect, it, vi } from "vitest"

import type { Frame, Row, SpectroGrid } from "@/engine/frame.ts"
import { FrameStore } from "@/state/frames.ts"
import { Canvas2dPlot } from "./canvas2dPlot.ts"
import { snapLeft } from "./geometry.ts"
import { GlPlot } from "./glPlot.ts"
import { clampSpectroGrid, spectroPaletteLut } from "./renderer.ts"
import { spectroCell, spectroSourceRows } from "./spectro.ts"

// Random frame sequences through the frame store and both renderers. What a
// draw shows of each spectrogram row is compared with two references: the
// last grid the page was sent (`Sent`), and the copying algorithm (`Copies`):
// a new array for every patch, payloads carried across frames nobody drew,
// textures matched by label, another copy for the crosshair.

const MISSING = -16384
/** Small, so some grids go past it and are uploaded coarser. */
const MAX_TEXTURE = 9
const ROW_PX = 20
const CSS_W = 100

/** What one row draws: the texels, where they go and with what scale. */
interface Shown {
  texels: Float32Array
  k0: number
  dt: number
  cols: number
  bins: number
  yMin: number
  yMax: number
  dbMin: number
  dbMax: number
}

function texelsOf(samples: Float32Array): Float32Array {
  return samples.map((v) => (v > -8192 && v < 1e10 ? v : MISSING))
}

function scaleOf(grid: SpectroGrid) {
  const yMin = Math.min(1, Math.max(0, grid.fMin / grid.fNyq))
  const yMax = Math.min(1, Math.max(yMin, grid.fMax / grid.fNyq))
  return { yMin, yMax, dbMin: grid.dbMin, dbMax: grid.dbMax }
}

function sameLayout(a: SpectroGrid, b: SpectroGrid): boolean {
  return (
    a.k0 === b.k0 && a.cols === b.cols && a.bins === b.bins && a.dt === b.dt
  )
}

/** Row keys as the engine counts them: a label, and its place among equals. */
function keysOf(frame: Frame): string[] {
  const seen = new Map<string, number>()
  return frame.rows.map((row, index) => {
    const lines = frame.helicorder?.lines
    if (lines) {
      return String(lines[index])
    }
    const nth = seen.get(row.label) ?? 0
    seen.set(row.label, nth + (row.mode === "spectrogram" ? 1 : 0))
    return `${row.label}#${nth}`
  })
}

// ---------------------------------------------------------------- Copies

interface CopyRow extends Row {
  /** The array the row's patch was written over. */
  base?: Float32Array
}

interface CopySlot extends Shown {
  label: string
  uploaded: Float32Array | null
}

interface CopyValues {
  label: string
  grid: SpectroGrid
  values: Float32Array
}

class Copies {
  frame: Frame | null = null
  private synced = true
  private readonly held = new Map<string, Map<string, CopyRow>>()
  slots: (CopySlot | null)[] = []
  readout: (CopyValues | null)[] = []

  set(frame: Frame): void {
    const whole = frame.helicorder ? frame : this.patched(frame)
    this.frame =
      this.frame && !this.synced ? this.carried(this.frame, whole) : whole
    this.synced = false
  }

  recreate(): void {
    this.slots = []
  }

  draw(): void {
    if (this.frame) {
      this.upload(this.frame)
      this.remember(this.frame)
      this.synced = true
    }
  }

  /** Writes each patch over a new copy of the grid held for its row. */
  private patched(frame: Frame): Frame {
    const held = this.held.get(frame.viewport) ?? new Map<string, CopyRow>()
    this.held.set(frame.viewport, held)
    const keys = keysOf(frame)
    const shown = new Set<string>()
    const rows = frame.rows.map((row, index): CopyRow => {
      const grid = row.grid
      const key = keys[index]
      if (row.mode !== "spectrogram" || !grid) {
        return row
      }
      shown.add(key)
      if (!grid.hasPayload) {
        return row
      }
      if (grid.patchK0 === undefined || grid.patchCols === undefined) {
        held.set(key, row)
        return row
      }
      const base = held.get(key)
      const at = (grid.patchK0 - grid.k0) * grid.bins
      if (
        !base?.grid ||
        !sameLayout(base.grid, grid) ||
        at < 0 ||
        at + row.samples.length > base.samples.length
      ) {
        held.delete(key)
        return {
          ...row,
          count: 0,
          samples: new Float32Array(0),
          grid: { ...grid, hasPayload: false },
        }
      }
      const samples = base.samples.slice()
      samples.set(row.samples, at)
      const next = { ...row, samples, base: base.samples }
      held.set(key, next)
      return next
    })
    for (const key of held.keys()) {
      if (!shown.has(key)) {
        held.delete(key)
      }
    }
    return { ...frame, rows }
  }

  /** `next` with the payloads of `prev`, which nobody drew, that it lacks. */
  private carried(prev: Frame, next: Frame): Frame {
    if (prev.viewport !== next.viewport) {
      return next
    }
    const lines = next.helicorder?.lines
    const byLabel = new Map<string, CopyRow>()
    for (const row of prev.rows) {
      if (row.mode === "spectrogram" && row.grid?.hasPayload) {
        byLabel.set(row.label, row)
      }
    }
    const rows = next.rows.map((row: CopyRow, index): CopyRow => {
      const old: CopyRow | undefined = lines
        ? prev.rows[index]
        : byLabel.get(row.label)
      const grid = row.grid
      const og = old?.grid
      if (row.mode !== "spectrogram" || !grid || !old || !og?.hasPayload) {
        return row
      }
      if (!grid.hasPayload) {
        return sameLayout(og, grid) &&
          prev.helicorder?.lines[index] === lines?.[index]
          ? {
              ...row,
              samples: old.samples,
              base: old.base,
              grid: {
                ...grid,
                hasPayload: true,
                patchK0: og.patchK0,
                patchCols: og.patchCols,
              },
            }
          : row
      }
      if (grid.patchK0 === undefined || grid.patchCols === undefined) {
        return row
      }
      const whole = { ...grid, patchK0: undefined, patchCols: undefined }
      if (
        row.base !== old.samples ||
        og.patchK0 === undefined ||
        og.patchCols === undefined
      ) {
        return { ...row, base: undefined, grid: whole }
      }
      const lo = Math.min(og.patchK0, grid.patchK0)
      const hi = Math.max(
        og.patchK0 + og.patchCols,
        grid.patchK0 + grid.patchCols
      )
      return {
        ...row,
        base: old.base,
        grid: { ...grid, patchK0: lo, patchCols: hi - lo },
      }
    })
    return { ...next, rows }
  }

  private upload(frame: Frame): void {
    if (!frame.helicorder) {
      const byLabel = new Map<string, CopySlot>()
      for (const slot of this.slots) {
        if (slot) {
          byLabel.set(slot.label, slot)
        }
      }
      this.slots = frame.rows.map((row) => {
        const slot = byLabel.get(row.label)
        if (row.mode !== "spectrogram" || !slot) {
          return null
        }
        byLabel.delete(row.label)
        return slot
      })
    }
    this.slots.length = frame.rows.length
    frame.rows.forEach((row: CopyRow, index) => {
      const grid = row.grid
      let slot = this.slots[index] ?? null
      if (row.mode !== "spectrogram" || !grid || slot?.label !== row.label) {
        slot = this.slots[index] = null
      }
      if (row.mode !== "spectrogram" || !grid) {
        return
      }
      if (slot && grid.cols > 0) {
        Object.assign(slot, scaleOf(grid))
      }
      if (!grid.hasPayload) {
        return
      }
      const first = (grid.patchK0 ?? 0) - grid.k0
      const end = first + (grid.patchCols ?? 0)
      if (
        slot &&
        grid.patchK0 !== undefined &&
        row.base &&
        slot.uploaded === row.base &&
        slot.k0 === grid.k0 &&
        slot.dt === grid.dt &&
        slot.cols === grid.cols &&
        slot.bins === grid.bins
      ) {
        // Only the patch: a texel outside it keeps what it had.
        slot.texels = slot.texels.slice()
        slot.texels.set(
          texelsOf(row.samples.subarray(first * grid.bins, end * grid.bins)),
          first * grid.bins
        )
        slot.uploaded = row.samples
        return
      }
      const { samples, ...place } = clampSpectroGrid(
        row.samples,
        grid.cols,
        grid.bins,
        grid.k0,
        grid.dt,
        MAX_TEXTURE
      )
      this.slots[index] = {
        label: row.label,
        texels: texelsOf(samples),
        ...place,
        ...scaleOf(grid),
        uploaded: row.samples,
      }
    })
  }

  private remember(frame: Frame): void {
    const byLabel = new Map<string, CopyValues>()
    for (const copy of this.readout) {
      if (copy) {
        byLabel.set(copy.label, copy)
      }
    }
    this.readout = frame.rows.map((row) => {
      if (row.mode !== "spectrogram" || !row.grid) {
        return null
      }
      return row.grid.hasPayload
        ? { label: row.label, grid: row.grid, values: row.samples.slice() }
        : (byLabel.get(row.label) ?? null)
    })
  }
}

// ------------------------------------------------------------------ Sent

interface SentGrid {
  grid: SpectroGrid | null
  values: Float32Array
  scale: ReturnType<typeof scaleOf>
  /** Holds every column the engine sent, so it can take a patch. */
  complete: boolean
}

/** The last grid each row was sent, written out plainly. */
class Sent {
  private readonly viewports = new Map<string, Map<string, SentGrid>>()
  rows: (SentGrid | null)[] = []

  set(frame: Frame): void {
    const old = this.viewports.get(frame.viewport)
    const next = new Map<string, SentGrid>()
    const keys = keysOf(frame)
    this.rows = frame.rows.map(({ mode, grid, samples }, index) => {
      if (mode !== "spectrogram" || !grid) {
        return null
      }
      // A helicorder line without a grid shows a channel without samples.
      const none = frame.helicorder && grid.cols === 0
      const row = (none ? undefined : old?.get(keys[index])) ?? {
        grid: null,
        values: new Float32Array(0),
        scale: scaleOf(grid),
        complete: false,
      }
      next.set(keys[index], row)
      if (grid.cols > 0) {
        row.scale = scaleOf(grid)
      }
      if (grid.hasPayload && grid.patchK0 === undefined) {
        row.grid = grid
        row.values = samples.slice()
        row.complete = true
      } else if (grid.hasPayload) {
        const at = (grid.patchK0! - grid.k0) * grid.bins
        row.complete &&=
          sameLayout(row.grid!, grid) &&
          at >= 0 &&
          at + samples.length <= row.values.length
        if (row.complete) {
          row.values = row.values.slice()
          row.values.set(samples, at)
        }
      }
      return row
    })
    this.viewports.set(frame.viewport, next)
  }

  shown(index: number): Shown | null {
    const row = this.rows[index]
    if (!row?.grid) {
      return null
    }
    const { samples, ...place } = clampSpectroGrid(
      row.values,
      row.grid.cols,
      row.grid.bins,
      row.grid.k0,
      row.grid.dt,
      MAX_TEXTURE
    )
    return { texels: texelsOf(samples), ...place, ...row.scale }
  }
}

// ------------------------------------------------------- Browser stand-ins

interface FakeTexture {
  cols: number
  bins: number
  texels: Float32Array
  deleted: boolean
}

/** A WebGL2 context that keeps its textures and what each textured quad read. */
class FakeGl {
  bound: FakeTexture | null = null
  textures = new Set<FakeTexture>()
  uniforms = new Map<string, number>()
  draws: { texture: FakeTexture; uniforms: Map<string, number> }[] = []

  readonly context = new Proxy(
    {
      isContextLost: () => false,
      getParameter: () => MAX_TEXTURE,
      getUniformLocation: (_: unknown, name: string) => name,
      uniform1f: (name: string, value: number) =>
        this.uniforms.set(name, value),
      createTexture: (): FakeTexture => {
        const texture = {
          cols: 0,
          bins: 0,
          texels: new Float32Array(0),
          deleted: false,
        }
        this.textures.add(texture)
        return texture
      },
      deleteTexture: (texture: FakeTexture) => {
        texture.deleted = true
        this.textures.delete(texture)
      },
      bindTexture: (_: unknown, texture: FakeTexture | null) => {
        this.bound = texture
      },
      texImage2D: (...a: unknown[]) => {
        Object.assign(this.bound!, {
          bins: a[3],
          cols: a[4],
          texels: (a[8] as Float32Array).slice(),
        })
      },
      texSubImage2D: (...a: unknown[]) => {
        const { bins, cols, texels } = this.bound!
        const [first, width, count] = [a[3], a[4], a[5]] as number[]
        const data = a[8] as Float32Array
        expect([width, data.length]).toEqual([bins, count * bins])
        expect(first + count).toBeLessThanOrEqual(cols)
        texels.set(data, first * bins)
      },
      drawArrays: () => {
        if (this.bound) {
          this.draws.push({
            texture: this.bound,
            uniforms: new Map(this.uniforms),
          })
        }
      },
    } as Record<string, unknown>,
    {
      get: (own, name: string) =>
        own[name] ?? (/^[A-Z]/.test(name) ? name : () => ({})),
    }
  )
}

interface FakeImage {
  width: number
  height: number
  data: Uint8ClampedArray
}

/** A canvas whose 2D context keeps the image put into it. */
function fakeImageCanvas() {
  const canvas = {
    width: 0,
    height: 0,
    pixels: new Uint8ClampedArray(0),
    getContext: () => ({
      createImageData: (width: number, height: number): FakeImage => ({
        width,
        height,
        data: new Uint8ClampedArray(width * height * 4),
      }),
      putImageData: (image: FakeImage) => {
        canvas.pixels = image.data.slice()
      },
    }),
  }
  return canvas
}

function fakeCanvas(context: unknown): HTMLCanvasElement {
  return {
    width: 0,
    height: 0,
    clientWidth: CSS_W,
    clientHeight: 400,
    getContext: () => context,
  } as unknown as HTMLCanvasElement
}

beforeEach(() => {
  vi.stubGlobal("window", { devicePixelRatio: 2 })
  vi.stubGlobal("document", {
    visibilityState: "visible",
    documentElement: { classList: { contains: () => false } },
    createElement: fakeImageCanvas,
  })
})

afterEach(() => {
  vi.unstubAllGlobals()
})

/** The page: the store, a WebGL2 renderer and the 2D fallback. */
class PageUnderTest {
  readonly store = new FrameStore()
  gl = new FakeGl()
  private plot = new GlPlot(fakeCanvas(this.gl.context))
  private readonly images: { pixels: Uint8ClampedArray; args: number[] }[] = []
  private readonly flat = new Canvas2dPlot(
    fakeCanvas(
      new Proxy({} as Record<string, unknown>, {
        get: (own, name: string) =>
          name === "drawImage"
            ? (image: { pixels: Uint8ClampedArray }, ...args: number[]) =>
                this.images.push({ pixels: image.pixels, args })
            : (own[name] ?? (() => ({}))),
        set: () => true,
      })
    )
  )

  set(frame: Frame): void {
    this.store.set(frame.helicorder ? "heli" : "wave", frame)
  }

  recreate(): void {
    this.plot.dispose()
    expect(this.gl.textures.size).toBe(0)
    this.gl = new FakeGl()
    this.plot = new GlPlot(fakeCanvas(this.gl.context))
  }

  /** Draws `frame`; says what each row showed, in both renderers. */
  draw(frame: Frame, left: number, span: number) {
    this.gl.draws.length = 0
    this.images.length = 0
    const rowPx = frame.helicorder ? 400 / frame.rows.length : ROW_PX
    for (const plot of [this.plot, this.flat]) {
      plot.resize()
      plot.sync(frame)
      if (frame.helicorder) {
        plot.drawHelicorder(frame)
      } else {
        plot.draw(frame, left, span, { rowPx, scrollPx: 0 })
      }
    }
    // One texture for each row drawn, and none left over.
    expect(this.gl.textures.size).toBe(this.gl.draws.length)
    const byRow = <T>(items: T[], top: (item: T) => number) =>
      new Map(items.map((item) => [Math.round(top(item) / rowPx), item]))
    return {
      gl: byRow(
        this.gl.draws,
        ({ uniforms }) => ((1 - uniforms.get("uTop")!) / 2) * 400
      ),
      flat: byRow(this.images, ({ args }) => args[5]),
    }
  }
}

// ------------------------------------------------------------- Comparison

function sameValues(a: ArrayLike<number>, b: ArrayLike<number>): boolean {
  if (a.length !== b.length) {
    return false
  }
  for (let i = 0; i < a.length; i += 1) {
    if (!Object.is(a[i], b[i])) {
      return false
    }
  }
  return true
}

/** The pixels of the 2D fallback's image for whole `values`. */
function pixelsOf(
  values: Float32Array,
  cols: number,
  bins: number,
  dbMin: number,
  dbMax: number
): Uint8ClampedArray {
  const lut = spectroPaletteLut("inferno")
  const out = new Uint8ClampedArray(cols * bins * 4)
  for (let c = 0; c < cols; c += 1) {
    for (let b = 0; b < bins; b += 1) {
      const v = values[c * bins + b]
      if (Number.isFinite(v)) {
        const t = Math.max(0, Math.min(1, (v - dbMin) * (1 / (dbMax - dbMin))))
        const at = Math.round(t * 255) * 4
        out.set(lut.subarray(at, at + 4), ((bins - 1 - b) * cols + c) * 4)
      }
    }
  }
  return out
}

function checkDraw(
  page: PageUnderTest,
  sent: Sent,
  copies: Copies | null,
  random: () => number,
  where: string
) {
  const slot = page.store.wave.frame ? page.store.wave : page.store.heli
  const frame = slot.frame!
  const lines = frame.helicorder?.lines
  const left = lines ? frame.t0 : 95 + random() * 10
  const span = lines ? frame.t1 - frame.t0 : 5 + random() * 30
  const drawn = page.draw(frame, left, span)
  copies?.draw()
  frame.rows.forEach((row, index) => {
    const at = `${where} row ${index} ${row.label}`
    const want = sent.shown(index)
    const old = copies ? (copies.slots[index] ?? null) : want
    if (want || !lines) {
      // Not for a helicorder line without a grid: the copies went on drawing
      // the channel shown before under it, until the lines moved.
      expect(old !== null, `${at}: copies draw it`).toBe(want !== null)
    }
    const gl = drawn.gl.get(index)
    const flat = drawn.flat.get(index)
    expect([gl !== undefined, flat !== undefined], `${at}: drawn`).toEqual([
      want !== null,
      want !== null,
    ])
    if (!want && row.grid) {
      const time = (lines ? lines[index] : left) + random() * span
      const { db } = spectroCell(row.grid, row.cells, time, random())
      expect(db, `${at}: readout`).toBeNull()
    }
    if (!want || !old || !gl || !flat) {
      return
    }
    const rowLeft = lines ? lines[index] : left
    const edge = snapLeft(rowLeft, span, CSS_W * 2)
    for (const [ref, name] of [
      [want, "sent"],
      [old, "copies"],
    ] as const) {
      const { texture, uniforms } = gl
      expect(texture.deleted).toBe(false)
      expect(
        sameValues(texture.texels, ref.texels),
        `${at}: texels, ${name}`
      ).toBe(true)
      expect(
        ["uColAtLeft", "uCols", "uBins", "uYMin", "uYMax", "uDbMin", "uDbMax"]
          .map((key) => uniforms.get(key))
          .concat(texture.cols, texture.bins),
        `${at}: uniforms, ${name}`
      ).toEqual([
        (edge - ref.k0 * ref.dt) / ref.dt - 0.5,
        ref.cols,
        ref.bins,
        ref.yMin,
        ref.yMax,
        ref.dbMin,
        ref.dbMax,
        ref.cols,
        ref.bins,
      ])
    }

    const { grid, values, scale } = sent.rows[index]!
    const { k0, dt, cols, bins } = grid!
    const { sy, sh } = spectroSourceRows(bins, scale.yMin, scale.yMax)
    expect(flat.args.slice(0, 5), `${at}: image`).toEqual([
      0,
      sy,
      cols,
      sh,
      ((k0 * dt - edge) / span) * CSS_W,
    ])
    expect(
      sameValues(
        flat.pixels,
        pixelsOf(values, cols, bins, scale.dbMin, scale.dbMax)
      ),
      `${at}: pixels`
    ).toBe(true)

    // The crosshair reads the cell that is drawn there.
    const time = (k0 + random() * (cols + 2) - 1) * dt
    const cell = spectroCell(row.grid!, row.cells, time, random())
    const read = [{ grid: grid!, values }, copies?.readout[index]]
    for (const copy of read) {
      if (!copy) {
        continue
      }
      const col = Math.floor(
        (time - copy.grid.k0 * copy.grid.dt) / copy.grid.dt
      )
      const near = Math.round((cell.hz * copy.grid.bins) / row.grid!.fNyq) - 1
      const bin = Math.min(copy.grid.bins - 1, Math.max(0, near))
      const value =
        row.grid!.fMax > 0 && col >= 0 && col < copy.grid.cols
          ? copy.values[col * copy.grid.bins + bin]
          : Number.NaN
      expect(cell.db, `${at}: readout`).toBe(
        Number.isFinite(value) ? value : null
      )
    }
  })
}

// ---------------------------------------------------------------- Frames

/** Deterministic random numbers in `[0, 1)`. */
function randomFrom(seed: number): () => number {
  let state = seed
  return () => {
    state = (state + 0x6d2b79f5) | 0
    let t = Math.imul(state ^ (state >>> 15), 1 | state)
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296
  }
}

/** What the engine sends for a row that has no grid. */
const NO_GRID: SpectroGrid = {
  k0: 0,
  dt: 1,
  cols: 0,
  bins: 0,
  fMin: 0,
  fMax: 0,
  fNyq: 0,
  dbMin: 0,
  dbMax: 0,
  freqTicks: [],
  hasPayload: false,
}

/** What the engine knows of one row: the grid it sent last. */
interface EngineRow {
  layout: Pick<SpectroGrid, "k0" | "dt" | "cols" | "bins"> | null
  scale: Pick<SpectroGrid, "fMin" | "fMax" | "fNyq" | "dbMin" | "dbMax">
  /** A patch did not fit it, so the page takes no patch until a whole grid. */
  strayed: boolean
  /** A payload was sent since the page last drew. */
  undrawn: boolean
  /** Any grid was described since then: its scale is not drawn yet. */
  undrawnScale: boolean
}

/**
 * Random frames as the engine sends them. A helicorder's lines all go out when
 * they move and when it shows another channel; the lines of a channel without
 * samples have no grid, however often they move. With `any`, also what the
 * engine never sends or what the copying algorithm got wrong: a grid withheld
 * from a renderer that has lost it, a new layout withheld right after a grid
 * nobody drew, no grid right after a colour scale nobody drew, a row that left
 * and came back without a grid between two draws, a label shown twice with a
 * grid withheld, viewports that alternate, helicorder lines that moved and
 * have their grid withheld.
 */
class Engine {
  private readonly random: () => number
  private readonly any: boolean
  private readonly rows = new Map<string, Map<string, EngineRow>>()
  /** The rows of the frame drawn last. */
  private shown = new Set<string>()
  private labels = ["A", "B", "C"]
  private viewport = "main"
  private line = 0
  /** The helicorder shows a channel without samples. */
  private silent = false

  constructor(random: () => number, any: boolean) {
    this.random = random
    this.any = any
  }

  private int(from: number, to: number): number {
    return from + Math.floor(this.random() * (to - from + 1))
  }

  private chance(p: number): boolean {
    return this.random() < p
  }

  drawn(frame: Frame): void {
    this.shown = new Set(keysOf(frame))
    for (const rows of this.rows.values()) {
      for (const row of rows.values()) {
        row.undrawn = false
        row.undrawnScale = false
      }
    }
  }

  /** `force`: every spectrogram row carries a payload. */
  frame(force: boolean, heli = false): Frame {
    let all = force
    let moved = false
    if (heli) {
      const by = this.chance(0.1) ? this.int(1, 2) : 0
      // One day on, the lines have the same labels.
      this.line += this.any && this.chance(0.05) ? 24 : by
      moved = by > 0
      all ||= moved && !this.any
      if (this.chance(0.1)) {
        this.silent = !this.silent
        all = true
      }
    } else {
      if (this.chance(0.1)) {
        this.labels.sort(() => this.random() - 0.5)
      }
      if (this.chance(0.08)) {
        this.labels = ["A", "B", "C", "D", "A"].filter(() => this.chance(0.7))
      }
      if (this.chance(this.any ? 0.2 : 0.03)) {
        this.viewport = this.viewport === "main" ? "other" : "main"
        if (!this.any) {
          // The page's viewport changed: every grid goes out whole.
          this.rows.delete(this.viewport)
          all = true
        }
      }
    }
    const viewport = heli ? "helicorder" : this.viewport
    const old = this.rows.get(viewport)
    const next = new Map<string, EngineRow>()
    this.rows.set(viewport, next)
    const lines = Array.from({ length: 5 }, (_, i) => (this.line + i) * 8)
    const labels = heli
      ? lines.map((t) => `${(t / 8) % 24}:00`)
      : this.labels.slice()
    const frame: Frame = {
      viewport,
      now: 120,
      t0: heli ? 0 : 100,
      t1: heli ? 8 : 120,
      dt: 1,
      k0: 100,
      ticks: [],
      ...(heli
        ? {
            helicorder: {
              lineS: 8,
              lines,
              nowLine: 4,
              nowOffsetS: 1,
              half: 1,
            },
          }
        : {}),
      rows: labels.map((label) => {
        const kind = !heli && this.chance(0.05) ? "columns" : "spectrogram"
        return {
          label,
          rate: 20,
          yMin: 0,
          yMax: 1,
          latencyS: null,
          mode: kind,
          count: 0,
          coverage: [],
          picks: [],
          arrivals: [],
          samples: new Float32Array(0),
        }
      }),
    }
    const keys = keysOf(frame)
    frame.rows.forEach((row, index) => {
      if (row.mode === "spectrogram") {
        const known = old?.get(keys[index]) ?? {
          layout: null,
          scale: { fMin: 0, fMax: 10, fNyq: 10, dbMin: 0, dbMax: 80 },
          strayed: false,
          undrawn: false,
          undrawnScale: false,
        }
        next.set(keys[index], known)
        if (heli && this.silent) {
          known.layout = null
          row.grid = { ...NO_GRID }
          return
        }
        const second = `${row.label}#1`
        const twice = keys.includes(second) || old?.has(second)
        // A row that left and came back between two draws.
        const back = !old?.has(keys[index]) && this.shown.has(keys[index])
        const whole = all || ((twice || back) && !this.any)
        this.send(row, known, whole, heli ? lines[index] : 100, heli)
      }
    })
    return frame
  }

  private send(
    row: Row,
    known: EngineRow,
    force: boolean,
    at: number,
    heli: boolean
  ): void {
    const dt = [0.5, 1, 2][this.int(0, 2)]
    const layout = {
      k0: Math.round(at / dt) + this.int(-3, 3),
      dt,
      cols: this.int(2, 12),
      bins: this.int(1, 6) * 2,
    }
    if (this.chance(0.5)) {
      known.scale = {
        fMin: this.chance(0.3) ? this.random() * 4 : 0,
        fMax: this.chance(0.3) ? 5 + this.random() * 5 : 10,
        fNyq: 10,
        dbMin: this.random() * 20,
        dbMax: 40 + this.random() * 40,
      }
    }
    const scale = { ...known.scale, freqTicks: [] }
    const values = (count: number) =>
      Float32Array.from({ length: count }, () =>
        this.chance(0.1)
          ? [Number.NaN, Number.POSITIVE_INFINITY, -1e9][this.int(0, 2)]
          : this.random() * 90 - 5
      )
    const pick = this.random()
    if (!force && (pick < 0.35 || (!known.layout && pick < 0.6))) {
      // Withheld: nothing new, or a new grid that has to wait, or no grid.
      row.grid = { ...layout, ...scale, hasPayload: false }
      const other = this.chance(0.3) && (this.any || !known.undrawn)
      if (known.layout && !other) {
        Object.assign(row.grid, known.layout)
      } else {
        known.layout = null
        if (this.chance(0.3) && (this.any || !known.undrawnScale)) {
          row.grid = { ...NO_GRID, dt }
          return
        }
      }
      known.undrawnScale = true
      return
    }
    const strayed = this.chance(0.02) && !known.undrawn && !force
    const patch = pick < 0.8 && !(force && known.strayed)
    if (!heli && known.layout && (patch || strayed)) {
      const { k0, cols, bins } = known.layout
      const first = this.int(0, cols - 1)
      const patchCols = this.int(1, Math.min(4, cols - first))
      row.grid = {
        ...known.layout,
        ...scale,
        hasPayload: true,
        patchK0: k0 + first,
        patchCols,
      }
      row.samples = values(patchCols * bins)
      if (strayed) {
        // A patch for a grid the page does not hold, then more over it.
        known.strayed = true
        if (this.chance(0.5)) {
          row.grid.k0 += 1
          row.grid.patchK0 = k0 + 1
        } else {
          row.grid.patchK0 = k0 + cols - patchCols + 1
        }
      } else {
        known.undrawn ||= !known.strayed
      }
    } else {
      row.grid = { ...layout, ...scale, hasPayload: true }
      row.samples = values(layout.cols * layout.bins)
      known.layout = layout
      known.strayed = false
      known.undrawn = true
    }
    row.count = row.samples.length / 2
    known.undrawnScale = true
  }
}

/** The same frame with its own buffers and rows. */
function cloned(frame: Frame): Frame {
  return {
    ...frame,
    rows: frame.rows.map((row) => ({ ...row, samples: row.samples.slice() })),
  }
}

function run(seed: number, any: boolean, heli: boolean, steps: number) {
  const random = randomFrom(seed)
  const engine = new Engine(random, any)
  const page = new PageUnderTest()
  const sent = new Sent()
  const copies = any ? null : new Copies()
  let recreated = false
  for (let step = 0; step < steps; step += 1) {
    const where = `seed ${seed} step ${step}`
    const frame = engine.frame(recreated && !any, heli)
    recreated = false
    sent.set(cloned(frame))
    copies?.set(cloned(frame))
    page.set(frame)
    if (random() < 0.4) {
      // Another frame lands before the next paint.
      continue
    }
    checkDraw(page, sent, copies, random, where)
    engine.drawn(frame)
    if (random() < 0.05) {
      page.recreate()
      copies?.recreate()
      recreated = true
      if (any) {
        checkDraw(page, sent, copies, random, `${where}, recreated`)
      }
    }
  }
}

/** 1 to `n`. A seed is a test of its own, with its own time limit. */
const seeds = (n: number) => Array.from({ length: n }, (_, i) => i + 1)

it.each(seeds(30))(
  "wave frames draw what they drew with a copy per frame (seed %i)",
  (seed) => run(seed, false, false, 200)
)

it.each(seeds(20))(
  "helicorder frames draw what they drew with a copy per frame (seed %i)",
  (seed) => run(seed, false, true, 100)
)

it.each(seeds(30))(
  "any sequence of frames draws the last grid sent for each row (seed %i)",
  (seed) => {
    run(seed, true, false, 200)
    run(seed, true, true, 50)
  }
)
