import { describe, expect, it } from "vitest"

import {
  emptyEventView,
  type EventView,
  type Station,
} from "@/engine/client.ts"
import { defaultWorkspace } from "@/state/workspace.ts"
import {
  distanceKm,
  epicentreOf,
  eventRows,
  loadWindow,
  replaceRows,
  sortChannels,
  verticalChannels,
} from "./load.ts"

function station(
  net: string,
  sta: string,
  lat?: number,
  lon?: number
): Station {
  return { id: { net, sta }, name: sta, lat, lon, channels: [] }
}

// Hualien-ish epicentre; NACB 24.6 km, SSLB 68.6 km, YULB 69.6 km, KMNB 331 km.
const EPI = { lat: 23.952, lon: 121.604 }
const STATIONS = [
  station("TW", "KMNB", 24.464, 118.388),
  station("TW", "NACB", 24.173, 121.595),
  station("TW", "SSLB", 23.787, 120.954),
  station("TW", "YULB", 23.392, 121.298),
  station("TW", "NOPOS"),
]

const reference = {
  catalog_id: "us1",
  time: 1000,
  lat: EPI.lat,
  lon: EPI.lon,
  depth_km: 14,
  magnitude: 4.6,
  mag_type: "mb",
  place: "Hualien",
}

describe("vertical channels", () => {
  it("keeps the Z of each instrument, else its first channel", () => {
    expect(
      verticalChannels([
        "TW.NACB..BHE",
        "TW.NACB..BHN",
        "TW.NACB..BHZ",
        "TW.NACB..HHZ",
        "TW.NACB..HHE",
        "IU.TATO.00.BH1",
        "IU.TATO.00.BH2",
        "IU.TATO.10.BHZ",
        "bad",
        "TW.YULB..EHN",
      ])
    ).toEqual([
      "TW.NACB..BHZ",
      "TW.NACB..HHZ",
      "IU.TATO.00.BH1",
      "IU.TATO.10.BHZ",
      "TW.YULB..EHN",
    ])
    expect(verticalChannels([])).toEqual([])
  })
})

describe("distance sort", () => {
  it("measures great-circle distance", () => {
    expect(distanceKm(0, 0, 0, 1)).toBeCloseTo(111.19, 1)
    expect(distanceKm(EPI.lat, EPI.lon, EPI.lat, EPI.lon)).toBe(0)
    expect(distanceKm(EPI.lat, EPI.lon, 24.173, 121.595)).toBeCloseTo(24.6, 0)
  })

  it("sorts by station distance, unknown stations last in their order", () => {
    expect(
      sortChannels(
        [
          "TW.KMNB..BHZ",
          "TW.NOPOS..BHZ",
          "TW.YULB..BHZ",
          "TW.ZZZ..BHZ",
          "TW.NACB..BHZ",
          "TW.SSLB..BHZ",
        ],
        STATIONS,
        EPI
      )
    ).toEqual([
      "TW.NACB..BHZ",
      "TW.SSLB..BHZ",
      "TW.YULB..BHZ",
      "TW.KMNB..BHZ",
      "TW.NOPOS..BHZ",
      "TW.ZZZ..BHZ",
    ])
  })

  it("sorts by first pick time without an epicentre", () => {
    expect(
      sortChannels(
        ["TW.KMNB..BHZ", "TW.YULB..BHZ", "TW.NACB..BHZ"],
        STATIONS,
        null,
        [
          { nslc: "TW.YULB..BHN", time: 1012 },
          { nslc: "TW.NACB..BHZ", time: 1005 },
          { nslc: "TW.YULB..BHZ", time: 1009 },
        ]
      )
    ).toEqual(["TW.NACB..BHZ", "TW.YULB..BHZ", "TW.KMNB..BHZ"])
  })

  it("takes the epicentre from the reference, else the origin", () => {
    expect(epicentreOf(emptyEventView())).toBeNull()
    expect(epicentreOf(emptyEventView({ reference }))).toEqual(EPI)
    const origin = { lat: 22, lon: 120 } as unknown as EventView["origin"]
    expect(epicentreOf(emptyEventView({ origin }))).toEqual({
      lat: 22,
      lon: 120,
    })
    expect(epicentreOf(emptyEventView({ reference, origin }))).toEqual(EPI)
  })

  it("builds the rows of a loaded event: vertical channels, nearest first", () => {
    const event = emptyEventView({
      reference,
      scope: {
        t0: 970,
        t1: 1150,
        channels: [
          "TW.SSLB..BHE",
          "TW.SSLB..BHN",
          "TW.SSLB..BHZ",
          "TW.NACB..BHE",
          "TW.NACB..BHN",
          "TW.NACB..BHZ",
          "TW.YULB..BHZ",
        ],
      },
    })
    expect(eventRows(event, STATIONS)).toEqual([
      "TW.NACB..BHZ",
      "TW.SSLB..BHZ",
      "TW.YULB..BHZ",
    ])
    expect(eventRows(emptyEventView({ reference }), STATIONS)).toEqual([])
  })
})

describe("load window", () => {
  it("is the scope, else 30 s before to 150 s after the catalogue time", () => {
    const scope = { t0: 100, t1: 280, channels: [] }
    expect(loadWindow(emptyEventView({ scope, reference }))).toEqual({
      t0: 100,
      t1: 280,
    })
    expect(loadWindow(emptyEventView({ reference }))).toEqual({
      t0: reference.time - 30,
      t1: reference.time + 150,
    })
    expect(
      loadWindow(emptyEventView({ scope: { t0: 5, t1: 5, channels: [] } }))
    ).toBeNull()
    expect(loadWindow(emptyEventView())).toBeNull()
  })
})

describe("replace rows", () => {
  it("replaces rows with a unified view kind and drops gone selection", () => {
    const base = {
      ...defaultWorkspace(),
      rows: [
        { nslc: "TW.NACB..BHZ", kind: "spectrogram" as const },
        { nslc: "TW.KMNB..BHZ", kind: "spectrogram" as const },
      ],
      selection: ["TW.NACB..BHZ", "TW.KMNB..BHZ"],
      anchor: "TW.KMNB..BHZ",
      selectedPick: "p7",
    }
    const next = replaceRows(base, [
      "TW.YULB..BHZ",
      "TW.NACB..BHZ",
      "TW.YULB..BHZ",
    ])
    expect(next.rows).toEqual([
      { nslc: "TW.YULB..BHZ", kind: "spectrogram" },
      { nslc: "TW.NACB..BHZ", kind: "spectrogram" },
    ])
    expect(next.selection).toEqual(["TW.NACB..BHZ"])
    expect(next.anchor).toBeNull()
    // A pick stays selected: it is not tied to a row.
    expect(next.selectedPick).toBe("p7")
    expect(replaceRows(next, ["TW.YULB..BHZ", "TW.NACB..BHZ"])).toBe(next)
  })
})
