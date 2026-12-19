import { expect, it } from "vitest"

import { isQcFault, type EventView, type Station } from "@/engine/client.ts"
import { LIVE_CHANNEL_GRACE_S } from "@/engine/session.ts"
import type { WaveRow } from "@/state/workspace.ts"
import {
  CHANNEL_STATUS_META,
  CHANNEL_STATUS_ORDER,
  channelStatusLevel,
  commonKind,
  componentRank,
  distanceKm,
  epicentreOf,
  evaluateChannelStatus,
  labelCaption,
  metadataListsVerticalOnly,
  ROW_MIN_PX,
  rowAtY,
  rowCoverageFlags,
  rowLayout,
  sameOrder,
  sortRows,
  stoppedForS,
  visibleRange,
} from "./rows.ts"

function rows(...nslcs: string[]): WaveRow[] {
  return nslcs.map((nslc) => ({ nslc, kind: "wave" }))
}

it("shares the height between rows until a row would be under 48 px", () => {
  expect(ROW_MIN_PX).toBe(48)
  expect(rowLayout(8, 520)).toEqual({
    rowPx: 65,
    contentPx: 520,
    scrolls: false,
  })
  expect(rowLayout(10, 480)).toEqual({
    rowPx: 48,
    contentPx: 480,
    scrolls: false,
  })
  expect(rowLayout(11, 480)).toEqual({
    rowPx: 48,
    contentPx: 528,
    scrolls: true,
  })
  expect(rowLayout(30, 500)).toEqual({
    rowPx: 48,
    contentPx: 1440,
    scrolls: true,
  })
  expect(rowLayout(0, 500)).toEqual({ rowPx: 48, contentPx: 0, scrolls: false })
  expect(rowLayout(4, 0).contentPx).toBe(0)
})

it("applies fixed channel row heights with clamping and scrolling", () => {
  expect(rowLayout(4, 500, { fixedPx: 160 })).toEqual({
    rowPx: 160,
    contentPx: 640,
    scrolls: true,
  })
  expect(rowLayout(2, 500, { fixedPx: 120 })).toEqual({
    rowPx: 120,
    contentPx: 240,
    scrolls: false,
  })
  expect(rowLayout(3, 500, { fixedPx: 20 })).toEqual({
    rowPx: 48,
    contentPx: 144,
    scrolls: false,
  })
  expect(rowLayout(3, 500, { fixedPx: 999 })).toEqual({
    rowPx: 360,
    contentPx: 1080,
    scrolls: true,
  })
  expect(rowLayout(8, 520, { fixedPx: null })).toEqual({
    rowPx: 65,
    contentPx: 520,
    scrolls: false,
  })
})

it("finds the row under a height and the rows in view", () => {
  expect(rowAtY(0, 48, 3)).toBe(0)
  expect(rowAtY(47.9, 48, 3)).toBe(0)
  expect(rowAtY(48, 48, 3)).toBe(1)
  expect(rowAtY(143.9, 48, 3)).toBe(2)
  expect(rowAtY(144, 48, 3)).toBeNull()
  expect(rowAtY(-1, 48, 3)).toBeNull()
  expect(rowAtY(10, 0, 3)).toBeNull()
  // 30 rows of 48 px in a 500 px viewport scrolled by 100 px: rows 2..12.
  expect(visibleRange(100, 500, 48, 30)).toEqual({ first: 2, last: 12 })
  expect(visibleRange(0, 520, 65, 8)).toEqual({ first: 0, last: 7 })
  expect(visibleRange(1000, 500, 48, 30)).toEqual({ first: 20, last: 29 })
  expect(visibleRange(0, 500, 48, 0)).toEqual({ first: 0, last: -1 })
})

it("reports the view type the selected rows share", () => {
  const list: WaveRow[] = [
    { nslc: "TW.A..BHZ", kind: "wave" },
    { nslc: "TW.B..BHZ", kind: "wave" },
    { nslc: "TW.C..BHZ", kind: "spectrogram" },
  ]
  expect(commonKind(list, [])).toBeNull()
  expect(commonKind(list, ["TW.A..BHZ", "TW.B..BHZ"])).toBe("wave")
  expect(commonKind(list, ["TW.C..BHZ"])).toBe("spectrogram")
  expect(commonKind(list, ["TW.A..BHZ", "TW.C..BHZ"])).toBe("mixed")
  expect(commonKind(list, ["TW.GONE..BHZ"])).toBeNull()
})

const stations: Station[] = [
  {
    id: { net: "TW", sta: "NACB" },
    name: "",
    lat: 24.173,
    lon: 121.595,
    channels: [],
  },
  {
    id: { net: "TW", sta: "KMNB" },
    name: "",
    lat: 24.464,
    lon: 118.388,
    channels: [],
  },
  {
    id: { net: "TW", sta: "YULB" },
    name: "",
    lat: 23.392,
    lon: 121.298,
    channels: [],
  },
  {
    id: { net: "IU", sta: "TATO" },
    name: "",
    lat: 24.975,
    lon: 121.497,
    channels: [],
  },
  { id: { net: "TW", sta: "NOPOS" }, name: "", channels: [] },
]

it("sorts by station code with components Z, N, E", () => {
  const list = rows(
    "TW.YULB..BHE",
    "TW.KMNB..BHZ",
    "TW.YULB..BHZ",
    "IU.TATO.00.BHZ",
    "TW.YULB..BHN"
  )
  expect(
    sortRows(list, "station", { stations, epicentre: null, picks: [] }).map(
      (row) => row.nslc
    )
  ).toEqual([
    "TW.KMNB..BHZ",
    "IU.TATO.00.BHZ",
    "TW.YULB..BHZ",
    "TW.YULB..BHN",
    "TW.YULB..BHE",
  ])
  expect(componentRank("BHZ")).toBe(0)
  expect(componentRank("BH1")).toBe(1)
  expect(componentRank("HHE")).toBe(2)
  expect(componentRank("BHX")).toBe(3)
})

it("sorts by epicentral distance, unknown positions last", () => {
  const list = rows(
    "TW.KMNB..BHZ",
    "TW.NOPOS..BHZ",
    "IU.TATO.00.BHZ",
    "TW.NACB..BHN",
    "TW.NACB..BHZ",
    "TW.YULB..BHZ"
  )
  const hualien = { lat: 23.95, lon: 121.6 }
  expect(
    sortRows(list, "distance", { stations, epicentre: hualien, picks: [] }).map(
      (row) => row.nslc
    )
  ).toEqual([
    "TW.NACB..BHZ",
    "TW.NACB..BHN",
    "TW.YULB..BHZ",
    "IU.TATO.00.BHZ",
    "TW.KMNB..BHZ",
    "TW.NOPOS..BHZ",
  ])
  // Without an epicentre every distance is unknown: station-code order.
  expect(
    sortRows(list, "distance", { stations, epicentre: null, picks: [] }).map(
      (row) => row.nslc
    )
  ).toEqual(
    sortRows(list, "station", { stations, epicentre: null, picks: [] }).map(
      (row) => row.nslc
    )
  )
  expect(distanceKm({ lat: 0, lon: 0 }, { lat: 0, lon: 1 })).toBeCloseTo(
    111.19,
    1
  )
  expect(distanceKm(hualien, hualien)).toBe(0)
})

it("sorts by the station's first P, stations without P last", () => {
  const list = rows(
    "TW.KMNB..BHZ",
    "TW.YULB..BHZ",
    "TW.NACB..BHZ",
    "TW.NACB..BHE"
  )
  const picks = [
    { nslc: "TW.YULB..BHZ", phase: "P", time: 105 },
    { nslc: "TW.NACB..BHN", phase: "P", time: 101 },
    { nslc: "TW.NACB..BHZ", phase: "S", time: 99 },
    { nslc: "TW.YULB..BHZ", phase: "P", time: 104 },
  ]
  expect(
    sortRows(list, "p_time", { stations, epicentre: null, picks }).map(
      (row) => row.nslc
    )
  ).toEqual(["TW.NACB..BHZ", "TW.NACB..BHE", "TW.YULB..BHZ", "TW.KMNB..BHZ"])
  const same = rows("TW.A..BHZ")
  expect(sameOrder(same, [...same])).toBe(true)
  expect(sameOrder(same, rows("TW.A..BHZ"))).toBe(false)
})

it("takes the epicentre from the origin, else the catalogue reference", () => {
  const base = { origin: null, reference: null } as unknown as EventView
  expect(epicentreOf(null)).toBeNull()
  expect(epicentreOf(base)).toBeNull()
  const reference = {
    ...base,
    reference: {
      catalog_id: "x",
      time: 0,
      lat: 23.9,
      lon: 121.6,
      depth_km: 10,
      magnitude: 4,
      mag_type: "mb",
      place: "",
    },
  } as EventView
  expect(epicentreOf(reference)).toEqual({ lat: 23.9, lon: 121.6 })
  const located = {
    ...reference,
    origin: { lat: 24.0, lon: 121.7 },
  } as unknown as EventView
  expect(epicentreOf(located)).toEqual({ lat: 24.0, lon: 121.7 })
  const unlocated = {
    ...reference,
    origin: { lat: null, lon: null },
  } as unknown as EventView
  expect(epicentreOf(unlocated)).toEqual({ lat: 23.9, lon: 121.6 })
})

it("moves the most severe caption that does not fit to the label", () => {
  expect(labelCaption([])).toBeNull()
  expect(labelCaption([{ caption: "empty", fits: true }])).toBeNull()
  expect(
    labelCaption([
      { caption: "loading", fits: false },
      { caption: "empty", fits: false },
      { caption: "failed", fits: true },
    ])
  ).toBe("empty")
  expect(
    labelCaption([
      { caption: "failed", fits: false },
      { caption: "empty", fits: false },
    ])
  ).toBe("failed")
})

it("classifies live and manual row indicator states", () => {
  const noCoords: Station = {
    id: { net: "ET", sta: "X01" },
    name: "X01",
    channels: [{ loc: "", cha: "SHZ" }],
  }
  const full3cNoResp: Station = {
    id: { net: "ET", sta: "NAN1" },
    name: "NAN1",
    lat: 23.9,
    lon: 120.9,
    channels: [
      { loc: "", cha: "SHZ" },
      { loc: "", cha: "SHN" },
      { loc: "", cha: "SHE" },
    ],
  }
  const full3cCalibrated: Station = {
    id: { net: "IU", sta: "TATO" },
    name: "Taipei",
    lat: 24.97,
    lon: 121.5,
    channels: [
      { loc: "00", cha: "BHZ", sensitivity: 6e8 },
      { loc: "00", cha: "BH1", sensitivity: 6e8 },
      { loc: "00", cha: "BH2", sensitivity: 6e8 },
    ],
  }
  const liveAll = new Set([
    "ET.NAN1..SHZ",
    "ET.NAN1..SHN",
    "ET.NAN1..SHE",
    "IU.TATO.00.BHZ",
    "IU.TATO.00.BH1",
    "IU.TATO.00.BH2",
  ])
  const liveOnlyZ = new Set(["IU.TATO.00.BHZ"])

  const base = {
    qcReason: null,
    rate: 100,
    noData: false,
    hasGaps: false,
    latencyS: 5,
  }

  // 1. QC anomaly beats everything.
  expect(
    evaluateChannelStatus({
      ...base,
      mode: "live",
      station: full3cCalibrated,
      nslc: "IU.TATO.00.BHZ",
      liveChannels: liveAll,
      qcReason: "baseline_drift",
    }).primary
  ).toBe("anomaly")

  // 2. Missing geographic info -> no_location in both modes.
  expect(
    evaluateChannelStatus({
      ...base,
      mode: "live",
      station: noCoords,
      nslc: "ET.X01..SHZ",
      liveChannels: liveAll,
    }).primary
  ).toBe("no_location")
  expect(
    evaluateChannelStatus({
      ...base,
      mode: "manual",
      station: noCoords,
      nslc: "ET.X01..SHZ",
      liveChannels: null,
    }).primary
  ).toBe("no_location")

  // 3. No waveform data.
  expect(
    evaluateChannelStatus({
      ...base,
      mode: "manual",
      station: full3cCalibrated,
      nslc: "IU.TATO.00.BHZ",
      liveChannels: null,
      noData: true,
    }).primary
  ).toBe("no_data")

  // 4. Incomplete data (gaps only; live latency without gaps is still ready).
  expect(
    evaluateChannelStatus({
      ...base,
      mode: "live",
      station: full3cCalibrated,
      nslc: "IU.TATO.00.BHZ",
      liveChannels: liveAll,
      latencyS: 75,
    }).primary
  ).toBe("ready")
  expect(
    evaluateChannelStatus({
      ...base,
      mode: "manual",
      station: full3cCalibrated,
      nslc: "IU.TATO.00.BHZ",
      liveChannels: null,
      hasGaps: true,
    }).primary
  ).toBe("incomplete_data")

  // 5. Missing channels (both live and manual check 3-C completeness).
  expect(
    evaluateChannelStatus({
      ...base,
      mode: "live",
      station: full3cCalibrated,
      nslc: "IU.TATO.00.BHZ",
      liveChannels: liveOnlyZ,
    }).primary
  ).toBe("missing_channels")

  // 5b. An instrument listed as a vertical alone (the stations 加入全球測站
  // adds: 00 BHZ and 10 BHZ) misses nothing: a neutral state, said after
  // any real issue. Listed horizontals that are not held still warn (5.),
  // and without metadata the sibling channels cannot tell.
  const verticals: Station = {
    ...full3cCalibrated,
    channels: full3cCalibrated.channels
      .filter((ch) => ch.cha.endsWith("Z"))
      .flatMap((ch) => [ch, { ...ch, loc: "10" }]),
  }
  for (const nslc of ["IU.TATO.00.BHZ", "IU.TATO.10.BHZ"]) {
    for (const mode of ["live", "manual"] as const) {
      const status = evaluateChannelStatus({
        ...base,
        mode,
        station: verticals,
        nslc,
        liveChannels: mode === "live" ? new Set([nslc]) : null,
      })
      expect(status).toMatchObject({
        primary: "vertical_only",
        issues: ["vertical_only"],
      })
      expect(channelStatusLevel(status.primary)).toBe("none")
    }
  }
  expect(
    evaluateChannelStatus({
      ...base,
      mode: "manual",
      station: verticals,
      nslc: "IU.TATO.00.BHZ",
      liveChannels: null,
      rate: 1,
    }).issues
  ).toEqual(["low_sample_rate", "vertical_only"])
  expect(metadataListsVerticalOnly(verticals, "IU.TATO.00.BHZ")).toBe(true)
  expect(metadataListsVerticalOnly(full3cCalibrated, "IU.TATO.00.BHZ")).toBe(
    false
  )
  expect(metadataListsVerticalOnly(undefined, "IU.TATO.00.BHZ")).toBe(false)
  expect(
    evaluateChannelStatus({
      ...base,
      mode: "manual",
      station: { ...verticals, channels: [] },
      nslc: "IU.TATO.00.BHZ",
      liveChannels: null,
      siblingChannels: ["00.BHZ"],
    }).primary
  ).toBe("missing_channels")

  // 6. Missing response (unified in both live & manual modes!).
  expect(
    evaluateChannelStatus({
      ...base,
      mode: "live",
      station: full3cNoResp,
      nslc: "ET.NAN1..SHZ",
      liveChannels: liveAll,
    }).primary
  ).toBe("missing_response")
  expect(
    evaluateChannelStatus({
      ...base,
      mode: "manual",
      station: full3cNoResp,
      nslc: "ET.NAN1..SHZ",
      liveChannels: null,
    }).primary
  ).toBe("missing_response")

  // 7. Low sample rate (< 20 Hz).
  expect(
    evaluateChannelStatus({
      ...base,
      mode: "manual",
      station: full3cCalibrated,
      nslc: "IU.TATO.00.BHZ",
      liveChannels: null,
      rate: 1,
    }).primary
  ).toBe("low_sample_rate")

  // 8. Fully ready in both live and manual modes.
  expect(
    evaluateChannelStatus({
      ...base,
      mode: "live",
      station: full3cCalibrated,
      nslc: "IU.TATO.00.BHZ",
      liveChannels: liveAll,
    })
  ).toMatchObject({ primary: "ready", issues: [] })
  expect(
    evaluateChannelStatus({
      ...base,
      mode: "manual",
      station: full3cCalibrated,
      nslc: "IU.TATO.00.BHZ",
      liveChannels: null,
    })
  ).toMatchObject({ primary: "ready", issues: [] })

  // Multiple simultaneous issues are all captured in priority order.
  expect(
    evaluateChannelStatus({
      ...base,
      mode: "live",
      station: full3cNoResp,
      nslc: "ET.NAN1..SHZ",
      liveChannels: new Set(["ET.NAN1..SHZ"]),
      hasGaps: true,
      rate: 10,
    }).issues
  ).toEqual([
    "incomplete_data",
    "missing_channels",
    "missing_response",
    "low_sample_rate",
  ])

  // Coverage helper distinguishes continuous live tail vs gap vs no data.
  expect(
    rowCoverageFlags(
      {
        coverage: [
          { state: "held", t0: 0, t1: 590 },
          { state: "awaiting", t0: 590, t1: 600 },
        ],
        count: 500,
        rate: 20,
      },
      false
    )
  ).toEqual({ noData: false, hasGaps: false })
  expect(
    rowCoverageFlags(
      {
        coverage: [
          { state: "held", t0: 0, t1: 200 },
          { state: "empty", t0: 200, t1: 260 },
          { state: "held", t0: 260, t1: 600 },
        ],
        count: 500,
        rate: 20,
      },
      false
    )
  ).toEqual({ noData: false, hasGaps: true })
  // A triggered record inside a wider window: before its first sample and
  // after its last are outside the record, not gaps.
  expect(
    rowCoverageFlags(
      {
        coverage: [
          { state: "empty", t0: 0, t1: 40 },
          { state: "held", t0: 40, t1: 400 },
          { state: "unknown", t0: 400, t1: 510 },
        ],
        count: 36000,
        rate: 100,
      },
      false
    )
  ).toEqual({ noData: false, hasGaps: false })
  expect(
    rowCoverageFlags(
      {
        coverage: [
          { state: "empty", t0: 0, t1: 40 },
          { state: "held", t0: 40, t1: 200 },
          { state: "loading", t0: 200, t1: 260 },
          { state: "held", t0: 260, t1: 400 },
        ],
        count: 30000,
        rate: 100,
      },
      false
    )
  ).toEqual({ noData: false, hasGaps: true })
  expect(
    rowCoverageFlags(
      {
        coverage: [{ state: "awaiting", t0: 0, t1: 600 }],
        count: 0,
        rate: 0,
      },
      false
    )
  ).toEqual({ noData: true, hasGaps: false })
})

it("teleseismic QC is a warning ranked after anomaly, not an anomaly", () => {
  expect(CHANNEL_STATUS_ORDER.slice(0, 3)).toEqual([
    "anomaly",
    "teleseismic",
    "no_location",
  ])
  expect(channelStatusLevel("teleseismic")).toBe("warn")
  expect(CHANNEL_STATUS_META.teleseismic.textClass).toBe("text-warn")
  const tato: Station = {
    id: { net: "IU", sta: "TATO" },
    name: "Taipei",
    lat: 24.97,
    lon: 121.5,
    channels: [
      { loc: "00", cha: "BHZ", sensitivity: 6e8 },
      { loc: "00", cha: "BH1", sensitivity: 6e8 },
      { loc: "00", cha: "BH2", sensitivity: 6e8 },
    ],
  }
  const input = {
    mode: "live",
    station: tato,
    nslc: "IU.TATO.00.BHZ",
    liveChannels: new Set([
      "IU.TATO.00.BHZ",
      "IU.TATO.00.BH1",
      "IU.TATO.00.BH2",
    ]),
    qcReason: "teleseismic",
    rate: 20,
    noData: false,
    hasGaps: false,
    latencyS: 5,
  }
  // A healthy channel recording a distant earthquake.
  expect(evaluateChannelStatus(input)).toMatchObject({
    primary: "teleseismic",
    issues: ["teleseismic"],
    qcReason: "teleseismic",
  })
  // It comes before the other warnings, never alongside "anomaly".
  const gappy = evaluateChannelStatus({
    ...input,
    hasGaps: true,
    station: { ...tato, lat: Number.NaN },
  })
  expect(gappy.primary).toBe("teleseismic")
  expect(gappy.issues).toEqual([
    "teleseismic",
    "no_location",
    "incomplete_data",
  ])
  // Every other reason is a fault.
  for (const reason of ["dead_channel", "clipped", "baseline_drift"]) {
    expect(
      evaluateChannelStatus({ ...input, qcReason: reason }).issues
    ).toEqual(["anomaly"])
  }
  expect(evaluateChannelStatus({ ...input, qcReason: null }).primary).toBe(
    "ready"
  )
  expect(
    [null, undefined, "", "teleseismic", "dead_channel", "baseline_drift"].map(
      isQcFault
    )
  ).toEqual([false, false, false, false, true, true])
})

it("a live row's data has stopped only past the live grace window", () => {
  expect(LIVE_CHANNEL_GRACE_S).toBe(180)
  // Ordinary SeedLink latency (the recorded TW rows run 46-75 s) is not a stop.
  expect(stoppedForS(1.5)).toBeNull()
  expect(stoppedForS(75.2)).toBeNull()
  expect(stoppedForS(180)).toBeNull()
  expect(stoppedForS(180.4)).toBe(180)
  expect(stoppedForS(241.6)).toBe(242)
  expect(stoppedForS(3600)).toBe(3600)
  // No data, or a value that is not a number, says nothing.
  expect(stoppedForS(null)).toBeNull()
  expect(stoppedForS(Number.NaN)).toBeNull()
  expect(stoppedForS(Number.POSITIVE_INFINITY)).toBeNull()
})
