import { describe, expect, it } from "vitest"

import {
  DEFAULT_MONITOR_SETTINGS,
  defaultConfigView,
  type MonitorSettings,
} from "@/engine/client.ts"
import type { KeyValueStore } from "../workspace.ts"
import { LEGACY_SECTIONS, legacyImportOf } from "./index.ts"
import section, {
  MONITOR_SETTINGS_KEY,
  readMonitorSettings,
  sanitizeMonitorSettings,
} from "./monitor.section.ts"

function memoryStorage(initial: Record<string, string> = {}) {
  const data = new Map(Object.entries(initial))
  const writes: string[] = []
  const storage: KeyValueStore = {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => {
      writes.push(key)
      data.set(key, value)
    },
  }
  return { data, writes, storage }
}

const CUSTOM: MonitorSettings = {
  step_s: 20,
  window_s: 300,
  notify_magnitude: 3.5,
  sound: true,
  popup: false,
  autostart: false,
  exclude: ["TW.NACB", "IU.TATO"],
}

describe("the monitor section", () => {
  it("is found by the loader and imports qn.monitor.v4 as stored", () => {
    expect(LEGACY_SECTIONS).toContain(section)
    const { storage, writes } = memoryStorage({
      [MONITOR_SETTINGS_KEY]: JSON.stringify(CUSTOM),
    })
    expect(
      legacyImportOf(defaultConfigView(), LEGACY_SECTIONS, storage)
    ).toContainEqual({ section: "monitor", data: CUSTOM })
    expect(writes).toEqual([])
  })

  it("imports the defaults when nothing or garbage is stored", () => {
    expect(section.collect(null)).toEqual(DEFAULT_MONITOR_SETTINGS)
    expect(readMonitorSettings(memoryStorage().storage)).toEqual(
      DEFAULT_MONITOR_SETTINGS
    )
    for (const text of ["{oops", "[1]", "null", "7"]) {
      expect(
        readMonitorSettings(
          memoryStorage({ [MONITOR_SETTINGS_KEY]: text }).storage
        )
      ).toEqual(DEFAULT_MONITOR_SETTINGS)
    }
    const throwing: KeyValueStore = {
      getItem: () => {
        throw new Error("blocked")
      },
      setItem: () => {
        throw new Error("blocked")
      },
    }
    expect(readMonitorSettings(throwing)).toEqual(DEFAULT_MONITOR_SETTINGS)
  })

  it("migrates v1 15 s/240 s and v2 3600 s defaults to 30 s/300 s, keeps the rest, and writes nothing", () => {
    const v1 = memoryStorage({
      "qn.monitor.v1": JSON.stringify({
        step_s: 15,
        window_s: 240,
        notify_magnitude: 2.5,
        sound: true,
        autostart: false,
        exclude: ["TW.KMNB"],
      }),
    })
    expect(readMonitorSettings(v1.storage)).toEqual({
      step_s: 30,
      window_s: 300,
      notify_magnitude: 2.5,
      sound: true,
      popup: true,
      autostart: true,
      exclude: ["TW.KMNB"],
    })
    expect(v1.writes).toEqual([])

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
    expect(readMonitorSettings(v2Default.storage)).toMatchObject({
      step_s: 30,
      window_s: 300,
      autostart: true,
    })
  })

  it("keeps custom v1/v2 values and lets a newer key win", () => {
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
    expect(readMonitorSettings(customV1.storage)).toMatchObject({
      step_s: 20,
      window_s: 600,
      autostart: true,
    })

    const partialV1 = memoryStorage({
      "qn.monitor.v1": JSON.stringify({ step_s: 20, window_s: 240 }),
    })
    expect(readMonitorSettings(partialV1.storage)).toMatchObject({
      step_s: 20,
      window_s: 300,
    })

    const v3OverV1 = memoryStorage({
      "qn.monitor.v1": JSON.stringify({ step_s: 20 }),
      "qn.monitor.v3": JSON.stringify({ step_s: 40, autostart: false }),
    })
    expect(readMonitorSettings(v3OverV1.storage)).toMatchObject({
      step_s: 40,
      autostart: true,
    })

    // A v4 15 s/240 s is a choice, not an old default: kept as it is.
    const explicitV4 = memoryStorage({
      "qn.monitor.v1": JSON.stringify({ step_s: 15, window_s: 240 }),
      [MONITOR_SETTINGS_KEY]: JSON.stringify({
        ...DEFAULT_MONITOR_SETTINGS,
        step_s: 15,
        window_s: 240,
        autostart: false,
      }),
    })
    expect(readMonitorSettings(explicitV4.storage)).toMatchObject({
      step_s: 15,
      window_s: 240,
      autostart: false,
    })
  })

  it("falls back field by field within the ranges the page accepted", () => {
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
    expect(
      sanitizeMonitorSettings({ notify_magnitude: 3.45, exclude: ["tw.nacb"] })
    ).toMatchObject({ notify_magnitude: 3.5, exclude: ["TW.NACB"] })
    // Everything it gives is within the engine's ranges too.
    const limits = defaultConfigView().limits.monitor
    for (const raw of [
      { step_s: 300, window_s: 3600, notify_magnitude: 9 },
      { step_s: 5, window_s: 60, notify_magnitude: 0 },
      { step_s: 1, window_s: 30, notify_magnitude: -5 },
    ]) {
      const out = sanitizeMonitorSettings(raw)
      expect(out.step_s).toBeGreaterThanOrEqual(limits.step_s[0])
      expect(out.step_s).toBeLessThanOrEqual(limits.step_s[1])
      expect(out.window_s).toBeGreaterThanOrEqual(limits.window_s[0])
      expect(out.window_s).toBeLessThanOrEqual(limits.window_s[1])
      expect(out.notify_magnitude).toBeGreaterThanOrEqual(
        limits.notify_magnitude[0]
      )
      expect(out.notify_magnitude).toBeLessThanOrEqual(
        limits.notify_magnitude[1]
      )
    }
  })
})
