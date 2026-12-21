import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"

import {
  BUNDLED_VELOCITY_MODELS,
  emptyEventView,
  type EventCommand,
  type EventView,
  type PickItem,
} from "@/engine/client.ts"
import {
  createAutoLocateStore,
  driveAutoLocate,
  LOCATE_SETTLE_MS,
  locatedWith,
  locateInputKey,
  locateNow,
  nextTickMs,
  secondsLeft,
  shouldAutoLocate,
  type AutoLocateStore,
} from "./autoLocate.ts"

/** The engine's travel-time catalogue (`config.velocity_models`). */
const M = BUNDLED_VELOCITY_MODELS

function pick(
  id: string,
  sta: string,
  phase: "P" | "S",
  time: number
): PickItem {
  return {
    id,
    event_id: "e1",
    nslc: `TW.${sta}..BHZ`,
    phase,
    time,
    uncertainty: null,
    weight: 0,
    polarity: "Unknown",
    source: "Manual",
    method: "manual",
    probability: null,
  }
}

describe("auto-locate decision", () => {
  it("runs when unlocated event meets prerequisites", () => {
    const ev = emptyEventView({
      current_id: "e1",
      picks: [
        pick("p1", "KMNB", "P", 100),
        pick("p2", "NACB", "P", 102),
        pick("p3", "SSLB", "P", 104),
        pick("p4", "KMNB", "S", 110),
      ],
      prerequisites: { locate: null, autopick: null, magnitudes: null },
    })
    const res = shouldAutoLocate(ev, "taiwan_h14_1d", true, null, M)
    expect(res.run).toBe(true)
    if (res.run) {
      // Does not loop if the same inputs were already attempted (e.g. failed locate)
      expect(shouldAutoLocate(ev, "taiwan_h14_1d", true, res.key, M).run).toBe(
        false
      )
    }
  })

  it("re-runs when a pick changes or moves", () => {
    const base = emptyEventView({
      current_id: "e1",
      picks: [
        pick("p1", "KMNB", "P", 100),
        pick("p2", "NACB", "P", 102),
        pick("p3", "SSLB", "P", 104),
        pick("p4", "KMNB", "S", 110),
      ],
      origin_stale: true,
      prerequisites: { locate: null, autopick: null, magnitudes: null },
    })
    const k1 = locateInputKey(base, "taiwan_h14_1d", true, M)
    const moved = {
      ...base,
      picks: [
        pick("p1", "KMNB", "P", 100.5),
        pick("p2", "NACB", "P", 102),
        pick("p3", "SSLB", "P", 104),
        pick("p4", "KMNB", "S", 110),
      ],
    }
    expect(shouldAutoLocate(moved, "taiwan_h14_1d", true, k1, M).run).toBe(true)
  })

  it("stays idle while pending, blocked by prerequisites, or already clean", () => {
    const clean = emptyEventView({
      current_id: "e1",
      picks: [pick("p1", "KMNB", "P", 100)],
      origin: {
        time: 95,
        lat: 24,
        lon: 121,
        depth_km: 10,
        depth_fixed: false,
        depth_source: "free",
        rms: 0.1,
        erh_km: 1,
        erz_km: 2,
        gap_deg: 90,
        dmin_km: 10,
        quality: "A",
        quality_fit: "A",
        quality_geometry: "A",
        n_stations: 3,
        n_p: 3,
        n_s: 1,
        velocity_model: "taiwan_h14_1d",
        unreliable: false,
        arrivals: [],
      },
      origin_stale: false,
      prerequisites: { locate: null, autopick: null, magnitudes: null },
    })
    expect(shouldAutoLocate(clean, "taiwan_h14_1d", true, null, M).run).toBe(
      false
    )
    // Changing velocity model triggers re-locate even when origin_stale is false
    expect(shouldAutoLocate(clean, "iasp91", false, null, M).run).toBe(true)
    expect(
      shouldAutoLocate(
        { ...clean, pending: "autopick", origin_stale: true },
        "taiwan_h14_1d",
        true,
        null,
        M
      ).run
    ).toBe(false)
    expect(
      shouldAutoLocate(
        {
          ...clean,
          origin: null,
          prerequisites: {
            locate: { key: "event.need_picks", args: {} },
            autopick: null,
            magnitudes: null,
          },
        },
        "taiwan_h14_1d",
        true,
        null,
        M
      ).run
    ).toBe(false)
  })
})

const MODEL = "taiwan_h14_1d"
const READY = { locate: null, autopick: null, magnitudes: null }

/** A located event after a pick edit: its origin is stale. */
function staleEvent(sTime = 110): EventView {
  return emptyEventView({
    current_id: "e1",
    picks: [
      pick("p1", "KMNB", "P", 100),
      pick("p2", "NACB", "P", 102),
      pick("p3", "SSLB", "P", 104),
      pick("p4", "KMNB", "S", sTime),
    ],
    origin: {
      time: 95,
      lat: 24,
      lon: 121,
      depth_km: 10,
      depth_fixed: false,
      depth_source: "free",
      rms: 0.1,
      erh_km: 1,
      erz_km: 2,
      gap_deg: 90,
      dmin_km: 10,
      quality: "A",
      quality_fit: "A",
      quality_geometry: "A",
      n_stations: 3,
      n_p: 3,
      n_s: 1,
      velocity_model: MODEL,
      unreliable: false,
      arrivals: [],
    },
    origin_stale: true,
    prerequisites: READY,
  })
}

const LOCATE: EventCommand = {
  type: "locate",
  model: MODEL,
  station_terms: true,
}

describe("the model an origin was located in", () => {
  it("matches the id, the engine's name with or without terms, and a global model", () => {
    expect(locatedWith("taiwan_h14_1d", "taiwan_h14_1d", true, M)).toBe(true)
    expect(
      locatedWith("Taiwan H14 1-D + station terms", "taiwan_h14_1d", true, M)
    ).toBe(true)
    expect(locatedWith("Taiwan H14 1-D", "taiwan_h14_1d", false, M)).toBe(true)
    expect(
      locatedWith("TW-PS-H14 3-D + station terms", "tw_ps_h14", true, M)
    ).toBe(true)
    expect(locatedWith("Taiwan 1-D", "taiwan_1d", false, M)).toBe(true)
    expect(locatedWith("Swarm default", "swarm_default", false, M)).toBe(true)
    // Another model, or the same one with other terms, is another solver.
    expect(locatedWith("Taiwan H14 1-D", "taiwan_h14_1d", true, M)).toBe(false)
    expect(
      locatedWith("Taiwan H14 1-D + station terms", "taiwan_h14_1d", false, M)
    ).toBe(false)
    expect(locatedWith("Taiwan H14 1-D", "taiwan_1d", false, M)).toBe(false)
    expect(locatedWith("", "taiwan_h14_1d", true, M)).toBe(false)
    // A global model (AK135, or IASP91 before it) is the engine's
    // stand-in for any chosen model.
    for (const global of ["AK135", "IASP91"]) {
      for (const model of [
        "taiwan_h14_1d",
        "taiwan_1d",
        "tw_ps_h14",
        "swarm_default",
      ]) {
        expect(locatedWith(global, model, true, M)).toBe(true)
        expect(locatedWith(global, model, false, M)).toBe(true)
      }
    }
    // Only those: another name is another solver.
    expect(locatedWith("ak135", "taiwan_h14_1d", true, M)).toBe(false)
    expect(locatedWith("PREM", "taiwan_h14_1d", true, M)).toBe(false)
  })

  it("another region's model is the engine's stand-in, the chosen region's own are not", () => {
    // The engine tries other regions' models beside the chosen one and
    // keeps one that fits clearly better, or covers stations it does not.
    for (const name of ["JMA2001", "JMA2020A", "NEIC WUS", "NCS India"]) {
      expect(locatedWith(name, "taiwan_h14_1d", true, M)).toBe(true)
      expect(locatedWith(name, "tw_ps_h14", false, M)).toBe(true)
      expect(locatedWith(name, "swarm_default", false, M)).toBe(true)
    }
    expect(locatedWith("Taiwan H14 1-D", "jma2001", false, M)).toBe(true)
    expect(locatedWith("Taiwan 1-D", "jma2020c", false, M)).toBe(true)
    // The chosen region's other models are another solver.
    expect(locatedWith("JMA2001", "jma2020a", false, M)).toBe(false)
    expect(locatedWith("JMA2020B", "jma2001", false, M)).toBe(false)
    expect(locatedWith("Taiwan 1-D", "taiwan_h14_1d", false, M)).toBe(false)
    // Never with station terms, never 3-D, never a generic model.
    expect(
      locatedWith("Taiwan H14 1-D + station terms", "jma2001", false, M)
    ).toBe(false)
    expect(locatedWith("TW-PS-H14 3-D", "jma2001", false, M)).toBe(false)
    expect(locatedWith("Swarm default", "taiwan_h14_1d", false, M)).toBe(false)
    // Without the catalogue only the id itself matches.
    expect(locatedWith("JMA2001", "taiwan_h14_1d", true, [])).toBe(false)
    expect(locatedWith("taiwan_1d", "taiwan_1d", false, [])).toBe(true)
  })

  it("an origin in another region's model is not a model change", () => {
    const elsewhere: EventView = {
      ...staleEvent(),
      origin: { ...staleEvent().origin!, velocity_model: "JMA2001" },
      origin_stale: false,
    }
    expect(shouldAutoLocate(elsewhere, MODEL, true, null, M).run).toBe(false)
    expect(shouldAutoLocate(elsewhere, "jma2020a", false, null, M).run).toBe(
      true
    )
  })

  it("a global (AK135 or IASP91) location is not a model change", () => {
    const global = (velocity_model: string, stale: boolean): EventView => ({
      ...staleEvent(),
      origin: { ...staleEvent().origin!, velocity_model },
      origin_stale: stale,
    })
    for (const name of ["AK135", "IASP91"]) {
      for (const model of [MODEL, "taiwan_1d", "tw_ps_h14"]) {
        expect(
          shouldAutoLocate(global(name, false), model, true, null, M).run
        ).toBe(false)
      }
      // Its picks edited: located again.
      expect(
        shouldAutoLocate(global(name, true), MODEL, true, null, M).run
      ).toBe(true)
    }
  })

  it("an origin under the engine's name is clean until the solver changes", () => {
    const named = {
      ...staleEvent(),
      origin: {
        ...staleEvent().origin!,
        velocity_model: "Taiwan H14 1-D + station terms",
      },
      origin_stale: false,
    }
    expect(shouldAutoLocate(named, MODEL, true, null, M).run).toBe(false)
    expect(shouldAutoLocate(named, MODEL, false, null, M).run).toBe(true)
    expect(shouldAutoLocate(named, "taiwan_1d", true, null, M).run).toBe(true)
  })
})

describe("auto-locate settle", () => {
  let store: AutoLocateStore
  let sent: EventCommand[]
  const send = (cmd: EventCommand) => {
    sent.push(cmd)
  }
  const drive = (event: EventView | null, active = true) =>
    driveAutoLocate(
      store,
      { active, event, model: MODEL, stationTerms: true, models: M },
      send
    )

  beforeEach(() => {
    vi.useFakeTimers()
    store = createAutoLocateStore()
    sent = []
  })

  afterEach(() => {
    vi.useRealTimers()
  })

  it("never locates at once: once, 5 s after the change", () => {
    const seen: (number | null)[] = []
    store.subscribe(() => seen.push(store.deadline()))
    const start = performance.now()
    drive(staleEvent())
    expect(sent).toEqual([])
    expect(store.deadline()).toBe(start + LOCATE_SETTLE_MS)
    vi.advanceTimersByTime(LOCATE_SETTLE_MS - 1)
    expect(sent).toEqual([])
    vi.advanceTimersByTime(1)
    expect(sent).toEqual([LOCATE])
    expect(store.deadline()).toBeNull()
    expect(store.lastAttemptKey()).toBe(
      locateInputKey(staleEvent(), MODEL, true, M)
    )
    // Listeners hear the deadline come and go.
    expect(seen).toEqual([start + LOCATE_SETTLE_MS, null])
  })

  it("a change at 3 s moves the locate to 8 s; the same inputs keep the deadline", () => {
    const start = performance.now()
    drive(staleEvent())
    vi.advanceTimersByTime(1_000)
    // Another view of the same inputs (a message, a magnitude) waits on.
    drive({ ...staleEvent(), dirty: true })
    expect(store.deadline()).toBe(start + LOCATE_SETTLE_MS)
    vi.advanceTimersByTime(2_000)
    // t = 3 s: the user moves the S pick.
    const moved = staleEvent(110.5)
    drive(moved)
    expect(store.deadline()).toBe(start + 8_000)
    vi.advanceTimersByTime(2_000)
    expect(sent).toEqual([])
    vi.advanceTimersByTime(2_999)
    expect(sent).toEqual([])
    vi.advanceTimersByTime(1)
    expect(sent).toEqual([LOCATE])
    expect(performance.now() - start).toBe(8_000)
    expect(store.lastAttemptKey()).toBe(locateInputKey(moved, MODEL, true, M))
  })

  it("waits for nothing while a job runs, and settles again after it when the inputs changed", () => {
    drive(staleEvent())
    vi.advanceTimersByTime(LOCATE_SETTLE_MS)
    expect(sent).toEqual([LOCATE])

    // The locate runs; the picks change meanwhile.
    const moved = staleEvent(111)
    drive({ ...staleEvent(), pending: "locating" })
    drive({ ...moved, pending: "locating" })
    expect(store.deadline()).toBeNull()
    vi.advanceTimersByTime(LOCATE_SETTLE_MS * 3)
    expect(sent).toEqual([LOCATE])

    // The job ends: the changed inputs settle first.
    const end = performance.now()
    drive(moved)
    expect(store.deadline()).toBe(end + LOCATE_SETTLE_MS)
    expect(sent).toEqual([LOCATE])
    vi.advanceTimersByTime(LOCATE_SETTLE_MS)
    expect(sent).toEqual([LOCATE, LOCATE])

    // A job that starts while the inputs settle stops the wait.
    drive(staleEvent(112))
    vi.advanceTimersByTime(2_000)
    drive({ ...staleEvent(112), pending: "picking" })
    expect(store.deadline()).toBeNull()
    vi.advanceTimersByTime(LOCATE_SETTLE_MS * 3)
    expect(sent).toEqual([LOCATE, LOCATE])
  })

  it("does not locate unchanged inputs again after a failure", () => {
    drive(staleEvent())
    vi.advanceTimersByTime(LOCATE_SETTLE_MS)
    expect(sent).toEqual([LOCATE])
    drive({ ...staleEvent(), pending: "locating" })
    // The locate failed: the origin is still stale, the inputs the same.
    drive({
      ...staleEvent(),
      message: { key: "event.locate_failed", args: {} },
    })
    expect(store.deadline()).toBeNull()
    vi.advanceTimersByTime(LOCATE_SETTLE_MS * 3)
    expect(sent).toEqual([LOCATE])
  })

  it("重新定位 locates now, cancels the wait, and its inputs are not located again", () => {
    drive(staleEvent())
    vi.advanceTimersByTime(2_000)
    locateNow(store, staleEvent(), MODEL, true, M, send)
    expect(sent).toEqual([LOCATE])
    expect(store.deadline()).toBeNull()
    vi.advanceTimersByTime(LOCATE_SETTLE_MS * 3)
    expect(sent).toEqual([LOCATE])
    // The views after it (still stale when the locate failed) wait for nothing.
    drive(staleEvent())
    expect(store.deadline()).toBeNull()
    vi.advanceTimersByTime(LOCATE_SETTLE_MS * 3)
    expect(sent).toEqual([LOCATE])
    // A later edit settles as usual.
    drive(staleEvent(113))
    vi.advanceTimersByTime(LOCATE_SETTLE_MS)
    expect(sent).toEqual([LOCATE, LOCATE])
  })

  it("waits for nothing outside manual mode, before the config is ready, or without a reason to locate", () => {
    drive(staleEvent())
    drive(staleEvent(), false)
    expect(store.deadline()).toBeNull()
    drive(null)
    drive({ ...staleEvent(), origin_stale: false })
    expect(store.deadline()).toBeNull()
    vi.advanceTimersByTime(LOCATE_SETTLE_MS * 3)
    expect(sent).toEqual([])
  })

  it("the first location after auto-pick and a model change settle too", () => {
    const picked = { ...staleEvent(), origin: null, origin_stale: false }
    drive(picked)
    expect(sent).toEqual([])
    vi.advanceTimersByTime(LOCATE_SETTLE_MS)
    expect(sent).toEqual([LOCATE])

    // The located event; then the user picks another model.
    const located = { ...staleEvent(), origin_stale: false }
    drive(located)
    expect(store.deadline()).toBeNull()
    driveAutoLocate(
      store,
      {
        active: true,
        event: located,
        model: "taiwan_1d",
        stationTerms: true,
        models: M,
      },
      send
    )
    expect(sent).toHaveLength(1)
    vi.advanceTimersByTime(LOCATE_SETTLE_MS)
    // The catalogue gives Taiwan 1-D the Taiwan station terms too.
    expect(sent.at(-1)).toEqual({
      type: "locate",
      model: "taiwan_1d",
      station_terms: true,
    })
  })
})

describe("auto-locate countdown", () => {
  it("shows whole seconds rounded up, at least 1 while it waits", () => {
    const deadline = 10_000
    expect(secondsLeft(deadline, 5_000)).toBe(5)
    expect(secondsLeft(deadline, 5_001)).toBe(5)
    expect(secondsLeft(deadline, 5_999)).toBe(5)
    expect(secondsLeft(deadline, 6_000)).toBe(4)
    expect(secondsLeft(deadline, 9_999)).toBe(1)
    expect(secondsLeft(deadline, 10_000)).toBe(1)
    expect(secondsLeft(deadline, 12_000)).toBe(1)
  })

  it("redraws once per second, when the shown second changes", () => {
    const deadline = 10_000
    expect(nextTickMs(deadline, 5_000)).toBe(1_000)
    expect(nextTickMs(deadline, 5_300)).toBe(700)
    expect(nextTickMs(deadline, 9_999)).toBe(1)
    expect(nextTickMs(deadline, 10_000)).toBe(1_000)
    expect(nextTickMs(deadline, 10_500)).toBe(1_000)
    // Each tick lands where `secondsLeft` steps down.
    let now = 5_300
    const shown: number[] = [secondsLeft(deadline, now)]
    while (now < deadline) {
      now += nextTickMs(deadline, now)
      shown.push(secondsLeft(deadline, now))
    }
    expect(shown).toEqual([5, 4, 3, 2, 1, 1])
  })
})
