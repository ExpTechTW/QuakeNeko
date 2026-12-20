import { describe, expect, it } from "vitest"

import {
  emptyEventView,
  withCurrentEvent,
  type HistoryView,
} from "@/engine/client.ts"
import { translate } from "@/i18n/index.ts"
import {
  currentMagnitude,
  deskDirty,
  roleChipView,
  scopeChipView,
  windowNumber,
  type ScopeChipInput,
} from "./deskChips.ts"

const tw = (key: string) => translate("zh-TW", key)
const en = (key: string) => translate("en", key)

/** 2026-12-16 03:42:50 in Taipei. */
const T0 = Date.UTC(2026, 11, 15, 19, 42, 50) / 1000
const T1 = T0 + 180
const TAIPEI = 8 * 3600

describe("windowNumber", () => {
  it("reads the review desk's number from its window label", () => {
    expect(windowNumber("manual-1")).toBe(1)
    expect(windowNumber("manual-12")).toBe(12)
  })

  it("has none for another window or no label", () => {
    expect(windowNumber("main")).toBeNull()
    expect(windowNumber("helicorder-2")).toBeNull()
    expect(windowNumber("manual-0")).toBeNull()
    expect(windowNumber(null)).toBeNull()
  })
})

describe("currentMagnitude and deskDirty", () => {
  const located = withCurrentEvent(
    emptyEventView({
      magnitudes: [
        {
          mag_type: "Mw",
          value: 3.6,
          uncertainty: null,
          n_used: 4,
          preferred: false,
        },
        {
          mag_type: "ML",
          value: 3.42,
          uncertainty: 0.2,
          n_used: 7,
          preferred: true,
        },
      ],
    })
  )

  it("takes the current event's row, else the engine's headline", () => {
    const ml = { value: 3.42, type: "ML", lower_bound: false, warnings: [] }
    expect(currentMagnitude(located)).toEqual(ml)
    const noRow = { ...located, events: [] }
    expect(currentMagnitude(noRow)).toEqual(ml)
    expect(currentMagnitude(withCurrentEvent(emptyEventView()))).toBeNull()
    expect(currentMagnitude(null)).toBeNull()
    // The headline the engine marks, a teleseismic moment magnitude too.
    const mwp = withCurrentEvent(
      emptyEventView({
        magnitudes: [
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
            uncertainty: 0.1,
            n_used: 30,
            preferred: true,
          },
        ],
      })
    )
    const headline = {
      value: 7.15,
      type: "Mwp",
      lower_bound: false,
      warnings: [],
    }
    expect(currentMagnitude(mwp)).toEqual(headline)
    expect(currentMagnitude({ ...mwp, events: [] })).toEqual(headline)
  })

  it("carries a lower bound from the row, else from the preferred magnitude", () => {
    const saturated = withCurrentEvent(
      emptyEventView({
        magnitudes: [
          {
            mag_type: "Mw",
            value: 6.58,
            uncertainty: null,
            n_used: 9,
            lower_bound: true,
            out_of_region: false,
            bound_reason: "spectral_saturation",
          },
        ],
      })
    )
    const bound = { value: 6.58, type: "Mw", lower_bound: true }
    expect(saturated.events[0]?.magnitude).toEqual(bound)
    expect(currentMagnitude(saturated)).toEqual({ ...bound, warnings: [] })
    expect(currentMagnitude({ ...saturated, events: [] })).toEqual({
      ...bound,
      warnings: [],
    })
    // An older payload leaves the flag out: not a lower bound.
    const legacy = {
      ...saturated,
      events: [
        { ...saturated.events[0]!, magnitude: { value: 6.58, type: "Mw" } },
      ],
    }
    expect(currentMagnitude(legacy)?.lower_bound).toBe(false)
  })

  it("carries the warnings from the row, else from the preferred magnitude", () => {
    const few = { key: "event.mag_warning.few_stations", args: { n: "2" } }
    const flagged = withCurrentEvent(
      emptyEventView({
        magnitudes: [
          {
            mag_type: "Mw",
            value: 6.58,
            uncertainty: null,
            n_used: 2,
            lower_bound: true,
            bound_reason: "plateau_below_band",
            warnings: [few],
          },
        ],
      })
    )
    // The event's row keeps the headline's warnings.
    expect(flagged.events[0]?.magnitude).toEqual({
      value: 6.58,
      type: "Mw",
      lower_bound: true,
      warnings: [few],
    })
    const both = { value: 6.58, type: "Mw", lower_bound: true, warnings: [few] }
    expect(currentMagnitude(flagged)).toEqual(both)
    expect(currentMagnitude({ ...flagged, events: [] })).toEqual(both)
    // None: the same empty list every time, so a selector of it is stable.
    expect(currentMagnitude(located)?.warnings).toBe(
      currentMagnitude(located)?.warnings
    )
    expect(currentMagnitude(located)?.warnings).toEqual([])
  })

  it("is dirty when the current event or any other one is", () => {
    expect(deskDirty(null)).toBe(false)
    expect(deskDirty(located)).toBe(false)
    expect(deskDirty({ ...located, dirty: true })).toBe(true)
    const other = {
      ...located,
      events: [
        ...located.events,
        { ...located.events[0]!, id: "e2", dirty: true },
      ],
    }
    expect(deskDirty(other)).toBe(true)
  })
})

describe("roleChipView", () => {
  it("writes the window number, the magnitude and the unsaved state", () => {
    const view = roleChipView(
      { number: 1, magnitude: { value: 3.42, type: "ML" }, dirty: true },
      tw
    )
    expect(view.text).toBe("審閱 #1 ML 3.4 ● 未儲存")
    expect(view).toMatchObject({
      role: "審閱 #1",
      magnitude: "ML 3.4",
      unsaved: "未儲存",
    })
  })

  it("shows only what exists: no event is the window alone", () => {
    expect(
      roleChipView({ number: 2, magnitude: null, dirty: false }, tw).text
    ).toBe("審閱 #2")
    expect(
      roleChipView(
        { number: 2, magnitude: { value: 4.05, type: "Mw" }, dirty: false },
        en
      ).text
    ).toBe("Review #2 Mw 4.0")
    expect(
      roleChipView({ number: null, magnitude: null, dirty: true }, en).text
    ).toBe("Review ● Unsaved")
    expect(
      roleChipView(
        {
          number: 3,
          magnitude: { value: Number.NaN, type: "ML" },
          dirty: false,
        },
        tw
      ).magnitude
    ).toBeNull()
  })

  it("shows a catalogue reference's magnitude while the desk has none of its own", () => {
    const reference = { value: 5.62, type: "mww" }
    const view = roleChipView(
      { number: 1, magnitude: null, reference, dirty: false },
      tw
    )
    expect(view.text).toBe("審閱 #1 mww 5.6")
    expect(view.fromReference).toBe(true)
    // A catalogue without a magnitude type, or without a magnitude.
    expect(
      roleChipView(
        {
          number: 1,
          magnitude: null,
          reference: { value: 4.1, type: null },
          dirty: false,
        },
        en
      ).text
    ).toBe("Review #1 M 4.1")
    const none = roleChipView(
      {
        number: 1,
        magnitude: null,
        reference: { value: null, type: "ML" },
        dirty: false,
      },
      en
    )
    expect(none.text).toBe("Review #1")
    expect(none.fromReference).toBe(false)
  })

  it("prefers the desk's own magnitude over the catalogue reference", () => {
    const view = roleChipView(
      {
        number: 1,
        magnitude: { value: 3.42, type: "ML" },
        reference: { value: 5.62, type: "mww" },
        dirty: true,
      },
      tw
    )
    expect(view.text).toBe("審閱 #1 ML 3.4 ● 未儲存")
    expect(view.fromReference).toBe(false)
    expect(
      roleChipView(
        { number: 1, magnitude: { value: 3.42, type: "ML" }, dirty: false },
        tw
      ).fromReference
    ).toBe(false)
  })

  it("carries the desk's own magnitude's warnings, never the catalogue's", () => {
    const few = { key: "event.mag_warning.few_stations", args: { n: "2" } }
    const view = roleChipView(
      {
        number: 1,
        magnitude: {
          value: 6.58,
          type: "Mw",
          lower_bound: true,
          warnings: [few],
        },
        dirty: false,
      },
      tw
    )
    expect(view.text).toBe("審閱 #1 Mw ≥6.6")
    expect([view.lowerBound, view.warnings]).toEqual([true, [few]])
    expect(
      roleChipView(
        { number: 1, magnitude: { value: 3.42, type: "ML" }, dirty: false },
        tw
      ).warnings
    ).toEqual([])
    expect(
      roleChipView(
        {
          number: 1,
          magnitude: null,
          reference: { value: 7.1, type: "mww" },
          dirty: false,
        },
        tw
      ).warnings
    ).toEqual([])
  })

  it("glues ≥ to a lower-bound magnitude, never to the catalogue's", () => {
    const view = roleChipView(
      {
        number: 1,
        magnitude: { value: 6.58, type: "Mw", lower_bound: true },
        dirty: false,
      },
      tw
    )
    expect(view.magnitude).toBe("Mw ≥6.6")
    expect(view.text).toBe("審閱 #1 Mw ≥6.6")
    expect(view.lowerBound).toBe(true)
    const own = roleChipView(
      {
        number: 1,
        magnitude: { value: 6.58, type: "Mw", lower_bound: false },
        dirty: false,
      },
      en
    )
    expect([own.magnitude, own.lowerBound]).toEqual(["Mw 6.6", false])
    const reference = roleChipView(
      {
        number: 1,
        magnitude: null,
        reference: { value: 7.1, type: "mww" },
        dirty: false,
      },
      en
    )
    expect([reference.magnitude, reference.lowerBound]).toEqual([
      "mww 7.1",
      false,
    ])
  })
})

function history(
  state: HistoryView["state"],
  extra: Partial<HistoryView> = {}
): HistoryView {
  return {
    state,
    t0: T0,
    t1: T1,
    channels: [],
    traces: 0,
    error: null,
    ...extra,
  }
}

const NACB_SSLB = ["NACB", "SSLB"].flatMap((sta) =>
  ["BHZ", "BHN", "BHE"].map((cha) => ({ net: "TW", sta, loc: "", cha }))
)

function chip(input: Partial<ScopeChipInput>, t = tw) {
  return scopeChipView(
    {
      scope: null,
      history: null,
      mseed: null,
      offsetSeconds: TAIPEI,
      ...input,
    },
    t
  )
}

describe("scopeChipView", () => {
  const auto = {
    kind: "auto" as const,
    id: "qn-a",
    t0: T0,
    t1: T1,
    stations: 8,
  }

  it("names a handed-off automatic event, its stations and window", () => {
    const view = chip({ scope: auto })
    expect(view.text).toBe("自動事件 qn-a · 8 站 · 03:42:50–03:45:50")
    // Asked for, not reported by the engine yet: no progress.
    expect(view).toMatchObject({
      kind: "auto",
      state: "requested",
      status: null,
      fraction: null,
    })
  })

  it("shows the engine's real progress while it reports the fetch", () => {
    const counted = chip({
      scope: auto,
      history: history("loading", {
        progress: {
          stage: "waveforms",
          done: 3,
          total: 8,
          elapsed_s: 2,
          eta_s: 4,
        },
      }),
    })
    expect(counted.state).toBe("loading")
    expect(counted.status).toBe("撈取中 3 / 8 · 38%")
    expect(counted.fraction).toBe(3 / 8)
    expect(counted.text).toBe(
      "自動事件 qn-a · 8 站 · 03:42:50–03:45:50 · 撈取中 3 / 8 · 38%"
    )
    // No total yet: it says so, with no number (the bar only pulses).
    const unknown = chip({ scope: auto, history: history("loading") })
    expect(unknown.status).toBe("撈取中…")
    expect(unknown.fraction).toBeNull()
  })

  it("counts the stations that loaded once the fetch lands, and says a failure", () => {
    const ready = chip({
      scope: auto,
      history: history("ready", { channels: NACB_SSLB }),
    })
    expect(ready.text).toBe("自動事件 qn-a · 2 站 · 03:42:50–03:45:50")
    expect(ready.state).toBe("ready")
    const failed = chip({
      scope: auto,
      history: history("error", { error: "no data" }),
    })
    expect(failed.text).toBe(
      "自動事件 qn-a · 8 站 · 03:42:50–03:45:50 · 撈取失敗"
    )
    expect(failed.state).toBe("error")
  })

  it("names catalogue and saved events and a history query the same way", () => {
    expect(
      chip({ scope: { ...auto, kind: "catalog", id: "us7000abcd" } }).text
    ).toBe("目錄地震 us7000abcd · 8 站 · 03:42:50–03:45:50")
    expect(
      chip({ scope: { ...auto, kind: "saved", id: "early.json", stations: 1 } })
        .text
    ).toBe("已存事件 early.json · 1 站 · 03:42:50–03:45:50")
    expect(
      chip({ scope: { kind: "query", t0: T0, t1: T1, stations: 3 } }, en).text
    ).toBe("History query · 3 stations · 03:42:50–03:45:50")
  })

  it("shows a fetch over another window as a history query", () => {
    const other = chip({
      scope: auto,
      history: history("loading", { t0: T0 + 3600, t1: T1 + 3600 }),
    })
    expect(other.kind).toBe("query")
    expect(other.text).toBe("歷史查詢 · 04:42:50–04:45:50 · 撈取中…")
    expect(
      chip({ history: history("ready", { channels: NACB_SSLB }) }).text
    ).toBe("歷史查詢 · 2 站 · 03:42:50–03:45:50")
  })

  it("names loaded files, and nothing before anything loads", () => {
    const mseed = {
      files: ["a.mseed", "b.mseed"],
      channels: NACB_SSLB,
      t0: T0,
      t1: T1,
    }
    expect(chip({ scope: { kind: "file" }, mseed }).text).toBe(
      "已載入 2 檔 · 6 頻道 · 03:42:50–03:45:50"
    )
    // Files after a query: the files are what loaded last.
    expect(
      chip({ scope: { kind: "file" }, mseed, history: history("ready") }).kind
    ).toBe("file")
    const none = chip({})
    expect(none).toMatchObject({ kind: "none", state: "none" })
    expect(none.text).toBe("尚未載入資料")
    expect(chip({}, en).text).toBe("No data loaded")
  })
})
