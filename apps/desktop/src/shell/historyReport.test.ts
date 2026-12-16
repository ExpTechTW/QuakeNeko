import { expect, it } from "vitest"

import type { HistoryReportView } from "@/engine/client.ts"
import { translate } from "@/i18n/index.ts"
import {
  historyAttemptReason,
  historyReportRows,
  historyReportSummary,
  historyReportTitle,
} from "./historyReport.ts"

const zh = (key: string) => translate("zh-TW", key)
const en = (key: string) => translate("en", key)

/** The 2026-12-14 case: ExpTech stations failed, one fell back to EarthScope. */
const report: HistoryReportView = {
  requested: 41,
  loaded: 27,
  via_fallback: 1,
  missing: 14,
  stations: [
    {
      station: { net: "TW", sta: "NACB" },
      attempts: [
        {
          source_id: "exptech-studio-fdsn",
          source_name: "ExpTech Studio (FDSN)",
          outcome: "http",
          status: 500,
          detail: "Internal error",
        },
        {
          source_id: "earthscope-tw-fdsn",
          source_name: "EarthScope (FDSN)",
          outcome: "ok",
          status: null,
          detail: "",
        },
      ],
      loaded_from: "EarthScope (FDSN)",
    },
    {
      station: { net: "TW", sta: "YULB" },
      attempts: [
        {
          source_id: "exptech-studio-fdsn",
          source_name: "ExpTech Studio (FDSN)",
          outcome: "no_data",
          status: 204,
          detail: "",
        },
        {
          source_id: "earthscope-tw-fdsn",
          source_name: "",
          outcome: "timeout",
          status: null,
          detail: "transport error: timeout: global",
        },
      ],
      loaded_from: null,
    },
  ],
}

it("summarises missing and fallback stations next to the loaded summary", () => {
  expect(historyReportSummary(report, zh)).toEqual({
    missing: "14 站無資料",
    fallback: "1 站改由其他來源取得",
  })
  expect(historyReportSummary(report, en)).toEqual({
    missing: "14 stations without data",
    fallback: "1 stations from another source",
  })
  expect(
    historyReportSummary({ ...report, via_fallback: 0 }, zh)?.fallback
  ).toBeNull()
  expect(
    historyReportSummary({ ...report, missing: 0 }, zh)?.missing
  ).toBeNull()
})

it("shows nothing when every station loaded from its own source", () => {
  expect(historyReportSummary(null, zh)).toBeNull()
  expect(historyReportSummary(undefined, zh)).toBeNull()
  expect(
    historyReportSummary(
      { requested: 26, loaded: 26, via_fallback: 0, missing: 0, stations: [] },
      zh
    )
  ).toBeNull()
})

it("lists station → source → reason, stations without data first", () => {
  expect(historyReportTitle(report, zh)).toBe("撈取結果 · 27/41 站有資料")
  expect(historyReportRows(report, zh)).toEqual([
    {
      station: "TW.YULB",
      verdict: "無資料",
      missing: true,
      attempts: [
        {
          source: "ExpTech Studio (FDSN)",
          reason: "無資料（HTTP 204）",
          detail: "",
        },
        {
          // No display name: the id stands in.
          source: "earthscope-tw-fdsn",
          reason: "逾時",
          detail: "transport error: timeout: global",
        },
      ],
    },
    {
      station: "TW.NACB",
      verdict: "改由 EarthScope (FDSN) 取得",
      missing: false,
      attempts: [
        {
          source: "ExpTech Studio (FDSN)",
          reason: "HTTP 500",
          detail: "Internal error",
        },
      ],
    },
  ])
})

it("names every outcome in words", () => {
  const reason = (outcome: string, status: number | null = null) =>
    historyAttemptReason({ outcome: outcome as "ok", status }, zh)
  expect(reason("ok")).toBe("有資料")
  expect(reason("no_data", 404)).toBe("無資料（HTTP 404）")
  expect(reason("no_data")).toBe("無資料")
  expect(reason("http", 503)).toBe("HTTP 503")
  expect(reason("transport")).toBe("連線失敗")
  expect(reason("timeout")).toBe("逾時")
  expect(reason("empty")).toBe("時間窗內沒有樣本")
  expect(reason("no_channels")).toBe("測站服務查無可用頻道")
  expect(reason("error")).toBe("錯誤")
})
