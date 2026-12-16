import { describe, expect, it } from "vitest"

import {
  emptyEventView,
  type EventView,
  type PickItem,
} from "@/engine/client.ts"
import {
  arrivalRows,
  autoPickCommand,
  disabledReason,
  hasStationTerms,
  headerChip,
  holds,
  isFailure,
  isManual,
  magnitudeSummary,
  messagePlace,
  modelChoices,
  modelLabel,
  nextPolarity,
  nextWeight,
  originSummary,
  pickRows,
  pickSummary,
  polarityGlyph,
  rowForPick,
  runningSection,
  staleBanners,
  suggestedAction,
} from "./panel.ts"

const t = (key: string) =>
  ({
    "inspector.result_picks": "{picks} picks · {stations} stations",
    "inspector.result_origin": "{lat} N {lon} E · {depth} km deep",
    "event.need_picks": "needs {picks} on {stations}",
    "event.busy": "wait",
    "event.autopick_no_rows": "add rows",
  })[key] ?? key

const busy = { key: "event.busy", args: {} }
const needPicks = {
  key: "event.need_picks",
  args: { picks: "2", stations: "1" },
}
const locateFirst = { key: "event.locate_first", args: {} }

function pick(
  nslc: string,
  phase: string,
  time: number,
  extra: Partial<PickItem> = {}
): PickItem {
  return {
    id: `${nslc}|${phase}|${time}`,
    event_id: "e1",
    nslc,
    phase,
    time,
    uncertainty: null,
    weight: 0,
    polarity: "unknown",
    source: "Manual",
    method: "manual",
    probability: null,
    ...extra,
  }
}

type Origin = NonNullable<EventView["origin"]>

function origin(extra: Partial<Origin> = {}): Origin {
  return {
    time: 1000,
    lat: 23.952,
    lon: 121.604,
    depth_km: 14.6,
    rms: 0.14,
    erh_km: 1.8,
    erz_km: 2.6,
    gap_deg: 142,
    dmin_km: 12,
    quality: "B",
    quality_fit: "A",
    quality_geometry: "B",
    n_stations: 4,
    n_p: 4,
    n_s: 2,
    velocity_model: "taiwan_h14_1d",
    unreliable: false,
    arrivals: [],
    ...extra,
  }
}

const magnitude = { mag_type: "ML", value: 4.52, uncertainty: 0.2, n_used: 5 }

function event(extra: Partial<EventView> = {}): EventView {
  return emptyEventView({
    prerequisites: {
      locate: needPicks,
      autopick: null,
      magnitudes: locateFirst,
    },
    ...extra,
  })
}

const located = {
  picks: [pick("TW.NACB..BHZ", "P", 1003)],
  origin: origin(),
  prerequisites: { locate: null, autopick: null, magnitudes: null },
}

describe("suggested next action", () => {
  it("suggests auto-pick while there are no picks", () => {
    expect(suggestedAction(event())).toBe("autopick")
    expect(
      suggestedAction(
        event({
          prerequisites: {
            locate: needPicks,
            autopick: busy,
            magnitudes: busy,
          },
        })
      )
    ).toBe("autopick")
    expect(
      suggestedAction(
        event({
          prerequisites: {
            locate: needPicks,
            autopick: { key: "event.no_channels", args: {} },
            magnitudes: locateFirst,
          },
        })
      )
    ).toBeNull()
  })

  it("suggests locate when it can run and there is no origin or it is stale", () => {
    const picks = [pick("TW.NACB..BHZ", "P", 1003)]
    expect(suggestedAction(event({ picks }))).toBeNull()
    expect(
      suggestedAction(
        event({
          picks,
          prerequisites: {
            locate: null,
            autopick: null,
            magnitudes: locateFirst,
          },
        })
      )
    ).toBe("locate")
    expect(suggestedAction(event({ ...located, origin_stale: true }))).toBe(
      "locate"
    )
    expect(
      suggestedAction(
        event({
          ...located,
          origin_stale: true,
          prerequisites: { locate: busy, autopick: busy, magnitudes: busy },
        })
      )
    ).toBe("locate")
  })

  it("suggests magnitudes after a location until they exist and are current", () => {
    expect(suggestedAction(event(located))).toBe("magnitude")
    expect(
      suggestedAction(event({ ...located, magnitudes: [magnitude] }))
    ).toBeNull()
    expect(
      suggestedAction(
        event({ ...located, magnitudes: [magnitude], magnitudes_stale: true })
      )
    ).toBe("magnitude")
    expect(
      suggestedAction(
        event({
          ...located,
          prerequisites: {
            locate: null,
            autopick: null,
            magnitudes: locateFirst,
          },
        })
      )
    ).toBeNull()
  })

  it("prefers relocating over magnitudes when the origin is stale", () => {
    expect(
      suggestedAction(
        event({
          ...located,
          origin_stale: true,
          magnitudes: [magnitude],
          magnitudes_stale: true,
        })
      )
    ).toBe("locate")
    // Locate blocked (too few picks left): magnitudes on the kept origin.
    expect(
      suggestedAction(
        event({
          ...located,
          origin_stale: true,
          prerequisites: {
            locate: needPicks,
            autopick: null,
            magnitudes: null,
          },
        })
      )
    ).toBe("magnitude")
  })

  it("treats only a missing or busy prerequisite as holding", () => {
    expect(holds(null)).toBe(true)
    expect(holds(busy)).toBe(true)
    expect(holds(needPicks)).toBe(false)
  })
})

it("maps the pending job to its section", () => {
  expect(runningSection(null)).toBeNull()
  expect(runningSection("loading")).toBe("picks")
  expect(runningSection("picking")).toBe("picks")
  expect(runningSection("locating")).toBe("locate")
  expect(runningSection("magnitudes")).toBe("magnitude")
  expect(runningSection("model")).toBeNull()
})

describe("header chip", () => {
  it("says empty, unsaved with a dot, or saved with the file name", () => {
    expect(headerChip(null)).toEqual({ state: "empty", name: null })
    expect(headerChip(event())).toEqual({ state: "empty", name: null })
    expect(headerChip(event({ dirty: true }))).toEqual({
      state: "dirty",
      name: null,
    })
    expect(
      headerChip(
        event({
          dirty: true,
          path: "a.json",
          picks: [pick("TW.A..BHZ", "P", 1)],
        })
      )
    ).toEqual({ state: "dirty", name: "a.json" })
    expect(headerChip(event({ path: "a.json" }))).toEqual({
      state: "saved",
      name: "a.json",
    })
    expect(headerChip(event({ picks: [pick("TW.A..BHZ", "P", 1)] }))).toEqual({
      state: "clean",
      name: null,
    })
  })
})

describe("section summaries", () => {
  it("counts picks and stations", () => {
    expect(
      pickSummary(
        [
          pick("TW.NACB..BHZ", "P", 1),
          pick("TW.NACB..BHN", "S", 2),
          pick("IU.TATO.00.BHZ", "P", 3),
        ],
        t
      )
    ).toBe("3 picks · 2 stations")
    expect(pickSummary([], t)).toBe("0 picks · 0 stations")
  })

  it("summarises the origin with its quality, or a dash", () => {
    expect(originSummary(origin(), t)).toBe(
      "23.95 N 121.60 E · 14.6 km deep · B"
    )
    expect(originSummary(origin({ quality: "", depth_km: null }), t)).toBe(
      "23.95 N 121.60 E · — km deep"
    )
    expect(originSummary(null, t)).toBe("—")
  })

  it("summarises the preferred magnitude, or a dash", () => {
    expect(
      magnitudeSummary([
        { mag_type: "Mw", value: 4.31, uncertainty: null, n_used: 3 },
        magnitude,
      ])
    ).toBe("ML 4.5")
    expect(magnitudeSummary([])).toBe("—")
    expect(magnitudeSummary([{ ...magnitude, value: null }])).toBe("—")
  })
})

it("shows a stale banner only for a result that exists", () => {
  expect(
    staleBanners(event({ origin_stale: true, magnitudes_stale: true }))
  ).toEqual({
    origin: false,
    magnitudes: false,
  })
  expect(
    staleBanners(
      event({ origin: origin(), origin_stale: true, magnitudes: [magnitude] })
    )
  ).toEqual({ origin: true, magnitudes: false })
  expect(
    staleBanners(
      event({
        origin: origin(),
        magnitudes: [magnitude],
        magnitudes_stale: true,
      })
    )
  ).toEqual({ origin: false, magnitudes: true })
})

describe("messages", () => {
  it("puts a message under the section it concerns", () => {
    expect(messagePlace("event.saved", "picks")).toBe("header")
    expect(messagePlace("event.exported", "locate")).toBe("header")
    expect(messagePlace("event.open_failed", "locate")).toBe("header")
    expect(messagePlace("event.auto_result", "locate")).toBe("picks")
    expect(messagePlace("event.no_earthquake", "magnitude")).toBe("picks")
    expect(messagePlace("event.auto_result_missing", "locate")).toBe("picks")
    expect(messagePlace("event.no_earthquake_missing", "header")).toBe("picks")
    expect(messagePlace("event.fallback_1d", "picks")).toBe("locate")
    expect(messagePlace("event.no_magnitude", "picks")).toBe("magnitude")
    expect(messagePlace("event.no_such_event", "picks")).toBe("events")
    expect(messagePlace("event.no_such_pick", "locate")).toBe("picks")
    expect(messagePlace("event.error", "locate")).toBe("locate")
    expect(messagePlace("event.cancelled", "magnitude")).toBe("magnitude")
  })

  it("marks failures", () => {
    expect(isFailure("event.error")).toBe(true)
    expect(isFailure("event.save_failed")).toBe(true)
    expect(isFailure("event.no_magnitude")).toBe(true)
    expect(isFailure("event.no_such_event")).toBe(true)
    expect(isFailure("event.no_such_pick")).toBe(true)
    expect(isFailure("event.auto_result")).toBe(false)
    expect(isFailure("event.saved")).toBe(false)
  })

  it("gives the disabled reason: busy elsewhere, the prerequisite, else local", () => {
    expect(disabledReason("locate", null, needPicks, t)).toBe("needs 2 on 1")
    expect(disabledReason("locate", null, null, t)).toBeNull()
    expect(disabledReason("locate", "picking", busy, t)).toBe("wait")
    expect(disabledReason("picks", "picking", busy, t)).toBeNull()
    expect(disabledReason("locate", null, busy, t)).toBeNull()
    expect(
      disabledReason("picks", null, null, t, {
        key: "event.autopick_no_rows",
        args: {},
      })
    ).toBe("add rows")
  })
})

describe("pick table", () => {
  it("cycles polarity ▲ ▼ ? and weight 0–4", () => {
    expect(nextPolarity("up")).toBe("Down")
    expect(nextPolarity("Down")).toBe("Unknown")
    expect(nextPolarity("unknown")).toBe("Up")
    expect(nextPolarity("")).toBe("Up")
    expect(polarityGlyph("up")).toBe("▲")
    expect(polarityGlyph("down")).toBe("▼")
    expect(polarityGlyph("unknown")).toBe("?")
    expect([0, 1, 2, 3, 4].map(nextWeight)).toEqual([1, 2, 3, 4, 0])
    expect(nextWeight(Number.NaN)).toBe(1)
  })

  it("groups picks by station in first-pick order with residuals from the origin", () => {
    const picks = [
      pick("TW.YULB..BHZ", "S", 1020),
      pick("TW.NACB..BHN", "S", 1012, { polarity: "Down" }),
      pick("TW.YULB..BHZ", "P", 1008),
      pick("TW.NACB..BHZ", "P", 1004, {
        id: "p9",
        weight: 2,
        polarity: "up",
        source: "Automatic",
        method: "PhaseNet",
        probability: 0.93,
      }),
    ]
    const rows = pickRows(
      event({
        picks,
        origin: origin({
          arrivals: [
            {
              nslc: "TW.NACB..BHZ",
              phase: "P",
              distance_km: 25,
              azimuth: 10,
              residual: 0.21,
              weight: 1,
              used: true,
            },
            {
              nslc: "TW.YULB..BHZ",
              phase: "S",
              distance_km: 60,
              azimuth: 190,
              residual: -0.3,
              weight: 0.5,
              used: true,
            },
          ],
        }),
      })
    )
    expect(
      rows.map((row) => `${row.code}${row.component} ${row.phase}`)
    ).toEqual(["NACBZ P", "NACBN S", "YULBZ P", "YULBZ S"])
    expect(rows[0]).toMatchObject({
      id: "p9",
      station: "TW.NACB",
      polarity: "up",
      weight: 2,
      residual: 0.21,
      source: "Automatic",
      method: "PhaseNet",
      probability: 0.93,
    })
    expect(rows[1]?.polarity).toBe("down")
    expect(rows[1]?.residual).toBeNull()
    expect(rows[3]?.residual).toBe(-0.3)
  })

  it("reads the pick source in either case", () => {
    expect(isManual({ source: "Manual" })).toBe(true)
    expect(isManual({ source: "manual" })).toBe(true)
    expect(isManual({ source: "Automatic" })).toBe(false)
  })

  it("finds the wave row of a pick: its channel, else its station, else none", () => {
    const rows = ["TW.NACB..BHZ", "TW.YULB..BHZ"]
    expect(rowForPick(rows, "TW.NACB..BHZ")).toBe("TW.NACB..BHZ")
    expect(rowForPick(rows, "TW.YULB..BHN")).toBe("TW.YULB..BHZ")
    expect(rowForPick(rows, "TW.SSLB..BHZ")).toBeNull()
  })
})

it("orders arrivals by distance and takes their time from the pick", () => {
  const rows = arrivalRows(
    event({
      picks: [
        pick("TW.NACB..BHZ", "P", 1004.25),
        pick("TW.YULB..BHZ", "P", 1008),
      ],
      origin: origin({
        arrivals: [
          {
            nslc: "TW.YULB..BHZ",
            phase: "P",
            distance_km: 60,
            azimuth: 190,
            residual: 0.1,
            weight: 1,
            used: true,
          },
          {
            nslc: "TW.KMNB..BHZ",
            phase: "S",
            distance_km: null,
            azimuth: null,
            residual: null,
            weight: null,
            used: false,
          },
          {
            nslc: "TW.NACB..BHZ",
            phase: "P",
            distance_km: 25,
            azimuth: 10,
            residual: 0.2,
            weight: 1,
            used: true,
          },
        ],
      }),
    })
  )
  expect(rows.map((row) => [row.code, row.time])).toEqual([
    ["NACB", 1004.25],
    ["YULB", 1008],
    ["KMNB", null],
  ])
  expect(rows[2]?.used).toBe(false)
})

describe("auto-pick command", () => {
  const rows = [
    { nslc: "TW.NACB..BHZ" },
    { nslc: "IU.TATO.00.BHZ" },
    { nslc: "bad" },
  ]

  it("sends the rows on screen and a live window resolved with the engine now", () => {
    expect(
      autoPickCommand(
        { rows, window: { kind: "live", span_s: 120 } },
        "phasenet",
        5000
      )
    ).toEqual({
      cmd: {
        type: "auto_pick",
        method: "phasenet",
        channels: [
          { net: "TW", sta: "NACB", loc: "", cha: "BHZ" },
          { net: "IU", sta: "TATO", loc: "00", cha: "BHZ" },
        ],
        t0: 4880,
        t1: 5000,
      },
    })
  })

  it("keeps a fixed window as it is, without needing a clock", () => {
    const result = autoPickCommand(
      { rows, window: { kind: "fixed", t0: 100, t1: 280 } },
      "sta_lta",
      Number.NaN
    )
    expect(result).toMatchObject({
      cmd: { method: "sta_lta", t0: 100, t1: 280 },
    })
  })

  it("says why it cannot run", () => {
    expect(
      autoPickCommand(
        { rows: [], window: { kind: "fixed", t0: 0, t1: 1 } },
        "phasenet",
        0
      )
    ).toEqual({ reason: { key: "event.autopick_no_rows", args: {} } })
    expect(
      autoPickCommand(
        { rows, window: { kind: "live", span_s: 60 } },
        "phasenet",
        Number.NaN
      )
    ).toEqual({ reason: { key: "event.autopick_no_clock", args: {} } })
  })
})

it("names the velocity models through their locale keys", () => {
  const named = (key: string) => `<${key}>`
  expect(modelChoices(named)).toEqual([
    { value: "taiwan_h14_1d", label: "<event.model_taiwan_h14_1d>" },
    { value: "taiwan_1d", label: "<event.model_taiwan_1d>" },
    { value: "swarm_default", label: "<event.model_swarm_default>" },
    { value: "tw_ps_h14", label: "<event.model_tw_ps_h14>" },
  ])
  expect(modelLabel("tw_ps_h14", named)).toBe("<event.model_tw_ps_h14>")
  // A model the page does not know keeps its id.
  expect(modelLabel("iasp91", named)).toBe("iasp91")
})

it("offers station terms only for models that have them", () => {
  expect(hasStationTerms("taiwan_h14_1d")).toBe(true)
  expect(hasStationTerms("tw_ps_h14")).toBe(true)
  expect(hasStationTerms("taiwan_1d")).toBe(false)
  expect(hasStationTerms("swarm_default")).toBe(false)
})
