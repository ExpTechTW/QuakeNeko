import { describe, expect, it } from "vitest"

import {
  DEFAULT_TAIWAN_SOURCE,
  historySourcesOf,
  isDefaultSingleTaiwan,
  normalizeSource,
  readSources,
  SOURCES_STORAGE_KEY,
  writeSources,
  type DataSourceConfig,
} from "./sources.ts"

function memStorage(initial: Record<string, string> = {}) {
  const map = new Map(Object.entries(initial))
  return {
    getItem(k: string) {
      return map.get(k) ?? null
    },
    setItem(k: string, v: string) {
      map.set(k, v)
    },
  }
}

describe("sources config", () => {
  it("defaults to EarthScope Taiwan when storage is missing or invalid", () => {
    expect(readSources(null)).toEqual([DEFAULT_TAIWAN_SOURCE])
    expect(readSources(memStorage({ [SOURCES_STORAGE_KEY]: "{" }))).toEqual([
      DEFAULT_TAIWAN_SOURCE,
    ])
    expect(isDefaultSingleTaiwan(readSources(null))).toBe(true)
  })

  it("round-trips multiple protocols and clamps poll interval", () => {
    const storage = memStorage()
    const list: DataSourceConfig[] = [
      DEFAULT_TAIWAN_SOURCE,
      normalizeSource(
        {
          id: "geofon",
          name: "GEOFON",
          protocol: "seedlink",
          endpoint: "geofon.gfz-potsdam.de:18000",
          fdsn: "https://geofon.gfz-potsdam.de",
          filter: "GE.*.*.BHZ",
        },
        "geofon"
      )!,
      normalizeSource(
        {
          id: "wws",
          name: "Local WWS",
          protocol: "winston",
          endpoint: "127.0.0.1:16022",
          poll_secs: 1,
        },
        "wws"
      )!,
    ]
    writeSources(list, storage)
    const back = readSources(storage)
    expect(back).toHaveLength(3)
    expect(back[2]?.poll_secs).toBe(3)
    expect(isDefaultSingleTaiwan(back)).toBe(false)
  })

  it("extracts historical query sources from FDSN, WaveServer, and paired SeedLink", () => {
    const list: DataSourceConfig[] = [
      DEFAULT_TAIWAN_SOURCE,
      {
        id: "wws",
        name: "Local WWS",
        protocol: "winston",
        enabled: true,
        endpoint: "127.0.0.1:16022",
        fdsn: "",
        discover_taiwan: false,
        filter: "TW.*.*.BHZ",
        poll_secs: 5,
      },
      {
        id: "sl-nofdsn",
        name: "Bare SeedLink",
        protocol: "seedlink",
        enabled: true,
        endpoint: "127.0.0.1:18000",
        fdsn: "",
        discover_taiwan: false,
        filter: "",
        poll_secs: 10,
      },
    ]
    const history = historySourcesOf(list)
    expect(history.map((h) => [h.protocol, h.endpoint])).toEqual([
      ["fdsn", "https://service.earthscope.org"],
      ["winston", "127.0.0.1:16022"],
    ])
  })
})
