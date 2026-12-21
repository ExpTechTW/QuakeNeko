import { expect, it } from "vitest"

import type { AutoEventItem } from "@/engine/client.ts"
import { fill, translate } from "@/i18n/index.ts"
import {
  alertBody,
  alertDepth,
  alertTitle,
  clockText,
  countText,
  depthText,
  latLonText,
  magnitudeBadge,
  magnitudeLabel,
  monitorActive,
  monitorStateKey,
  monitorTone,
  msText,
  originStamp,
  picksText,
  placeText,
  secondsText,
  stationsText,
  statusChip,
  windowText,
} from "./format.ts"

const TAIPEI = 8 * 3600
/** 2026-11-10 03:43:20 in Taipei. */
const AT = Date.UTC(2026, 10, 9, 19, 43, 20) / 1000

function item(extra: Partial<AutoEventItem> = {}): AutoEventItem {
  return {
    id: "a",
    status: "open",
    revision: 3,
    created_at: AT + 30,
    updated_at: AT + 60,
    origin: {
      time: AT,
      lat: 23.85,
      lon: 121.6,
      depth_km: 12.3,
      depth_fixed: false,
      depth_source: "free",
      rms: 0.2,
      quality: "B",
    },
    magnitude: { value: 3.4, type: "ML" },
    picks: 14,
    stations: 8,
    place: null,
    path: null,
    ...extra,
  }
}

const zhTW = (key: string, args: Record<string, string>) =>
  fill(translate("zh-TW", key), args)

it("gives each monitor state its LED tone, word and button", () => {
  expect(monitorTone("running")).toBe("ok")
  expect(monitorTone("stopped")).toBe("off")
  expect(monitorTone("no_data")).toBe("warn")
  expect(monitorTone("error")).toBe("danger")
  expect(monitorTone(null)).toBe("off")
  const words = (["running", "stopped", "no_data", "error"] as const).map(
    (state) => translate("zh-TW", monitorStateKey(state) ?? "")
  )
  expect(words).toEqual(["運作中", "已停止", "測站不足", "錯誤"])
  expect(monitorStateKey(null)).toBeNull()
  expect(monitorActive("running")).toBe(true)
  expect(monitorActive("no_data")).toBe(true)
  expect(monitorActive("error")).toBe(true)
  expect(monitorActive("stopped")).toBe(false)
  expect(monitorActive(null)).toBe(false)
})

it("formats the measured values, with an em dash for null", () => {
  expect(clockText(AT, TAIPEI)).toBe("03:43:20")
  expect(clockText(AT, 0)).toBe("19:43:20")
  expect(clockText(null, TAIPEI)).toBe("—")
  expect(stationsText(12, 18)).toBe("12 / 18")
  expect(msText(820.4)).toBe("820 ms")
  expect(msText(null)).toBe("—")
  expect(secondsText(3.25)).toBe("3.3 s")
  expect(secondsText(null)).toBe("—")
  expect(countText(14)).toBe("14")
  expect(countText(null)).toBe("—")
  expect(countText(Number.NaN)).toBe("—")
  expect(windowText(AT - 600, AT, TAIPEI)).toBe("03:33:20–03:43:20")
})

it("writes the row: magnitude badge, time, place or lat/lon, depth, picks", () => {
  expect(magnitudeBadge(item())).toBe("ML 3.4")
  expect(magnitudeBadge(item({ magnitude: { value: 2.96, type: "Mw" } }))).toBe(
    "Mw 3.0"
  )
  expect(magnitudeBadge(item({ magnitude: null }))).toBe("—")
  expect(originStamp(AT, TAIPEI)).toBe("11-10 03:43:20")
  expect(placeText(item())).toBe("23.85°N 121.60°E")
  expect(placeText(item({ place: "  花蓮縣秀林鄉  " }))).toBe("花蓮縣秀林鄉")
  expect(placeText(item({ place: "" }))).toBe("23.85°N 121.60°E")
  expect(latLonText(-23.851, -121.6)).toBe("23.85°S 121.60°W")
  expect(latLonText(null, 121)).toBe("—")
  expect(depthText(12.34)).toBe("12.3 km")
  expect(depthText(null)).toBe("—")
  expect(picksText(item())).toBe("14/8")
})

it("puts the revision on open events only", () => {
  const chip = (extra: Partial<AutoEventItem>) => {
    const message = statusChip(item(extra))
    return zhTW(message.key, message.args)
  }
  expect(chip({ status: "open", revision: 3 })).toBe("更新中 r3")
  expect(chip({ status: "final" })).toBe("定案")
  expect(chip({ status: "withdrawn" })).toBe("撤銷")
})

it("writes every magnitude as type, space, one decimal", () => {
  expect(magnitudeLabel(3.4, "ML")).toBe("ML 3.4")
  expect(magnitudeLabel(3.449, "ML")).toBe("ML 3.4")
  expect(magnitudeLabel(2.96, "Mw")).toBe("Mw 3.0")
  expect(magnitudeLabel(4.2, "mb")).toBe("mb 4.2")
  expect(magnitudeLabel(5, "  ML  ")).toBe("ML 5.0")
  // A blank or missing type is plain M.
  expect(magnitudeLabel(3.4, "")).toBe("M 3.4")
  expect(magnitudeLabel(3.4, "   ")).toBe("M 3.4")
  expect(magnitudeLabel(3.4, null)).toBe("M 3.4")
  expect(magnitudeLabel(3.4, undefined)).toBe("M 3.4")
  // Small events can be negative; one that rounds to zero has no sign.
  expect(magnitudeLabel(-0.3, "ML")).toBe("ML -0.3")
  expect(magnitudeLabel(-0.04, "ML")).toBe("ML 0.0")
  expect(magnitudeLabel(0, "ML")).toBe("ML 0.0")
  // No finite value is an em dash, whatever the type.
  expect(magnitudeLabel(null, "ML")).toBe("—")
  expect(magnitudeLabel(undefined, "ML")).toBe("—")
  expect(magnitudeLabel(Number.NaN, "ML")).toBe("—")
  expect(magnitudeLabel(Number.POSITIVE_INFINITY, "ML")).toBe("—")
  // The row badge and the alert title are the same text.
  expect(magnitudeBadge(item())).toBe(magnitudeLabel(3.4, "ML"))
  expect(alertTitle(item(), zhTW).startsWith(magnitudeBadge(item()))).toBe(true)
})

it("glues ≥ to the number of a lower-bound magnitude", () => {
  expect(magnitudeLabel(6.58, "Mw", true)).toBe("Mw ≥6.6")
  expect(magnitudeLabel(6.3, "Mpd", true)).toBe("Mpd ≥6.3")
  expect(magnitudeLabel(6.58, "Mw", false)).toBe("Mw 6.6")
  expect(magnitudeLabel(6.58, "Mw")).toBe("Mw 6.6")
  expect(magnitudeLabel(6.6, null, true)).toBe("M ≥6.6")
  expect(magnitudeLabel(-0.04, "ML", true)).toBe("ML ≥0.0")
  // No value: an em dash, never a bare ≥.
  expect(magnitudeLabel(null, "Mw", true)).toBe("—")
  expect(magnitudeLabel(Number.NaN, "Mw", true)).toBe("—")
  // The monitor's row badge and alert title carry the flag.
  const saturated = item({
    magnitude: { value: 6.58, type: "Mw", lower_bound: true },
  })
  expect(magnitudeBadge(saturated)).toBe("Mw ≥6.6")
  expect(alertTitle(saturated, zhTW)).toBe("Mw ≥6.6 自動定位")
  expect(
    magnitudeBadge(
      item({ magnitude: { value: 6.58, type: "Mw", lower_bound: false } })
    )
  ).toBe("Mw 6.6")
})

it("writes the alert title and body in the display zone", () => {
  expect(alertTitle(item(), zhTW)).toBe("ML 3.4 自動定位")
  expect(
    alertTitle(item({ magnitude: { value: 5.06, type: "Mw" } }), zhTW)
  ).toBe("Mw 5.1 自動定位")
  expect(alertTitle(item({ magnitude: null }), zhTW)).toBe("— 自動定位")
  expect(alertDepth(item(), zhTW)).toBe("深 12 km")
  expect(
    alertDepth(item({ origin: { ...item().origin, depth_km: 21.6 } }), zhTW)
  ).toBe("深 22 km")
  expect(
    alertDepth(
      item({ origin: { ...item().origin, depth_km: Number.NaN } }),
      zhTW
    )
  ).toBe("深 — km")
  expect(alertBody(item(), TAIPEI, zhTW)).toBe(
    "23.85°N 121.60°E · 深 12 km · 03:43:20"
  )
  expect(alertBody(item({ place: "花蓮縣秀林鄉" }), 0, zhTW)).toBe(
    "花蓮縣秀林鄉 · 深 12 km · 19:43:20"
  )
  const en = (key: string, args: Record<string, string>) =>
    fill(translate("en", key), args)
  expect(alertTitle(item(), en)).toBe("ML 3.4 automatic location")
  expect(alertBody(item(), TAIPEI, en)).toBe(
    "23.85°N 121.60°E · depth 12 km · 03:43:20"
  )
})
