import { describe, expect, it } from "vitest"

import {
  BUNDLED_VELOCITY_MODELS,
  emptyEventView,
  type EventView,
  type MagnitudeDiagnosticView,
  type PickItem,
} from "@/engine/client.ts"
import { translate } from "@/i18n/index.ts"
import {
  arrivalRows,
  autoPickCommand,
  buildsTables,
  disabledReason,
  globalStationsAction,
  hasStationTerms,
  headerChip,
  isFailure,
  isManual,
  localModelName,
  magnitudeDeepSource,
  magnitudeDiagnosticText,
  magnitudeNotes,
  magnitudeOutOfRegion,
  magnitudeSummary,
  magnitudeValueText,
  magnitudeValueTip,
  magnitudeWarningLabel,
  magnitudeWarningLines,
  magnitudeWarnings,
  messagePlace,
  messageText,
  modelGroups,
  modelLabel,
  modelName,
  nextPolarity,
  nextWeight,
  originSummary,
  pickRows,
  pickSummary,
  polarityGlyph,
  NO_WARNINGS,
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
    "event.add_global_stations_tip": "adds stations",
    "event.global_stations_no_fdsn": "no FDSN",
    "event.global_stations_all_in_scope": "all in",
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
    depth_source: "free",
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
  expect(runningSection("far_picking")).toBe("picks")
  expect(runningSection("far_repicking")).toBe("picks")
  expect(runningSection("locating")).toBe("locate")
  expect(runningSection("depth_phases")).toBe("locate")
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

  it("summarises the headline magnitude the engine marks, or a dash", () => {
    expect(
      magnitudeSummary([
        { mag_type: "Mw", value: 4.31, uncertainty: null, n_used: 3 },
        { ...magnitude, preferred: true },
      ])
    ).toBe("ML 4.5")
    expect(
      magnitudeSummary([
        {
          mag_type: "Mw",
          value: 4.31,
          uncertainty: null,
          n_used: 3,
          preferred: true,
        },
        { ...magnitude, preferred: false },
      ])
    ).toBe("Mw 4.3")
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
    // Whatever the engine marks: a teleseismic moment magnitude too.
    const tele: EventView["magnitudes"] = [
      {
        mag_type: "Mj",
        value: 7.51,
        uncertainty: null,
        n_used: 20,
        preferred: false,
      },
      {
        mag_type: "Mwp",
        value: 7.15,
        uncertainty: null,
        n_used: 30,
        preferred: true,
      },
    ]
    expect(magnitudeSummary(tele)).toBe("Mwp 7.2")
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
      "mwp_saturation",
    ] as const) {
      expect(tip({ bound_reason: reason })).toBe(
        tw(`event.mag_bound_${reason}`)
      )
    }
    // Mw's corner is not the source's: the plateau lies below the band.
    expect(tip({ bound_reason: "stress_drop_implausible" })).toBe(
      "下限值：擬合角頻率隱含的應力降超過 100 MPa，此角頻率並非震源的，頻譜平台落在頻帶以下"
    )
    expect(tip({ bound_reason: "plateau_below_band" })).toBe(
      "下限值：多數測站的最低擬合頻率落在 0.2 Hz 下限，而此規模的 Brune 角頻率低於該下限的 2 倍，頻譜平台落在頻帶以下"
    )
    expect(
      magnitudeValueTip(
        row({ lower_bound: true, bound_reason: "stress_drop_implausible" }),
        en
      )
    ).toBe(
      "Lower bound: the stress drop implied by the fitted corner frequency exceeds 100 MPa, so the corner is not the source's and the spectral plateau lies below the band"
    )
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
      warning: false,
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

  it("adds the may-be-inaccurate note only when a value shown is flagged", () => {
    const few = { key: "event.mag_warning.few_stations", args: { n: "2" } }
    expect(magnitudeNotes([row({ warnings: [few] })]).warning).toBe(true)
    // Beside a lower bound: both notes.
    expect(
      magnitudeNotes([
        row({ warnings: [few] }),
        row({ mag_type: "Mpd", lower_bound: true }),
      ])
    ).toMatchObject({ lowerBound: true, warning: true })
    // A flagged value the table does not show, no list, an empty one.
    expect(
      magnitudeNotes([
        row({ value: null, warnings: [few] }),
        row({ value: Number.NaN, warnings: [few] }),
        row({ mag_type: "ML", warnings: [] }),
        row({ mag_type: "Mpd" }),
      ]).warning
    ).toBe(false)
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

  it("says why Mww was not determined, the data's time in the display zone", () => {
    // 2016-04-15T16:58:20Z; the detail is the epoch the data will exist.
    const until = "1460739500"
    expect(
      magnitudeDiagnosticText(diag("Mww", "record_too_short", until), tw)
    ).toBe("資料到 16:58:20 才足夠")
    expect(
      magnitudeDiagnosticText(
        diag("Mww", "record_too_short", until),
        tw,
        8 * 3600
      )
    ).toBe("資料到 00:58:20 才足夠")
    expect(
      magnitudeDiagnosticText(
        diag("Mww", "record_too_short", until),
        en,
        9 * 3600
      )
    ).toBe("Enough data at 01:58:20")
    for (const detail of [null, "soon"]) {
      expect(
        magnitudeDiagnosticText(diag("Mww", "record_too_short", detail), tw)
      ).toBe(tw("event.mag_reason_insufficient_waveform"))
    }
    expect(
      magnitudeDiagnosticText(
        diag("Mww", "greens_failed", "transport: refused"),
        tw
      )
    ).toBe("無法取得格林函數（IRIS Syngine）")
    expect(magnitudeDiagnosticText(diag("Mww", "poor_fit", "0.93"), tw)).toBe(
      "W 相位擬合不佳（誤差 0.93）"
    )
    expect(magnitudeDiagnosticText(diag("Mww", "poor_fit"), en)).toBe(
      en("event.mag_reason_quality_failed")
    )
    expect(magnitudeDiagnosticText(diag("Mww", "too_few_stations"), tw)).toBe(
      "合格站不足（0/2）"
    )
  })

  it("names why Mww left stations out, and how many", () => {
    const left = (reason: string, detail: string | null, n = 0, min = 5) => ({
      ...diag("Mww", reason, detail),
      n_valid: n,
      min_stations: min,
    })
    expect(
      magnitudeDiagnosticText(left("no_response", "no_poles_zeros=25"), tw)
    ).toBe("缺少儀器響應：25 站的響應沒有極零點（僅有靈敏度）")
    expect(
      magnitudeDiagnosticText(
        left("too_few_stations", "gaps=4;no_response=1;clipped=1", 3),
        tw
      )
    ).toBe("合格站不足（3/5）：4 站記錄有缺口、1 站缺少儀器響應、1 站削波")
    expect(
      magnitudeDiagnosticText(
        left("too_few_stations", "record_too_short=6;no_p_time=2"),
        en
      )
    ).toBe(
      "Too few stations (0/5): 6 stations with records too short; 2 stations without a P time"
    )
    // Unknown reasons are left out; with none known, the reason alone.
    expect(
      magnitudeDiagnosticText(
        left("no_response", "something_new=3;no_response=2"),
        tw
      )
    ).toBe("缺少儀器響應：2 站缺少儀器響應")
    for (const detail of [null, "", "something_new=3", "gaps=x", "gaps=0"]) {
      expect(magnitudeDiagnosticText(left("no_response", detail), tw)).toBe(
        "缺少儀器響應"
      )
    }
    // Only Mww's diagnostics carry stations.
    expect(
      magnitudeDiagnosticText(diag("ML", "no_response", "gaps=2"), tw)
    ).toBe("缺少儀器響應")
    for (const [code, text] of [
      ["wrong_band", "2 站不是寬頻地震儀"],
      ["record_starts_late", "2 站記錄起點太晚"],
      ["greens_failed", "2 站無法取得格林函數"],
      ["median_screen", "2 站振幅偏離中位數過多"],
      ["misfit_screen", "2 站擬合不佳"],
      ["out_of_range", "2 站超出 5°–90°"],
    ] as const) {
      expect(
        magnitudeDiagnosticText(left("too_few_stations", `${code}=2`, 1), tw)
      ).toBe(`合格站不足（1/5）：${text}`)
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
    expect(messagePlace("event.other_model", "picks")).toBe("locate")
    expect(messagePlace("event.other_model_only", "picks")).toBe("locate")
    expect(messagePlace("event.other_model_outside", "picks")).toBe("locate")
    expect(messagePlace("event.no_magnitude", "picks")).toBe("magnitude")
    expect(messagePlace("event.no_such_event", "picks")).toBe("events")
    expect(messagePlace("event.no_such_pick", "locate")).toBe("picks")
    expect(messagePlace("event.error", "locate")).toBe("locate")
    expect(messagePlace("event.cancelled", "magnitude")).toBe("magnitude")
    for (const key of [
      "event.global_stations_added",
      "event.global_stations_added_missing",
      "event.global_stations_failed",
      "event.global_stations_fetch_failed",
      "event.global_stations_none",
      "event.global_stations_no_data",
      "event.global_stations_all_in_scope",
      "event.global_stations_no_fdsn",
    ]) {
      expect(messagePlace(key, "picks"), key).toBe("magnitude")
    }
  })

  it("marks failures", () => {
    expect(isFailure("event.error")).toBe(true)
    expect(isFailure("event.save_failed")).toBe(true)
    expect(isFailure("event.no_magnitude")).toBe(true)
    expect(isFailure("event.no_such_event")).toBe(true)
    expect(isFailure("event.no_such_pick")).toBe(true)
    expect(isFailure("event.auto_result")).toBe(false)
    expect(isFailure("event.saved")).toBe(false)
    expect(isFailure("event.global_stations_failed")).toBe(true)
    expect(isFailure("event.global_stations_fetch_failed")).toBe(true)
    expect(isFailure("event.global_stations_none")).toBe(true)
    expect(isFailure("event.global_stations_no_data")).toBe(true)
    expect(isFailure("event.global_stations_added")).toBe(false)
    expect(isFailure("event.global_stations_added_missing")).toBe(false)
    expect(isFailure("event.global_stations_all_in_scope")).toBe(false)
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

describe("add global stations", () => {
  const ready = { block: null, suggested: false }

  it("runs when the engine has no reason against it", () => {
    expect(
      globalStationsAction({ pending: null, global_stations: ready }, t)
    ).toEqual({
      disabled: false,
      running: false,
      title: "adds stations",
      suggest: false,
    })
  })

  it("shows the engine's reason, and busy while another job runs", () => {
    const noFdsn = {
      block: { key: "event.global_stations_no_fdsn", args: {} },
      suggested: true,
    }
    expect(
      globalStationsAction({ pending: null, global_stations: noFdsn }, t)
    ).toEqual({
      disabled: true,
      running: false,
      title: "no FDSN",
      suggest: true,
    })
    expect(
      globalStationsAction({ pending: "magnitudes", global_stations: ready }, t)
    ).toMatchObject({ disabled: true, running: false, title: "wait" })
  })

  it("is running while its own job lists and fetches", () => {
    expect(
      globalStationsAction(
        {
          pending: "global_stations",
          global_stations: { block: busy, suggested: true },
        },
        t
      )
    ).toEqual({
      disabled: true,
      running: true,
      title: "adds stations",
      suggest: true,
    })
  })

  it("offers it after a global location until every station is in the scope", () => {
    const suggested = { block: null, suggested: true }
    expect(
      globalStationsAction({ pending: null, global_stations: suggested }, t)
        .suggest
    ).toBe(true)
    const allIn = {
      block: { key: "event.global_stations_all_in_scope", args: {} },
      suggested: true,
    }
    expect(
      globalStationsAction({ pending: null, global_stations: allIn }, t)
    ).toEqual({
      disabled: true,
      running: false,
      title: "all in",
      suggest: false,
    })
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

describe("the velocity-model menu", () => {
  const named = (key: string) => `<${key}>`
  const models = BUNDLED_VELOCITY_MODELS

  it("groups the engine's locatable models by region, in catalogue order", () => {
    // Without a name in the page's language, the catalogue's.
    const bare = (key: string) =>
      key.startsWith("velocity.model.") ? key : named(key)
    expect(modelGroups(models, bare)).toEqual([
      {
        label: "<event.region_taiwan>",
        choices: [
          { value: "taiwan_1d", label: "Taiwan 1-D" },
          { value: "taiwan_h14_1d", label: "Taiwan H14 1-D" },
          { value: "tw_ps_h14", label: "TW-PS-H14 3-D" },
        ],
      },
      {
        label: "<event.region_japan>",
        choices: [
          { value: "jma2001", label: "JMA2001" },
          { value: "jma2020a", label: "JMA2020A" },
          { value: "jma2020b", label: "JMA2020B" },
          { value: "jma2020c", label: "JMA2020C" },
        ],
      },
      {
        label: "<event.region_usa>",
        choices: [
          { value: "neic_wus", label: "NEIC WUS" },
          { value: "neic_cus", label: "NEIC CUS" },
          { value: "neic_ogs", label: "NEIC OGS" },
          { value: "scsn_hk", label: "SCSN Hadley-Kanamori" },
        ],
      },
      {
        label: "<event.region_italy>",
        choices: [{ value: "neic_cia", label: "NEIC CIA" }],
      },
      {
        label: "<event.region_india>",
        choices: [
          { value: "ncs_india", label: "NCS India" },
          { value: "ncs_delhi", label: "NCS Delhi" },
          { value: "ncs_chamoli", label: "NCS Chamoli" },
        ],
      },
      {
        label: "<event.region_generic>",
        choices: [{ value: "swarm_default", label: "Swarm default" }],
      },
    ])
    // The region and model names in the page's language.
    const twGroups = modelGroups(models, (key) => translate("zh-TW", key))
    expect(twGroups.map((g) => g.label)).toEqual([
      "台灣",
      "日本",
      "美國",
      "義大利",
      "印度",
      "通用",
    ])
    expect(twGroups[0]!.choices.map((c) => c.label)).toEqual([
      "台灣 1-D",
      "台灣 H14 1-D",
      "TW-PS-H14 3-D",
    ])
    expect(twGroups[1]!.choices.map((c) => c.label)).toEqual([
      "JMA2001",
      "JMA2020A 東北太平洋外海",
      "JMA2020B 東北外緣隆起",
      "JMA2020C 南海海槽",
    ])
    expect(twGroups[5]!.choices).toEqual([
      { value: "swarm_default", label: "Swarm 預設" },
    ])
    expect(
      modelGroups(models, (key) => translate("ja", key))[0]!.choices[1]
    ).toEqual({ value: "taiwan_h14_1d", label: "台湾 H14 1-D" })
    expect(
      modelGroups(models, (key) => translate("en", key)).map((g) => g.label)
    ).toEqual(["Taiwan", "Japan", "USA", "Italy", "India", "Generic"])
    // A region the page does not know keeps the catalogue's word; nothing
    // listed, no menu.
    const extra = {
      ...models.find((m) => m.id === "taiwan_1d")!,
      id: "nz_1d",
      name: "NZ 1-D",
      region: "new_zealand",
    }
    expect(modelGroups([extra], bare)).toEqual([
      { label: "new_zealand", choices: [{ value: "nz_1d", label: "NZ 1-D" }] },
    ])
    expect(modelGroups([], named)).toEqual([])
  })

  it("every bundled model has a name in every language", () => {
    for (const locale of ["zh-TW", "zh-CN", "en", "ja"] as const) {
      const t = (key: string) => translate(locale, key)
      for (const model of models) {
        const key = `velocity.model.${model.id}`
        expect(translate(locale, key), `${locale} ${model.id}`).not.toBe(key)
        expect(modelName(model, t)).toBe(translate(locale, key))
      }
    }
    // A model the page has no name for: the engine's.
    expect(modelName({ id: "nz_1d", name: "NZ 1-D" }, named)).toBe(
      "<velocity.model.nz_1d>"
    )
    const en = (key: string) => translate("en", key)
    expect(modelName({ id: "nz_1d", name: "NZ 1-D" }, en)).toBe("NZ 1-D")
  })

  it("names an origin's model with its region, the global tables included", () => {
    expect(modelLabel("JMA2001", models, named)).toBe("<event.model_in_region>")
    const en = (key: string) => translate("en", key)
    const tw = (key: string) => translate("zh-TW", key)
    expect(modelLabel("JMA2001", models, en)).toBe("JMA2001 (Japan)")
    expect(modelLabel("JMA2020C", models, tw)).toBe("JMA2020C 南海海槽（日本）")
    expect(modelLabel("AK135", models, en)).toBe("AK135 (Global)")
    expect(modelLabel("AK135", models, tw)).toBe("AK135（全球）")
    expect(modelLabel("Taiwan H14 1-D + station terms", models, tw)).toBe(
      "台灣 H14 1-D + 測站校正（台灣）"
    )
    expect(modelLabel("Taiwan H14 1-D + station terms", models, en)).toBe(
      "Taiwan H14 1-D + station terms (Taiwan)"
    )
    expect(localModelName("Taiwan 1-D", models, tw)).toBe("台灣 1-D")
    expect(localModelName("PREM + station terms", models, tw)).toBe(
      "PREM + station terms"
    )
    // An origin naming its model by id shows the model's name.
    expect(modelLabel("tw_ps_h14", models, en)).toBe("TW-PS-H14 3-D (Taiwan)")
    expect(modelLabel("taiwan_h14_1d", models, tw)).toBe("台灣 H14 1-D（台灣）")
    // A model the catalogue does not know keeps its name.
    expect(modelLabel("PREM", models, en)).toBe("PREM")
    expect(modelLabel("JMA2001", [], en)).toBe("JMA2001")
  })

  it("offers station terms and 3-D tables only for models that have them", () => {
    expect(hasStationTerms("taiwan_h14_1d", models)).toBe(true)
    expect(hasStationTerms("tw_ps_h14", models)).toBe(true)
    expect(hasStationTerms("taiwan_1d", models)).toBe(true)
    expect(hasStationTerms("swarm_default", models)).toBe(false)
    expect(hasStationTerms("jma2001", models)).toBe(false)
    expect(hasStationTerms("nope", models)).toBe(false)
    expect(buildsTables("tw_ps_h14", models)).toBe(true)
    expect(buildsTables("taiwan_h14_1d", models)).toBe(false)
    expect(buildsTables("jma2001", models)).toBe(false)
    expect(buildsTables("tw_ps_h14", [])).toBe(false)
  })
})

describe("the note when the engine used another model", () => {
  const note = (key: string, args: Record<string, string>) => ({ key, args })
  const chosen = "Taiwan H14 1-D + station terms"
  const models = BUNDLED_VELOCITY_MODELS

  it("says which model was used and why, in every language", () => {
    const en = (key: string) => translate("en", key)
    const tw = (key: string) => translate("zh-TW", key)
    const better = note("event.other_model", {
      model: "JMA2001",
      misfit: "0.43",
      chosen_model: chosen,
      chosen_misfit: "3.21",
    })
    expect(messageText(better, en)).toBe(
      "Located in JMA2001, another region's model, which fits the picks better: misfit 0.43 s (Taiwan H14 1-D + station terms 3.21 s)"
    )
    expect(messageText(better, tw)).toBe(
      "改以其他地區的模型 JMA2001 定位，它更符合這些挑選：誤差 0.43 s（Taiwan H14 1-D + station terms 3.21 s）"
    )
    // With the engine's catalogue, the models' names in the page's language.
    expect(messageText(better, tw, models)).toBe(
      "改以其他地區的模型 JMA2001 定位，它更符合這些挑選：誤差 0.43 s（台灣 H14 1-D + 測站校正 3.21 s）"
    )
    expect(
      messageText(
        note("event.other_model", {
          model: "JMA2020C",
          misfit: "0.43",
          chosen_model: "Taiwan 1-D",
          chosen_misfit: "3.21",
        }),
        (key) => translate("ja", key),
        models
      )
    ).toContain("JMA2020C 南海トラフ")
    // A message that is not such a note keeps its arguments.
    expect(
      messageText(
        note("event.unknown_model", { name: "Taiwan 1-D" }),
        en,
        models
      )
    ).toBe("Unknown velocity model: Taiwan 1-D")
    const outside = note("event.other_model_outside", {
      model: "JMA2001",
      misfit: "0.43",
      chosen_model: chosen,
    })
    expect(messageText(outside, en)).toBe(
      "The stations lie outside the area of Taiwan H14 1-D + station terms; located in JMA2001, the model of their region (misfit 0.43 s)"
    )
    const global = note("event.global_model", {
      model: "AK135",
      misfit: "0.84",
      chosen_model: chosen,
      regional: "JMA2001",
      regional_misfit: "1.20",
    })
    expect(messageText(global, en)).toBe(
      "Located in the global table AK135, which fits the picks better: misfit 0.84 s (JMA2001 1.20 s)"
    )
    expect(messageText(global, tw)).toBe(
      "改以全球走時表 AK135 定位，它更符合這些挑選：誤差 0.84 s（JMA2001 1.20 s）"
    )
    expect(
      messageText(
        note("event.global_model", {
          ...global.args,
          regional: "Taiwan H14 1-D + station terms",
        }),
        tw,
        models
      )
    ).toBe(
      "改以全球走時表 AK135 定位，它更符合這些挑選：誤差 0.84 s（台灣 H14 1-D + 測站校正 1.20 s）"
    )
    const outsideTw = messageText(outside, tw, models)
    expect(outsideTw).toContain("台灣 H14 1-D + 測站校正")
    expect(outsideTw).not.toContain("Taiwan")
    // Every placeholder filled in every language.
    for (const locale of ["zh-TW", "zh-CN", "en", "ja"] as const) {
      for (const message of [
        better,
        outside,
        global,
        note("event.other_model_only", {
          model: "JMA2001",
          misfit: "0.43",
          chosen_model: chosen,
        }),
        note("event.global_model_only", {
          model: "AK135",
          misfit: "0.84",
          chosen_model: chosen,
        }),
        note("event.global_model_outside", {
          model: "AK135",
          misfit: "0.84",
          chosen_model: chosen,
        }),
      ]) {
        const text = messageText(message, (key) => translate(locale, key))
        expect(text, `${locale} ${message.key}`).not.toMatch(/[{}]/)
        expect(text).toContain(message.args.model)
        expect(text).toContain(message.args.misfit)
      }
    }
  })

  it("names the global table that timed the distant arrivals beside a regional model", () => {
    const en = (key: string) => translate("en", key)
    const tw = (key: string) => translate("zh-TW", key)
    const far = note("event.located_far", {
      model: "JMA2001",
      far_model: "AK135",
      far: "8",
      misfit: "0.64",
      chosen_model: "JMA2001",
    })
    expect(messageText(far, en)).toBe(
      "Located in JMA2001 (beyond 1000 km: AK135) with 8 arrivals beyond 1000 km, each weighted by its pick alone (misfit 0.64 s)"
    )
    expect(messageText(far, tw, models)).toBe(
      "以 JMA2001（1000 km 外用 AK135） 定位，含 8 筆 1000 km 外的到時，權重只看挑選品質（誤差 0.64 s）"
    )
    expect(messagePlace("event.located_far", "picks")).toBe("locate")
    // The far picks' relocation notes, the global table alone when it was
    // kept.
    const added = note("event.global_stations_relocated_missing", {
      count: "25",
      min: "26",
      max: "88",
      bins: "12",
      of: "12",
      missing: "5",
      picked: "25",
      model: "Taiwan H14 1-D + station terms",
      far_model: "AK135",
    })
    expect(messageText(added, tw, models)).toBe(
      "已加入 25 個全球測站（26°–88°），方位涵蓋 12/12；5 站沒有資料；25 站讀到 P 波，已重新定位（台灣 H14 1-D + 測站校正（1000 km 外用 AK135））"
    )
    expect(messagePlace(added.key, "picks")).toBe("magnitude")
    const auto = note("event.far_picks_relocated", {
      picked: "3",
      model: "AK135",
    })
    expect(messageText(auto, en)).toBe(
      "3 distant stations read a P; relocated in AK135"
    )
    expect(messagePlace(auto.key, "locate")).toBe("picks")
    // A second pass round the new location read some of the P.
    const again = note("event.global_stations_relocated_missing_again", {
      ...added.args,
      again: "4",
    })
    expect(messageText(again, tw, models)).toBe(
      "已加入 25 個全球測站（26°–88°），方位涵蓋 12/12；5 站沒有資料；25 站讀到 P 波，其中 4 站是依新震源再挑一次讀到的，已重新定位（台灣 H14 1-D + 測站校正（1000 km 外用 AK135））"
    )
    expect(messagePlace(again.key, "picks")).toBe("magnitude")
    const autoAgain = note("event.far_picks_relocated_again", {
      picked: "7",
      again: "2",
      model: "AK135",
    })
    expect(messageText(autoAgain, en)).toBe(
      "7 distant stations read a P, 2 of them on a second pass round the new location; relocated in AK135"
    )
    expect(messagePlace(autoAgain.key, "locate")).toBe("picks")
    for (const locale of ["zh-TW", "zh-CN", "en", "ja"] as const) {
      for (const message of [
        far,
        added,
        auto,
        again,
        autoAgain,
        note("event.global_stations_relocated", {
          ...added.args,
          far_model: undefined as unknown as string,
        }),
        note("event.global_stations_relocated_again", {
          ...again.args,
          far_model: undefined as unknown as string,
        }),
      ]) {
        const args = Object.fromEntries(
          Object.entries(message.args).filter(([, v]) => v !== undefined)
        )
        const text = messageText(
          { key: message.key, args },
          (key) => translate(locale, key),
          models
        )
        expect(text, `${locale} ${message.key}`).not.toMatch(/[{}]/)
        expect(text).toContain(args.picked ?? args.far)
        if (args.again !== undefined) {
          expect(text).toContain(args.again)
        }
      }
    }
  })
})

describe("magnitude warnings", () => {
  const tw = (key: string) => translate("zh-TW", key)
  const en = (key: string) => translate("en", key)
  const warning = (key: string, args: Record<string, string> = {}) => ({
    key,
    args,
  })
  const SHORT = warning("event.mag_warning.short_window", {
    short: "3",
    n: "5",
    duration: "12.4",
  })
  const MISMATCH = warning("event.mag_warning.moment_mismatch", {
    median: "6.68",
    diff: "0.38",
    count: "2",
  })
  const BELOW = warning("event.mag_warning.below_lower_bound", {
    scale: "Mpd",
    bound: "6.55",
    diff: "0.21",
  })
  const NEAR = warning("event.mag_warning.near_rupture", {
    near: "4",
    n: "9",
    length: "48",
    magnitude: "7.0",
  })
  const SCATTER = warning("event.mag_warning.scatter", {
    sigma: "0.62",
    n: "7",
  })
  const FEW = warning("event.mag_warning.few_stations", { n: "2" })

  it("words every reason with the engine's numbers, one line each", () => {
    expect(
      magnitudeWarningLines([SHORT, MISMATCH, BELOW, NEAR, SCATTER, FEW], tw)
    ).toEqual([
      "近場 Mw：5 站中有 3 站的 S 波時窗短於震源持續時間（12.4 秒）",
      "與其他矩規模中位數 6.68 相差 0.38（2 個矩規模）",
      "比 Mpd 的下限值 6.55 低 0.21",
      "9 站中有 4 站距震央不到一個破裂長度（規模 7.0 約 48 km）",
      "測站間離散度大：σ 0.62（7 站）",
      "測站數少：僅 2 站",
    ])
    expect(
      magnitudeWarningLines([SHORT, MISMATCH, BELOW, NEAR, SCATTER, FEW], en)
    ).toEqual([
      "Near-field Mw: the S window is shorter than the source duration (12.4 s) at 3 of 5 stations",
      "Differs by 0.38 from the median 6.68 of 2 other moment magnitudes",
      "0.21 below the Mpd lower bound of 6.55",
      "4 of 9 stations lie within one rupture length of the epicentre (48 km for magnitude 7.0)",
      "Large station scatter: σ 0.62 from 7 stations",
      "Few stations: 2",
    ])
  })

  it("fills every reason in every locale, with no placeholder left", () => {
    for (const locale of ["zh-TW", "zh-CN", "en", "ja"] as const) {
      const t = (key: string) => translate(locale, key)
      const lines = magnitudeWarningLines(
        [SHORT, MISMATCH, BELOW, NEAR, SCATTER, FEW],
        t
      )
      expect(lines, locale).toHaveLength(6)
      for (const line of lines) {
        expect(line, `${locale} ${line}`).not.toMatch(/[{}]|event\./)
      }
      expect(lines[1]).toContain("6.68")
      expect(lines[1]).toContain("0.38")
      expect(lines[2]).toContain("Mpd")
    }
  })

  it("reads a reason it has no words for as the general line, once", () => {
    const general = "此值可能不準確"
    expect(tw("event.mag_warning.unknown")).toBe(general)
    expect(
      magnitudeWarningLines([warning("event.mag_warning.future")], tw)
    ).toEqual([general])
    expect(
      magnitudeWarningLines(
        [
          warning("event.mag_warning.future"),
          FEW,
          warning("event.mag_warning.other_future", { n: "3" }),
        ],
        tw
      )
    ).toEqual([general, "測站數少：僅 2 站"])
    // A malformed entry never throws: missing args, no key at all.
    expect(
      magnitudeWarningLines(
        [
          { key: "event.mag_warning.few_stations" } as unknown as ReturnType<
            typeof warning
          >,
          null as unknown as ReturnType<typeof warning>,
        ],
        tw
      )
    ).toEqual(["測站數少：僅  站", general])
    expect(magnitudeWarningLines([], tw)).toEqual([])
    expect(magnitudeWarningLines(undefined, tw)).toEqual([])
    expect(magnitudeWarningLines(null, tw)).toEqual([])
  })

  it("names the mark: may be inaccurate, then every reason", () => {
    const lines = magnitudeWarningLines([MISMATCH, FEW], tw)
    expect(magnitudeWarningLabel(lines, tw)).toBe(
      "可能不準確：與其他矩規模中位數 6.68 相差 0.38（2 個矩規模）；測站數少：僅 2 站"
    )
    expect(
      magnitudeWarningLabel(magnitudeWarningLines([FEW, SCATTER], en), en)
    ).toBe(
      "May be inaccurate: Few stations: 2; Large station scatter: σ 0.62 from 7 stations"
    )
    expect(magnitudeWarningLabel([], tw)).toBeNull()
  })

  it("takes a value's warnings only when it is shown", () => {
    expect(magnitudeWarnings({ value: 6.1, warnings: [FEW] })).toEqual([FEW])
    expect(magnitudeWarnings({ value: null, warnings: [FEW] })).toBe(
      NO_WARNINGS
    )
    expect(magnitudeWarnings({ value: Number.NaN, warnings: [FEW] })).toBe(
      NO_WARNINGS
    )
    // An older payload, an empty list, no magnitude: the one shared list.
    expect(magnitudeWarnings({ value: 6.1 })).toBe(NO_WARNINGS)
    expect(magnitudeWarnings({ value: 6.1, warnings: [] })).toBe(NO_WARNINGS)
    expect(magnitudeWarnings({ value: 6.1, warnings: null })).toBe(NO_WARNINGS)
    expect(magnitudeWarnings(null)).toBe(NO_WARNINGS)
    expect(magnitudeWarnings(undefined)).toBe(NO_WARNINGS)
    expect(NO_WARNINGS).toEqual([])
  })
})
