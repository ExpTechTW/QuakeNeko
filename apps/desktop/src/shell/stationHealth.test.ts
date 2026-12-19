import { expect, it } from "vitest"

import type { Station } from "@/engine/client.ts"
import { CHANNEL_STATUS_ORDER } from "@/wave/rows.ts"
import {
  filterByHealth,
  HEALTH_LEVELS,
  healthByStation,
  healthCounts,
  healthLevel,
  stationHealth,
  toggleHealthFilter,
  type HealthContext,
} from "./stationHealth.ts"

/** A station at Nanao; `channels` are `LOC.CHA`, all with a response. */
function station(
  sta: string,
  channels: string[],
  extra: Partial<Station> = {}
): Station {
  return {
    id: { net: "TW", sta },
    name: sta,
    lat: 24.43,
    lon: 121.75,
    channels: channels.map((code) => {
      const [loc = "", cha = ""] = code.split(".")
      return { loc, cha, sensitivity: 6.3e8 }
    }),
    ...extra,
  }
}

const BH = [".BHZ", ".BHN", ".BHE"]

function context(extra: Partial<HealthContext> = {}): HealthContext {
  return { liveChannels: null, stationQc: {}, channelQc: {}, ...extra }
}

const live = (...keys: string[]) => new Set(keys)

it("folds the ten channel states to three levels and neutral", () => {
  const levels = Object.fromEntries(
    CHANNEL_STATUS_ORDER.map((status) => [status, healthLevel(status)])
  )
  expect(levels).toEqual({
    anomaly: "danger",
    teleseismic: "warn",
    no_location: "warn",
    no_data: "none",
    incomplete_data: "warn",
    missing_channels: "warn",
    missing_response: "warn",
    low_sample_rate: "warn",
    // A vertical-only station is healthy; neutral here means no data.
    vertical_only: "ok",
    ready: "ok",
  })
  expect(HEALTH_LEVELS).toEqual(["ok", "warn", "danger", "none"])
})

it("a station with coordinates, a response and three live components is ok", () => {
  const nacb = station("NACB", BH)
  expect(stationHealth(nacb, context())).toEqual({
    level: "ok",
    status: "ready",
    issues: [],
  })
  expect(
    stationHealth(
      nacb,
      context({
        liveChannels: live("TW.NACB..BHZ", "TW.NACB..BHN", "TW.NACB..BHE"),
      })
    ).level
  ).toBe("ok")
})

it("judges what the station list knows, as a wave row would", () => {
  // No response on any channel.
  const bare: Station = {
    ...station("BARE", BH),
    channels: BH.map((code) => ({ loc: "", cha: code.slice(1) })),
  }
  expect(stationHealth(bare, context())).toMatchObject({
    level: "warn",
    status: "missing_response",
  })
  // No coordinates comes before a missing response.
  const lost = { ...station("LOST", BH), lat: undefined, lon: undefined }
  expect(stationHealth(lost, context())).toMatchObject({
    level: "warn",
    status: "no_location",
  })
  // A station listed as a vertical alone (as 加入全球測站 adds them)
  // misses nothing: a healthy station, its state said as vertical only.
  expect(stationHealth(station("ONEZ", [".BHZ"]), context())).toMatchObject({
    level: "ok",
    status: "vertical_only",
  })
  // Live, but one component stopped.
  expect(
    stationHealth(
      station("NACB", BH),
      context({ liveChannels: live("TW.NACB..BHZ", "TW.NACB..BHN") })
    )
  ).toMatchObject({ level: "warn", status: "missing_channels" })
})

it("no live channel is no data; before any stats nothing is known about liveness", () => {
  const nacb = station("NACB", BH)
  expect(
    stationHealth(nacb, context({ liveChannels: live("TW.SSLB..BHZ") }))
  ).toMatchObject({ level: "none", status: "no_data" })
  expect(stationHealth(nacb, context({ liveChannels: live() })).level).toBe(
    "none"
  )
  expect(stationHealth(nacb, context({ liveChannels: null })).level).toBe("ok")
  // A station without channels has no data.
  expect(stationHealth(station("NONE", []), context())).toEqual({
    level: "none",
    status: "no_data",
    issues: ["no_data"],
  })
  // Live keys are normalised: case and a `--` location do not matter.
  const lower = station("NACB", ["--.bhz", "--.bhn", "--.bhe"])
  expect(
    stationHealth(
      lower,
      context({
        liveChannels: live("TW.NACB..BHZ", "TW.NACB..BHN", "TW.NACB..BHE"),
      })
    ).level
  ).toBe("ok")
})

it("teleseismic waves are warn; a fault beside them is danger", () => {
  const nacb = station("NACB", BH)
  expect(
    stationHealth(nacb, context({ stationQc: { "TW.NACB": "teleseismic" } }))
  ).toMatchObject({ level: "warn", status: "teleseismic" })
  expect(
    stationHealth(
      nacb,
      context({ channelQc: { "TW.NACB..BHZ": "teleseismic" } })
    )
  ).toMatchObject({ level: "warn", status: "teleseismic" })
  // A fault on another channel, or on the station, outranks them.
  const faults: Partial<HealthContext>[] = [
    { channelQc: { "TW.NACB..BHZ": "teleseismic", "TW.NACB..BHN": "clipped" } },
    {
      channelQc: { "TW.NACB..BHZ": "teleseismic" },
      stationQc: { "TW.NACB": "dead_channel" },
    },
  ]
  for (const extra of faults) {
    expect(stationHealth(nacb, context(extra))).toMatchObject({
      level: "danger",
      status: "anomaly",
    })
  }
})

it("a QC issue is danger; the station takes its best instrument", () => {
  const nacb = station("NACB", [...BH, "00.HNZ", "00.HNN", "00.HNE"])
  expect(
    stationHealth(nacb, context({ stationQc: { "TW.NACB": "flatline" } }))
  ).toMatchObject({ level: "danger", status: "anomaly" })
  // One instrument flagged, the other fine: the station still works.
  expect(
    stationHealth(nacb, context({ channelQc: { "TW.NACB.00.HNZ": "clipped" } }))
      .level
  ).toBe("ok")
  // Every instrument flagged.
  expect(
    stationHealth(
      nacb,
      context({
        channelQc: { "TW.NACB..BHN": "clipped", "TW.NACB.00.HNE": "drift" },
      })
    ).level
  ).toBe("danger")
  // The best instrument's issues are the ones given.
  const mixed = station("MIX", [".BHZ", "00.HHZ", "00.HHN", "00.HHE"])
  expect(stationHealth(mixed, context())).toEqual({
    level: "ok",
    status: "ready",
    issues: [],
  })
})

it("counts each level and filters by one; a second click clears", () => {
  const stations = [
    station("OKAY", BH),
    station("ONEZ", BH),
    station("FLAG", BH),
    station("DEAD", BH),
    station("FINE", BH),
  ]
  const health = healthByStation(
    stations,
    context({
      // ONEZ streams its vertical alone.
      liveChannels: live(
        ...["OKAY", "FLAG", "FINE"].flatMap((sta) =>
          BH.map((code) => `TW.${sta}.${code}`)
        ),
        "TW.ONEZ..BHZ"
      ),
      stationQc: { "TW.FLAG": "flatline" },
    })
  )
  expect(
    Object.fromEntries([...health].map(([id, item]) => [id, item.level]))
  ).toEqual({
    "TW.OKAY": "ok",
    "TW.ONEZ": "warn",
    "TW.FLAG": "danger",
    "TW.DEAD": "none",
    "TW.FINE": "ok",
  })
  expect(healthCounts(health)).toEqual({ ok: 2, warn: 1, danger: 1, none: 1 })
  expect(healthCounts(new Map())).toEqual({
    ok: 0,
    warn: 0,
    danger: 0,
    none: 0,
  })

  const ids = (list: Station[]) => list.map((item) => item.id.sta)
  expect(ids(filterByHealth(stations, health, "ok"))).toEqual(["OKAY", "FINE"])
  expect(ids(filterByHealth(stations, health, "danger"))).toEqual(["FLAG"])
  expect(ids(filterByHealth(stations, health, "none"))).toEqual(["DEAD"])
  expect(ids(filterByHealth(stations, health, null))).toEqual(ids(stations))
  // A station missing from the map matches no filter.
  expect(filterByHealth([station("NEW", BH)], health, "ok")).toEqual([])

  expect(toggleHealthFilter(null, "warn")).toBe("warn")
  expect(toggleHealthFilter("warn", "warn")).toBeNull()
  expect(toggleHealthFilter("warn", "danger")).toBe("danger")
})
