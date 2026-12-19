import { describe, expect, it } from "vitest"

import {
  emptyEventView,
  type EventView,
  type MagnitudeDiagnosticView,
  type PickItem,
} from "@/engine/client.ts"
import { translate } from "@/i18n/index.ts"
import {
  arrivalRows,
  autoPickCommand,
  disabledReason,
  hasStationTerms,
  headerChip,
  isFailure,
  isManual,
  magnitudeDeepSource,
  magnitudeDiagnosticText,
  magnitudeNotes,
  magnitudeOutOfRegion,
  magnitudeSummary,
  magnitudeValueText,
  magnitudeValueTip,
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
} from "./panel.ts"

const t = (key: string) =>
  ({
    "inspector.result_picks": "{picks} picks · {stations} stations",
    "inspector.result_origin": "{lat} N {lon} E · depth {depth}",
    "eventpanel.depth_fixed": "{depth} (fixed)",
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
    depth_fixed: false,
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
      "23.95 N 121.60 E · depth 14.6 km · B"
    )
    expect(originSummary(origin({ quality: "", depth_km: null }), t)).toBe(
      "23.95 N 121.60 E · depth —"
    )
    // A depth the locator held: as held, marked fixed.
    expect(originSummary(origin({ depth_km: 33, depth_fixed: true }), t)).toBe(
      "23.95 N 121.60 E · depth 33 km (fixed) · B"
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
    expect(
      magnitudeSummary([
        {
          mag_type: "Mw",
          value: 6.58,
          uncertainty: null,
          n_used: 9,
          lower_bound: true,
          out_of_region: false,
          bound_reason: "spectral_saturation",
        },
      ])
    ).toBe("Mw ≥6.6")
    // The teleseismic scales: Ms_BB for a shallow focus, mB_BB for a deep one.
    const tele: EventView["magnitudes"] = [
      { mag_type: "mB_BB", value: 6.92, uncertainty: null, n_used: 12 },
      { mag_type: "Ms_BB", value: 7.11, uncertainty: null, n_used: 9 },
    ]
    expect(magnitudeSummary(tele, 20)).toBe("Ms_BB 7.1")
    expect(magnitudeSummary(tele, 300)).toBe("mB_BB 6.9")
  })
})

describe("magnitude table", () => {
  const tw = (key: string) => translate("zh-TW", key)
  const en = (key: string) => translate("en", key)
  type Row = EventView["magnitudes"][number]
  const row = (extra: Partial<Row>): Row => ({
    mag_type: "Mw",
    value: 6.58,
    uncertainty: 0.1,
    n_used: 9,
    lower_bound: false,
    out_of_region: false,
    bound_reason: null,
    ...extra,
  })
  const diag = (
    mag_type: string,
    reason: string,
    detail: string | null = null
  ): MagnitudeDiagnosticView => ({
    mag_type,
    reason,
    detail,
    n_valid: 0,
    min_stations: 2,
  })

  it("writes a lower bound with ≥ glued to two decimals", () => {
    expect(magnitudeValueText(row({ lower_bound: true }))).toBe("≥6.58")
    expect(magnitudeValueText(row({}))).toBe("6.58")
    // An older payload without the flag.
    expect(magnitudeValueText({ value: 6.58 })).toBe("6.58")
    expect(magnitudeValueText(row({ value: null, lower_bound: true }))).toBe(
      "—"
    )
  })

  it("explains a lower bound by its reason, in general without one", () => {
    const tip = (extra: Partial<Row>) =>
      magnitudeValueTip(row({ lower_bound: true, ...extra }), tw)
    expect(tip({ bound_reason: "spectral_saturation" })).toBe(
      "下限值：Brune 頻譜 Mw 在 6.0 以上會飽和"
    )
    expect(tip({ bound_reason: "corner_below_band" })).toBe(
      tw("event.mag_bound_corner_below_band")
    )
    expect(tip({ mag_type: "Mpd", bound_reason: "pd_saturation" })).toBe(
      "下限值：3 秒 P 波最大位移（Pd）在 Mpd 6.0 以上會飽和"
    )
    expect(tip({ mag_type: "ML", bound_reason: "ml_saturation" })).toBe(
      tw("event.mag_bound_ml_saturation")
    )
    expect(tip({ mag_type: "Mj", bound_reason: "mj_saturation" })).toBe(
      "下限值：5 秒位移振幅在 Mj 8.0 以上會飽和"
    )
    expect(tip({ mag_type: "mb", bound_reason: "mb_saturation" })).toBe(
      "下限值：短週期 P 波振幅在 mb 6.0 以上會飽和"
    )
    for (const reason of [
      "mb_bb_saturation",
      "ms_20_saturation",
      "ms_bb_saturation",
    ] as const) {
      expect(tip({ bound_reason: reason })).toBe(
        tw(`event.mag_bound_${reason}`)
      )
    }
    expect(tip({ bound_reason: null })).toBe(tw("event.mag_lower_bound"))
    // A reason this page does not know yet still reads as a lower bound.
    expect(
      tip({ bound_reason: "future" as unknown as Row["bound_reason"] })
    ).toBe(tw("event.mag_lower_bound"))
    expect(magnitudeValueTip(row({}), tw)).toBeNull()
  })

  it("marks ML and ML* outside their calibration region, nothing else", () => {
    expect(
      magnitudeOutOfRegion(row({ mag_type: "ML", out_of_region: true }))
    ).toBe(true)
    expect(
      magnitudeOutOfRegion(row({ mag_type: "ML*", out_of_region: true }))
    ).toBe(true)
    expect(
      magnitudeOutOfRegion(row({ mag_type: "Mw", out_of_region: true }))
    ).toBe(false)
    expect(magnitudeOutOfRegion(row({ mag_type: "ML" }))).toBe(false)
    expect(magnitudeOutOfRegion({ mag_type: "ML" })).toBe(false)
    // Both lines when an ML is a lower bound outside its region.
    expect(
      magnitudeValueTip(
        row({
          mag_type: "ML",
          lower_bound: true,
          out_of_region: true,
          bound_reason: "ml_saturation",
        }),
        en
      )
    ).toBe(
      `${en("event.mag_bound_ml_saturation")}\n${en("event.mag_out_of_region")}`
    )
    expect(
      magnitudeValueTip(row({ mag_type: "ML*", out_of_region: true }), tw)
    ).toBe("震央位於台灣以外，ML 公式以台灣資料校正，ML／ML* 僅供參考。")
  })

  it("marks an Mj outside Japan or for a deep focus with its own lines", () => {
    const mj = (extra: Partial<Row>) => row({ mag_type: "Mj", ...extra })
    expect(magnitudeOutOfRegion(mj({ out_of_region: true }))).toBe(true)
    expect(magnitudeDeepSource(mj({ deep_source: true }))).toBe(true)
    expect(magnitudeDeepSource(mj({}))).toBe(false)
    // Only Mj is ever flagged deep.
    expect(magnitudeDeepSource(row({ deep_source: true }))).toBe(false)
    expect(magnitudeValueTip(mj({ out_of_region: true }), tw)).toBe(
      "震央位於日本以外，Mj（坪井公式）以日本資料校正，僅供參考。"
    )
    expect(
      magnitudeValueTip(
        mj({
          lower_bound: true,
          bound_reason: "mj_saturation",
          out_of_region: true,
          deep_source: true,
        }),
        en
      )
    ).toBe(
      [
        en("event.mag_bound_mj_saturation"),
        en("event.mag_out_of_region_mj"),
        en("event.mag_deep_source"),
      ].join("\n")
    )
    expect(magnitudeValueTip(mj({}), tw)).toBeNull()
  })

  it("adds the notes under the table only for values it shows", () => {
    const none = {
      lowerBound: false,
      outOfRegion: false,
      mjOutOfRegion: false,
      deepSource: false,
    }
    expect(magnitudeNotes([])).toEqual(none)
    expect(
      magnitudeNotes([
        row({ lower_bound: true, bound_reason: "spectral_saturation" }),
        row({ mag_type: "ML", value: 6.1, out_of_region: true }),
      ])
    ).toEqual({ ...none, lowerBound: true, outOfRegion: true })
    expect(
      magnitudeNotes([
        row({ value: null, lower_bound: true }),
        row({ mag_type: "ML", value: null, out_of_region: true }),
        row({ mag_type: "Mpd", value: 5.1 }),
      ])
    ).toEqual(none)
    // An Mj outside Japan has its own note, not the Taiwan one.
    expect(
      magnitudeNotes([
        row({ mag_type: "Mj", value: 4.4, out_of_region: true }),
        row({ mag_type: "Mj", value: 7.5, deep_source: true }),
      ])
    ).toEqual({ ...none, mjOutOfRegion: true, deepSource: true })
  })

  it("names the formula's distance range, the Green's functions' for Mw*", () => {
    for (const type of ["ML", "ML*", "Mw", "Mpd", "Md"]) {
      expect(
        magnitudeDiagnosticText(diag(type, "out_of_range", "≤150 km"), tw)
      ).toBe("測站超出公式適用距離（需 ≤150 km）")
      expect(magnitudeDiagnosticText(diag(type, "out_of_range"), en)).toBe(
        "Stations beyond the formula's distance range"
      )
    }
    expect(
      magnitudeDiagnosticText(diag("Mpd", "out_of_range", "≤300 km"), en)
    ).toBe("Stations beyond the formula's distance range (needs ≤300 km)")
    expect(
      magnitudeDiagnosticText(diag("Mw*", "out_of_range", "≤300 km"), tw)
    ).toBe("寬頻測站不在適用距離內（需 ≤300 km）")
    expect(magnitudeDiagnosticText(diag("Mw*", "out_of_range"), tw)).toBe(
      tw("event.cmt_reason_out_of_range")
    )
  })

  it("says why Md saturated, in general without a detail", () => {
    expect(
      magnitudeDiagnosticText(diag("Md", "saturated", "above_limit"), tw)
    ).toBe("已飽和（Md 超過 4.5，不採用）")
    expect(
      magnitudeDiagnosticText(diag("Md", "saturated", "record_limited"), tw)
    ).toBe("受記錄長度限制（尾波長於記錄，不採用）")
    expect(magnitudeDiagnosticText(diag("Md", "saturated"), tw)).toBe(
      "已飽和或受記錄長度限制"
    )
    expect(magnitudeDiagnosticText(diag("Md", "saturated", "other"), en)).toBe(
      "Saturated or limited by record length"
    )
  })

  it("says a triggered record starts too late, by how long it needs", () => {
    expect(
      magnitudeDiagnosticText(diag("ML", "record_starts_late", "22 s"), tw)
    ).toBe("記錄起點太晚（觸發式記錄）：需在 P 波前 22 s 開始")
    expect(
      magnitudeDiagnosticText(diag("Md", "record_starts_late", "11 s"), en)
    ).toBe("Records start too late (triggered records): need 11 s before P")
    expect(magnitudeDiagnosticText(diag("Mj", "record_starts_late"), tw)).toBe(
      "記錄起點太晚（觸發式記錄）"
    )
  })

  it("says what an early record end cut off", () => {
    expect(
      magnitudeDiagnosticText(diag("Md", "record_ends_early", "coda"), tw)
    ).toBe("記錄太短：尾波結束前就截止")
    expect(
      magnitudeDiagnosticText(diag("Mj", "record_ends_early", "peak"), tw)
    ).toBe("記錄太短：振幅尚未達到峰值就截止")
    expect(magnitudeDiagnosticText(diag("ML", "record_ends_early"), en)).toBe(
      "Records end before the signal does"
    )
    expect(magnitudeDiagnosticText(diag("Mw", "no_broadband"), tw)).toBe(
      "缺少寬頻三分量"
    )
  })

  it("says why a teleseismic scale was not determined", () => {
    expect(
      magnitudeDiagnosticText(diag("mb", "out_of_range", "20°–100°"), tw)
    ).toBe("測站超出公式適用距離（需 20°–100°）")
    expect(
      magnitudeDiagnosticText(diag("Ms_BB", "too_deep", "≤60 km"), tw)
    ).toBe("震源太深，不適用表面波規模（需 ≤60 km）")
    expect(magnitudeDiagnosticText(diag("Ms_20", "too_deep"), en)).toBe(
      "Focus too deep for surface-wave magnitudes"
    )
    expect(magnitudeDiagnosticText(diag("Ms_20", "wrong_band"), tw)).toBe(
      "沒有可用的垂直向地震儀（頻帶或儀器類型不符）"
    )
    expect(
      magnitudeDiagnosticText(
        diag("Ms_20", "period_out_of_range", "18–22 s"),
        en
      )
    ).toBe("Period outside the scale's range (18–22 s)")
    expect(magnitudeDiagnosticText(diag("mb", "period_out_of_range"), tw)).toBe(
      "週期超出規模的適用範圍"
    )
    // Seconds after the origin, rounded up to minutes.
    expect(
      magnitudeDiagnosticText(diag("Ms_BB", "no_data_in_window", "1455"), tw)
    ).toBe("記錄在量測時間窗之前就結束：需涵蓋到地震發生後 25 分鐘")
    expect(
      magnitudeDiagnosticText(diag("Ms_BB", "no_data_in_window", "1440"), en)
    ).toBe(
      "Records end before the measurement window: they must reach 24 min after the origin time"
    )
    for (const detail of [null, "soon", "0"]) {
      expect(
        magnitudeDiagnosticText(diag("mb", "no_data_in_window", detail), en)
      ).toBe("Records end before the measurement window")
    }
  })

  it("keeps the other reasons, and says not computed without a diagnostic", () => {
    expect(magnitudeDiagnosticText(undefined, tw)).toBe("未計算")
    expect(magnitudeDiagnosticText(diag("ML", "no_response"), tw)).toBe(
      "缺少儀器響應"
    )
    expect(magnitudeDiagnosticText(diag("ML", "too_few_stations"), tw)).toBe(
      "合格站不足（0/2）"
    )
    expect(magnitudeDiagnosticText(diag("ML", "something_new"), en)).toBe(
      "Not computed"
    )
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
    expect(messagePlace("event.global_model", "picks")).toBe("locate")
    expect(messagePlace("event.global_model_only", "picks")).toBe("locate")
    expect(messagePlace("event.global_model_outside", "picks")).toBe("locate")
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
        method: "auto",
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
      method: "auto",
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
      autoPickCommand({ rows, window: { kind: "live", span_s: 120 } }, 5000)
    ).toEqual({
      cmd: {
        type: "auto_pick",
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
      Number.NaN
    )
    expect(result).toMatchObject({
      cmd: { type: "auto_pick", t0: 100, t1: 280 },
    })
  })

  it("says why it cannot run", () => {
    expect(
      autoPickCommand({ rows: [], window: { kind: "fixed", t0: 0, t1: 1 } }, 0)
    ).toEqual({ reason: { key: "event.autopick_no_rows", args: {} } })
    expect(
      autoPickCommand(
        { rows, window: { kind: "live", span_s: 60 } },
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
