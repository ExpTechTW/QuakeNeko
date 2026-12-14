import { describe, expect, it } from "vitest"

import {
  DEFAULT_MONITOR_SETTINGS,
  type MonitorCommand,
  type MonitorSettings,
} from "@/engine/client.ts"
import {
  checkExclude,
  checkStep,
  checkThreshold,
  checkWindow,
  configureCommand,
  excludeText,
  MONITOR_SETTINGS_KEY,
  readMonitorSettings,
  sameMonitorSettings,
  sanitizeMonitorSettings,
  startMonitorOnce,
  startupCommands,
  writeMonitorSettings,
} from "./settings.ts"

function memoryStorage(initial: Record<string, string> = {}) {
  const data = new Map(Object.entries(initial))
  return {
    data,
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => {
      data.set(key, value)
    },
  }
}

const CUSTOM: MonitorSettings = {
  step_s: 20,
  window_s: 300,
  notify_magnitude: 3.5,
  sound: true,
  popup: true,
  autostart: true,
  exclude: ["TW.NACB", "IU.TATO"],
}

describe("validation", () => {
  it("takes whole cycle seconds in range and says why otherwise", () => {
    expect(checkStep("15")).toEqual({ value: 15 })
    expect(checkStep(" 300 ")).toEqual({ value: 300 })
    expect(checkStep("")).toEqual({
      error: { key: "monitor.invalid_number", args: {} },
    })
    expect(checkStep("abc")).toEqual({
      error: { key: "monitor.invalid_number", args: {} },
    })
    expect(checkStep("12.5")).toEqual({
      error: { key: "monitor.invalid_integer", args: {} },
    })
    expect(checkStep("4")).toEqual({
      error: { key: "monitor.invalid_range", args: { min: "5", max: "300" } },
    })
    expect(checkStep("301")).toMatchObject({
      error: { key: "monitor.invalid_range" },
    })
  })

  it("keeps the window at least two cycles long", () => {
    expect(checkWindow("240", 15)).toEqual({ value: 240 })
    expect(checkWindow("60", 30)).toEqual({ value: 60 })
    expect(checkWindow("100", 60)).toEqual({
      error: { key: "monitor.invalid_window_step", args: { min: "120" } },
    })
    expect(checkWindow("59", 15)).toEqual({
      error: { key: "monitor.invalid_range", args: { min: "60", max: "3600" } },
    })
    expect(checkWindow("3600", 30)).toEqual({ value: 3600 })
    expect(checkWindow("3700", 15)).toMatchObject({
      error: { key: "monitor.invalid_range" },
    })
    expect(checkWindow("240.5", 15)).toMatchObject({
      error: { key: "monitor.invalid_integer" },
    })
  })

  it("takes a threshold from 0 to 9, rounded to one decimal", () => {
    expect(checkThreshold("3")).toEqual({ value: 3 })
    expect(checkThreshold("3.45")).toEqual({ value: 3.5 })
    expect(checkThreshold("0")).toEqual({ value: 0 })
    expect(checkThreshold("9")).toEqual({ value: 9 })
    expect(checkThreshold("-0.1")).toEqual({
      error: { key: "monitor.invalid_range", args: { min: "0", max: "9" } },
    })
    expect(checkThreshold("")).toMatchObject({
      error: { key: "monitor.invalid_number" },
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

describe("persistence", () => {
  it("defaults when nothing or garbage is stored", () => {
    expect(readMonitorSettings(null)).toEqual(DEFAULT_MONITOR_SETTINGS)
    expect(readMonitorSettings(memoryStorage())).toEqual(
      DEFAULT_MONITOR_SETTINGS
    )
    expect(
      readMonitorSettings(memoryStorage({ [MONITOR_SETTINGS_KEY]: "{oops" }))
    ).toEqual(DEFAULT_MONITOR_SETTINGS)
    expect(
      readMonitorSettings(memoryStorage({ [MONITOR_SETTINGS_KEY]: "[1]" }))
    ).toEqual(DEFAULT_MONITOR_SETTINGS)
    const throwing = {
      getItem: () => {
        throw new Error("blocked")
      },
      setItem: () => {
        throw new Error("blocked")
      },
    }
    expect(readMonitorSettings(throwing)).toEqual(DEFAULT_MONITOR_SETTINGS)
    expect(() => writeMonitorSettings(CUSTOM, throwing)).not.toThrow()
  })

  it("round-trips the settings", () => {
    const storage = memoryStorage()
    writeMonitorSettings(CUSTOM, storage)
    expect(JSON.parse(storage.data.get(MONITOR_SETTINGS_KEY) ?? "")).toEqual(
      CUSTOM
    )
    expect(readMonitorSettings(storage)).toEqual(CUSTOM)
  })

  it("migrates legacy v1 15s/240s and v2 3600s defaults to 30s/300s while preserving preferences", () => {
    const storage = memoryStorage({
      "qn.monitor.v1": JSON.stringify({
        step_s: 15,
        window_s: 240,
        notify_magnitude: 2.5,
        sound: true,
        autostart: true,
        exclude: ["TW.KMNB"],
      }),
    })
    expect(readMonitorSettings(storage)).toEqual({
      step_s: 30,
      window_s: 300,
      notify_magnitude: 2.5,
      sound: true,
      popup: true,
      autostart: true,
      exclude: ["TW.KMNB"],
    })
    expect(storage.data.has(MONITOR_SETTINGS_KEY)).toBe(true)

    const v2Default = memoryStorage({
      "qn.monitor.v2": JSON.stringify({
        step_s: 30,
        window_s: 3600,
        notify_magnitude: 3,
        sound: false,
        autostart: true,
        exclude: [],
      }),
    })
    expect(readMonitorSettings(v2Default)).toMatchObject({
      step_s: 30,
      window_s: 300,
      autostart: true,
    })
  })

  it("preserves custom v1/v2 values and lets v3 override legacy keys", () => {
    const customV1 = memoryStorage({
      "qn.monitor.v1": JSON.stringify({
        step_s: 20,
        window_s: 600,
        notify_magnitude: 3,
        sound: false,
        autostart: true,
        exclude: [],
      }),
    })
    expect(readMonitorSettings(customV1)).toMatchObject({
      step_s: 20,
      window_s: 600,
      autostart: true,
    })

    const partialV1 = memoryStorage({
      "qn.monitor.v1": JSON.stringify({ step_s: 20, window_s: 240 }),
    })
    expect(readMonitorSettings(partialV1)).toMatchObject({
      step_s: 20,
      window_s: 300,
    })

    // Once v3 is written, an explicit 15s/240s choice is respected and not re-migrated.
    const explicitV3 = memoryStorage({
      "qn.monitor.v1": JSON.stringify({ step_s: 15, window_s: 240 }),
      [MONITOR_SETTINGS_KEY]: JSON.stringify({
        ...DEFAULT_MONITOR_SETTINGS,
        step_s: 15,
        window_s: 240,
      }),
    })
    expect(readMonitorSettings(explicitV3)).toMatchObject({
      step_s: 15,
      window_s: 240,
    })
  })

  it("falls back field by field", () => {
    expect(
      sanitizeMonitorSettings({
        step_s: 2,
        window_s: 600,
        notify_magnitude: "4",
        sound: "yes",
        autostart: true,
        exclude: ["TW.NACB", 7, "bad code"],
      })
    ).toEqual({ ...DEFAULT_MONITOR_SETTINGS, window_s: 600, autostart: true })
    expect(
      sanitizeMonitorSettings({ step_s: 300, window_s: 240 })
    ).toMatchObject({ step_s: 300, window_s: 600 })
  })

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
})

describe("commands", () => {
  it("configures with every setting, then starts only with autostart", () => {
    expect(configureCommand(CUSTOM)).toEqual({
      type: "monitor_configure",
      ...CUSTOM,
    })
    expect(startupCommands(CUSTOM).map((cmd) => cmd.type)).toEqual([
      "monitor_configure",
      "monitor_start",
    ])
    expect(
      startupCommands(DEFAULT_MONITOR_SETTINGS).map((cmd) => cmd.type)
    ).toEqual(["monitor_configure", "monitor_start"])
    expect(
      startupCommands({
        ...DEFAULT_MONITOR_SETTINGS,
        autostart: false,
      }).map((cmd) => cmd.type)
    ).toEqual(["monitor_configure"])
  })

  it("sends the startup commands once per engine, in order", async () => {
    const sent: MonitorCommand[] = []
    const engine = {
      monitor: (cmd: MonitorCommand) => {
        sent.push(cmd)
        return Promise.resolve()
      },
    }
    await startMonitorOnce(engine, CUSTOM)
    await startMonitorOnce(engine, CUSTOM)
    expect(sent.map((cmd) => cmd.type)).toEqual([
      "monitor_configure",
      "monitor_start",
    ])
  })

  it("does not start when the engine refuses the settings", async () => {
    const sent: string[] = []
    const engine = {
      monitor: (cmd: MonitorCommand) => {
        sent.push(cmd.type)
        return cmd.type === "monitor_configure"
          ? Promise.reject(new Error("bad settings"))
          : Promise.resolve()
      },
    }
    await expect(startMonitorOnce(engine, CUSTOM)).rejects.toThrow(
      "bad settings"
    )
    expect(sent).toEqual(["monitor_configure"])
  })
})
