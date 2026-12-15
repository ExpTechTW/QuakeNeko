import { describe, expect, it } from "vitest"

import {
  defaultConfigView,
  type MonitorLimits,
  type MonitorSettings,
} from "@/engine/client.ts"
import {
  checkExclude,
  checkStep,
  checkThreshold,
  checkWindow,
  configureCommand,
  excludeText,
  sameMonitorSettings,
} from "./settings.ts"

/** Narrow ranges, so every bound below is the injected one. */
const LIMITS: MonitorLimits = {
  step_s: [5, 300],
  window_s: [60, 3600],
  notify_magnitude: [0, 9],
}

/** What the engine sends today (`MonitorSettings::validate`). */
const ENGINE = defaultConfigView().limits.monitor

const CUSTOM: MonitorSettings = {
  step_s: 20,
  window_s: 300,
  notify_magnitude: 3.5,
  sound: true,
  popup: true,
  autostart: true,
  exclude: ["TW.NACB", "IU.TATO"],
}

describe("validation against the engine's limits", () => {
  it("takes whole cycle seconds in range and says why otherwise", () => {
    expect(checkStep("15", LIMITS)).toEqual({ value: 15 })
    expect(checkStep(" 300 ", LIMITS)).toEqual({ value: 300 })
    expect(checkStep("", LIMITS)).toEqual({
      error: { key: "monitor.invalid_number", args: {} },
    })
    expect(checkStep("abc", LIMITS)).toEqual({
      error: { key: "monitor.invalid_number", args: {} },
    })
    expect(checkStep("12.5", LIMITS)).toEqual({
      error: { key: "monitor.invalid_integer", args: {} },
    })
    expect(checkStep("4", LIMITS)).toEqual({
      error: { key: "monitor.invalid_range", args: { min: "5", max: "300" } },
    })
    expect(checkStep("301", LIMITS)).toMatchObject({
      error: { key: "monitor.invalid_range" },
    })
  })

  it("keeps the window at least two cycles long", () => {
    expect(checkWindow("240", 15, LIMITS)).toEqual({ value: 240 })
    expect(checkWindow("60", 30, LIMITS)).toEqual({ value: 60 })
    expect(checkWindow("100", 60, LIMITS)).toEqual({
      error: { key: "monitor.invalid_window_step", args: { min: "120" } },
    })
    expect(checkWindow("59", 15, LIMITS)).toEqual({
      error: { key: "monitor.invalid_range", args: { min: "60", max: "3600" } },
    })
    expect(checkWindow("3600", 30, LIMITS)).toEqual({ value: 3600 })
    expect(checkWindow("3700", 15, LIMITS)).toMatchObject({
      error: { key: "monitor.invalid_range" },
    })
    expect(checkWindow("240.5", 15, LIMITS)).toMatchObject({
      error: { key: "monitor.invalid_integer" },
    })
  })

  it("takes a threshold in range, rounded to one decimal", () => {
    expect(checkThreshold("3", LIMITS)).toEqual({ value: 3 })
    expect(checkThreshold("3.45", LIMITS)).toEqual({ value: 3.5 })
    expect(checkThreshold("0", LIMITS)).toEqual({ value: 0 })
    expect(checkThreshold("9", LIMITS)).toEqual({ value: 9 })
    expect(checkThreshold("-0.1", LIMITS)).toEqual({
      error: { key: "monitor.invalid_range", args: { min: "0", max: "9" } },
    })
    expect(checkThreshold("", LIMITS)).toMatchObject({
      error: { key: "monitor.invalid_number" },
    })
  })

  it("follows whatever limits the engine sends, never its own", () => {
    expect(ENGINE).toEqual({
      step_s: [1, 600],
      window_s: [30, 3600],
      notify_magnitude: [-5, 10],
    })
    // Within the engine's ranges, outside the page's old ones.
    expect(checkStep("1", ENGINE)).toEqual({ value: 1 })
    expect(checkStep("600", ENGINE)).toEqual({ value: 600 })
    expect(checkStep("0", ENGINE)).toEqual({
      error: { key: "monitor.invalid_range", args: { min: "1", max: "600" } },
    })
    expect(checkWindow("30", 15, ENGINE)).toEqual({ value: 30 })
    expect(checkWindow("29", 10, ENGINE)).toEqual({
      error: { key: "monitor.invalid_range", args: { min: "30", max: "3600" } },
    })
    expect(checkThreshold("-5", ENGINE)).toEqual({ value: -5 })
    expect(checkThreshold("10", ENGINE)).toEqual({ value: 10 })
    expect(checkThreshold("10.5", ENGINE)).toEqual({
      error: { key: "monitor.invalid_range", args: { min: "-5", max: "10" } },
    })
    // Other limits, other answers.
    const tight: MonitorLimits = {
      step_s: [10, 20],
      window_s: [100, 200],
      notify_magnitude: [2, 4],
    }
    expect(checkStep("30", tight)).toMatchObject({
      error: { args: { min: "10", max: "20" } },
    })
    expect(checkWindow("300", 10, tight)).toMatchObject({
      error: { args: { min: "100", max: "200" } },
    })
    expect(checkThreshold("1", tight)).toMatchObject({
      error: { args: { min: "2", max: "4" } },
    })
  })

  it("reads NET.STA codes, upper-cased and without duplicates", () => {
    expect(checkExclude("")).toEqual({ value: [] })
    expect(checkExclude(" tw.nacb, IU.TATO ,TW.NACB")).toEqual({
      value: ["TW.NACB", "IU.TATO"],
    })
    expect(checkExclude("TW.NACB\nTW.KMNB  TW.SSLB")).toEqual({
      value: ["TW.NACB", "TW.KMNB", "TW.SSLB"],
    })
    expect(checkExclude("TW.NACB, NACB")).toEqual({
      error: { key: "monitor.invalid_station", args: { code: "NACB" } },
    })
    expect(checkExclude("TW.NACB.BHZ")).toMatchObject({
      error: { key: "monitor.invalid_station" },
    })
    expect(excludeText(["TW.NACB", "IU.TATO"])).toBe("TW.NACB, IU.TATO")
    expect(checkExclude(excludeText(CUSTOM.exclude))).toEqual({
      value: CUSTOM.exclude,
    })
  })
})

describe("settings and the command", () => {
  it("compares settings by value", () => {
    expect(
      sameMonitorSettings(CUSTOM, { ...CUSTOM, exclude: [...CUSTOM.exclude] })
    ).toBe(true)
    expect(sameMonitorSettings(CUSTOM, { ...CUSTOM, sound: false })).toBe(false)
    expect(sameMonitorSettings(CUSTOM, { ...CUSTOM, popup: false })).toBe(false)
    expect(
      sameMonitorSettings(CUSTOM, { ...CUSTOM, exclude: ["TW.NACB"] })
    ).toBe(false)
  })

  it("configures with every setting, as a copy", () => {
    const cmd = configureCommand(CUSTOM)
    expect(cmd).toEqual({ type: "monitor_configure", ...CUSTOM })
    if (cmd.type === "monitor_configure") {
      expect(cmd.exclude).not.toBe(CUSTOM.exclude)
    }
  })
})
