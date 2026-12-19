import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import { expect, it } from "vitest"

import { coverageSeconds, decodeFrame, xyPayload } from "./frame.ts"

const fixtures = resolve(
  dirname(fileURLToPath(import.meta.url)),
  "../../../../crates/qn-engine/tests/fixtures"
)

function alignedFixture(name = "frame_v1.bin"): ArrayBuffer {
  const file = readFileSync(resolve(fixtures, name))
  const copy = new ArrayBuffer(file.byteLength)
  new Uint8Array(copy).set(file)
  return copy
}

it("decodes the golden frame field for field without copying samples", () => {
  const buffer = alignedFixture()
  const frame = decodeFrame(buffer)

  expect(frame.viewport).toBe("main")
  expect(frame.now).toBe(1000)
  expect(frame.t0).toBe(900)
  expect(frame.t1).toBe(1000)
  expect(frame.dt).toBe(1)
  expect(frame.k0).toBe(900)
  expect(frame.ticks).toEqual([
    { t: 960, major: true, label: "00:16:00" },
  ])

  expect(frame.rows).toHaveLength(1)
  const row = frame.rows[0]
  expect(row.label).toBe("TW.NACB..BHZ")
  expect(row.rate).toBe(20)
  expect(row.yMin).toBe(-2)
  expect(row.yMax).toBe(2)
  expect(row.latencyS).toBe(1.5)
  expect(row.mode).toBe("columns")
  expect(row.count).toBe(2)
  expect(row.coverage).toEqual([{ state: "held", t0: 900, t1: 1000 }])
  expect(row.picks).toEqual([])
  expect(row.arrivals).toEqual([])
  // A wave frame never keeps a row; the field is absent from the bytes.
  expect(row.kept).toBe(false)
  expect(frame.helicorder).toBeUndefined()
  expect(Array.from(row.samples)).toEqual([1, 2.5, -3, 4])
  expect(row.samples.buffer).toBe(buffer)
  expect(coverageSeconds(row, "held")).toBe(100)
  expect(coverageSeconds(row, "empty")).toBe(0)
})

function encodeFrame(meta: object, samples: number[]): ArrayBuffer {
  const json = new TextEncoder().encode(JSON.stringify(meta))
  const pad = (4 - (json.length % 4)) % 4
  const buffer = new ArrayBuffer(12 + json.length + pad + samples.length * 4)
  const bytes = new Uint8Array(buffer)
  bytes.set([0x51, 0x4e, 0x46, 0x52])
  const view = new DataView(buffer)
  view.setUint16(4, 1, true)
  view.setUint32(8, json.length, true)
  bytes.set(json, 12)
  const payload = new Float32Array(buffer, 12 + json.length + pad)
  payload.set(samples)
  return buffer
}

it("decodes picks and arrivals, and defaults when they are omitted", () => {
  const row = {
    label: "TW.NACB..BHZ",
    rate: 20,
    y_min: -1,
    y_max: 1,
    latency_s: null,
    mode: "columns",
    count: 1,
    coverage: [{ state: "held", t0: 100, t1: 200 }],
  }
  const meta = {
    viewport: "main",
    now: 200,
    t0: 100,
    t1: 200,
    dt: 1,
    k0: 100,
    rows: [row],
    ticks: [],
  }
  const plain = decodeFrame(encodeFrame(meta, [1, 2]))
  expect(plain.rows[0].picks).toEqual([])
  expect(plain.rows[0].arrivals).toEqual([])

  const marked = decodeFrame(
    encodeFrame(
      {
        ...meta,
        rows: [
          {
            ...row,
            picks: [
              { phase: "P", time: 150, polarity: "up", weight: 2 },
              { phase: "S", time: 160, polarity: "down", weight: 1 },
            ],
            arrivals: [
              { phase: "P", time: 151 },
              { phase: "S", time: 170 },
            ],
          },
        ],
      },
      [1, 2]
    )
  )
  expect(marked.rows[0].picks).toEqual([
    { phase: "P", time: 150, polarity: "up", weight: 2 },
    { phase: "S", time: 160, polarity: "down", weight: 1 },
  ])
  expect(marked.rows[0].arrivals).toEqual([
    { phase: "P", time: 151 },
    { phase: "S", time: 170 },
  ])
  expect(Array.from(marked.rows[0].samples)).toEqual([1, 2])
})

it("decodes a helicorder block and leaves it off wave frames", () => {
  const row = {
    label: "08:00",
    rate: 20,
    y_min: -1,
    y_max: 1,
    latency_s: null,
    mode: "columns",
    count: 1,
    coverage: [{ state: "held", t0: 0, t1: 1 }],
  }
  const meta = {
    viewport: "main",
    now: 200,
    t0: 0,
    t1: 900,
    dt: 1,
    k0: 0,
    rows: [row],
    ticks: [{ t: 0, major: true, label: "0" }],
  }
  const wave = decodeFrame(encodeFrame(meta, [1, 2]))
  expect(wave.helicorder).toBeUndefined()

  const heli = decodeFrame(
    encodeFrame(
      {
        ...meta,
        viewport: "helicorder",
        rows: [row, { ...row, label: "08:15" }],
        helicorder: {
          line_s: 900,
          lines: [100, 1000],
          now_line: 1,
          now_offset_s: 30,
          half: 2.5,
        },
      },
      [1, 2, 3, 4]
    )
  )
  expect(heli.helicorder).toEqual({
    lineS: 900,
    lines: [100, 1000],
    nowLine: 1,
    nowOffsetS: 30,
    half: 2.5,
  })
  expect(Array.from(heli.rows[1]?.samples ?? [])).toEqual([3, 4])

  const idle = decodeFrame(
    encodeFrame(
      {
        ...meta,
        helicorder: {
          line_s: 600,
          lines: [50],
          now_line: null,
          now_offset_s: null,
          half: 1,
        },
      },
      [1, 2]
    )
  )
  expect(idle.helicorder?.nowLine).toBeNull()
  expect(idle.helicorder?.nowOffsetS).toBeNull()
})

// The Rust golden `frame::tests::golden_kept_frame_matches_the_fixture`
// writes the same bytes: a helicorder frame whose first line is kept.
it("decodes the kept golden frame: a kept line has no samples", () => {
  const buffer = alignedFixture("frame_v1_kept.bin")
  const frame = decodeFrame(buffer)
  expect(frame.viewport).toBe("helicorder")
  expect(frame.helicorder).toEqual({
    lineS: 300,
    lines: [600, 900],
    nowLine: 1,
    nowOffsetS: 100,
    half: 2,
  })
  expect(frame.rows).toHaveLength(2)
  const [kept, sent] = frame.rows
  expect(kept?.label).toBe("08:00")
  expect(kept?.kept).toBe(true)
  expect(kept?.count).toBe(0)
  expect(kept?.samples).toHaveLength(0)
  // Everything but the samples still comes with a kept row.
  expect(kept?.yMin).toBe(-2)
  expect(kept?.yMax).toBe(2)
  expect(kept?.coverage).toEqual([{ state: "held", t0: 0, t1: 300 }])
  expect(sent?.label).toBe("09:00")
  expect(sent?.kept).toBe(false)
  expect(sent?.count).toBe(2)
  expect(Array.from(sent?.samples ?? [])).toEqual([5, 6, -7, 8])
  expect(sent?.samples.buffer).toBe(buffer)
})

// The Rust golden `frame::tests::golden_patch_frame_matches_the_fixture`
// writes the same bytes: a spectrogram row that sends only columns 11 and 12
// of its four-column grid.
it("decodes the patch golden frame: a patch carries only its columns", () => {
  const buffer = alignedFixture("frame_v1_patch.bin")
  const frame = decodeFrame(buffer)
  expect(frame.viewport).toBe("main")
  expect(frame.rows).toHaveLength(2)
  const [wave, spectro] = frame.rows
  expect(wave?.grid).toBeUndefined()
  expect(Array.from(wave?.samples ?? [])).toEqual([1, 2.5, -3, 4])
  expect(spectro?.mode).toBe("spectrogram")
  expect(spectro?.count).toBe(2)
  expect(spectro?.grid).toMatchObject({
    k0: 10,
    dt: 2,
    cols: 4,
    bins: 2,
    hasPayload: true,
    patchK0: 11,
    patchCols: 2,
  })
  expect(spectro?.grid?.patchBase).toBeUndefined()
  expect(Array.from(spectro?.samples ?? [])).toEqual([30, -40, NaN, 60])
  expect(spectro?.samples.buffer).toBe(buffer)
})

it("decodes a spectrogram row beside a wave row, with and without a payload", () => {
  const wave = {
    label: "TW.NACB..BHZ",
    rate: 20,
    y_min: -1,
    y_max: 1,
    latency_s: null,
    mode: "columns",
    count: 1,
    coverage: [],
  }
  const grid = {
    k0: 10,
    dt: 0.5,
    cols: 2,
    bins: 2,
    f_max: 40,
    db_min: -20,
    db_max: 0,
    has_payload: true,
    freq_ticks: [
      { f: 10, label: "10" },
      { f: 40, label: "40" },
    ],
  }
  const spectro = {
    label: "TW.SSLB..BHZ",
    rate: 40,
    y_min: -20,
    y_max: 0,
    latency_s: 1.5,
    mode: "spectrogram",
    count: 2,
    coverage: [],
    grid,
  }
  const meta = {
    viewport: "main",
    now: 20,
    t0: 10,
    t1: 20,
    dt: 1,
    k0: 100,
    rows: [wave, spectro],
    ticks: [],
  }
  const loaded = decodeFrame(encodeFrame(meta, [1, 2, 10, 20, 30, 40]))
  expect(loaded.rows[0]?.mode).toBe("columns")
  expect(loaded.rows[0]?.grid).toBeUndefined()
  expect(Array.from(loaded.rows[0]?.samples ?? [])).toEqual([1, 2])
  expect(loaded.rows[1]?.mode).toBe("spectrogram")
  expect(loaded.rows[1]?.grid).toEqual({
    k0: 10,
    dt: 0.5,
    cols: 2,
    bins: 2,
    fMin: 0,
    fMax: 40,
    fNyq: 40,
    dbMin: -20,
    dbMax: 0,
    hasPayload: true,
    freqTicks: [
      { f: 10, label: "10" },
      { f: 40, label: "40" },
    ],
  })
  expect(Array.from(loaded.rows[1]?.samples ?? [])).toEqual([10, 20, 30, 40])

  const filtered = decodeFrame(
    encodeFrame(
      {
        ...meta,
        rows: [
          wave,
          {
            ...spectro,
            grid: { ...grid, f_min: 1, f_max: 10, f_nyq: 50 },
          },
        ],
      },
      [1, 2, 10, 20, 30, 40]
    )
  )
  expect(filtered.rows[1]?.grid?.fMin).toBe(1)
  expect(filtered.rows[1]?.grid?.fMax).toBe(10)
  expect(filtered.rows[1]?.grid?.fNyq).toBe(50)

  const withheld = decodeFrame(
    encodeFrame(
      {
        ...meta,
        rows: [wave, { ...spectro, count: 0, grid: { ...grid, has_payload: false } }],
      },
      [1, 2]
    )
  )
  expect(withheld.rows[0]?.mode).toBe("columns")
  expect(Array.from(withheld.rows[0]?.samples ?? [])).toEqual([1, 2])
  expect(withheld.rows[1]?.count).toBe(0)
  expect(withheld.rows[1]?.samples).toHaveLength(0)
  expect(withheld.rows[1]?.grid?.hasPayload).toBe(false)
  expect(withheld.rows[1]?.grid?.k0).toBe(10)
  expect(withheld.rows[1]?.grid?.freqTicks).toEqual([
    { f: 10, label: "10" },
    { f: 40, label: "40" },
  ])
})

it("decodes an xy row beside a wave row", () => {
  const wave = {
    label: "TW.NACB..BHZ",
    rate: 20,
    y_min: -1,
    y_max: 1,
    latency_s: null,
    mode: "columns",
    count: 1,
    coverage: [],
  }
  const xy = {
    label: "TW.NACB..BHZ",
    rate: 40,
    y_min: -40,
    y_max: 0,
    latency_s: null,
    mode: "xy",
    count: 2,
    coverage: [{ state: "held", t0: 0, t1: 10 }],
    picks: [{ phase: "P", time: 4, polarity: "up", weight: 1 }],
    xy: {
      kind: "spectra",
      x_min: 1,
      x_max: 100,
      y_min: -40,
      y_max: 0,
      x_log: true,
      x_label: "axis.frequency_hz",
      y_label: "axis.psd_acceleration",
      units: "acceleration",
      missing: ["TW.NACB..BHE"],
      t0: 12.5,
      t1: 19.5,
      channels: ["TW.NACB..BHZ"],
      filter: { kind: "highpass", low_hz: 1 },
      welch: { segment_s: 6.4, overlap: 0.5, segments: 17 },
      response: "removed",
      peak: [10, -12.5],
      references: [
        {
          name: "NLNM",
          points: [
            [1, -166.4],
            [10, -163.75],
          ],
        },
      ],
    },
  }
  const meta = {
    viewport: "main",
    now: 20,
    t0: 10,
    t1: 20,
    dt: 1,
    k0: 100,
    rows: [wave, xy],
    ticks: [],
  }
  const loaded = decodeFrame(encodeFrame(meta, [1, 2, 3, 4, 5, 6]))
  expect(loaded.rows[0]?.mode).toBe("columns")
  expect(loaded.rows[0]?.xy).toBeUndefined()
  expect(Array.from(loaded.rows[0]?.samples ?? [])).toEqual([1, 2])
  expect(loaded.rows[1]?.mode).toBe("xy")
  expect(loaded.rows[1]?.count).toBe(2)
  expect(Array.from(loaded.rows[1]?.samples ?? [])).toEqual([3, 4, 5, 6])
  expect(loaded.rows[1]?.xy).toEqual({
    kind: "spectra",
    xMin: 1,
    xMax: 100,
    yMin: -40,
    yMax: 0,
    xLog: true,
    xLabel: "axis.frequency_hz",
    yLabel: "axis.psd_acceleration",
    units: "acceleration",
    missing: ["TW.NACB..BHE"],
    t0: 12.5,
    t1: 19.5,
    channels: ["TW.NACB..BHZ"],
    filter: { kind: "highpass", low_hz: 1 },
    welch: { segmentS: 6.4, overlap: 0.5, segments: 17 },
    response: "removed",
    peak: [10, -12.5],
    references: [
      {
        name: "NLNM",
        points: [
          [1, -166.4],
          [10, -163.75],
        ],
      },
    ],
    event: null,
  })
  const axes = loaded.rows[1]?.xy
  expect(axes && Array.from(xyPayload(axes) ?? [])).toEqual([3, 4, 5, 6])
  expect(loaded.rows[1]?.picks).toEqual([
    { phase: "P", time: 4, polarity: "up", weight: 1 },
  ])

  const bare = decodeFrame(
    encodeFrame(
      {
        ...meta,
        rows: [
          wave,
          {
            ...xy,
            count: 0,
            xy: {
              kind: "particle",
              x_min: -1,
              x_max: 1,
              y_min: -1,
              y_max: 1,
              x_log: false,
              x_label: "axis.east_counts",
              y_label: "axis.north_counts",
              units: "counts",
              event: { back_azimuth_deg: 123.4, distance_km: 56.7 },
            },
          },
        ],
      },
      [1, 2]
    )
  )
  expect(Array.from(bare.rows[0]?.samples ?? [])).toEqual([1, 2])
  expect(bare.rows[1]?.count).toBe(0)
  expect(bare.rows[1]?.samples).toHaveLength(0)
  expect(bare.rows[1]?.xy?.kind).toBe("particle")
  expect(bare.rows[1]?.xy).toMatchObject({
    units: "counts",
    missing: [],
    t0: null,
    t1: null,
    channels: [],
    filter: null,
    welch: null,
    response: null,
    peak: null,
    references: [],
    event: { backAzimuthDeg: 123.4, distanceKm: 56.7 },
  })
})

it("decodes JSON byte-array and shared-buffer payloads from IPC fallbacks", () => {
  const buffer = alignedFixture()
  const byteArray = Array.from(new Uint8Array(buffer))
  const fromArray = decodeFrame(byteArray)
  expect(fromArray.viewport).toBe("main")
  expect(Array.from(fromArray.rows[0]?.samples ?? [])).toEqual([1, 2.5, -3, 4])

  if (typeof SharedArrayBuffer !== "undefined") {
    const shared = new SharedArrayBuffer(buffer.byteLength)
    const view = new Uint8Array(shared)
    view.set(new Uint8Array(buffer))
    const fromShared = decodeFrame(view)
    expect(fromShared.viewport).toBe("main")
    expect(Array.from(fromShared.rows[0]?.samples ?? [])).toEqual([
      1, 2.5, -3, 4,
    ])
  }
})
