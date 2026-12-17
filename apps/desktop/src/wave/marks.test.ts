import { describe, expect, it } from "vitest"

import {
  currentEventItem,
  emptyEventView,
  type EventView,
  type PickItem,
} from "@/engine/client.ts"
import {
  arrivalColor,
  autoPickMark,
  findPick,
  hasPick,
  hitMark,
  markColor,
  markLabel,
  marksByStation,
  phaseColor,
  probabilityText,
  waveMarks,
  type WaveMark,
} from "./marks.ts"

function item(
  id: string,
  nslc: string,
  phase: string,
  time: number,
  eventId: string | null,
  extra: Partial<PickItem> = {}
): PickItem {
  return {
    id,
    event_id: eventId,
    nslc,
    phase,
    time,
    uncertainty: null,
    weight: 0,
    polarity: "unknown",
    source: "Automatic",
    method: "PhaseNet",
    probability: 0.8,
    ...extra,
  }
}

/** Event e1 current (#1), e2 (#2) and e3 (#3) in the workspace, plus two unassociated picks. */
function workspace(): EventView {
  const base = emptyEventView({
    current_id: "e1",
    picks: [item("a", "TW.NACB..BHZ", "P", 100, "e1", { weight: 2 })],
    other_picks: [
      item("b", "TW.NACB..BHN", "P", 140, "e2"),
      item("c", "TW.NACB..BHZ", "P", 180, "e3"),
      item("d", "TW.NACB..BHZ", "P", 100.3, null, { probability: 0.42 }),
      item("e", "TW.SSLB..BHZ", "S", 120, null, { probability: null }),
    ],
  })
  return {
    ...base,
    events: [
      currentEventItem(base, { id: "e1", number: 1 }),
      currentEventItem(base, { id: "e2", number: 2 }),
      currentEventItem(base, { id: "e3", number: 3 }),
    ],
  }
}

describe("wave marks", () => {
  it("lists the current event's picks, then the others with their event number", () => {
    const marks = waveMarks(workspace(), "all")
    expect(
      marks.map((mark) => [mark.id, mark.owner, mark.number, mark.station])
    ).toEqual([
      ["a", "current", 1, "TW.NACB"],
      ["b", "other", 2, "TW.NACB"],
      ["c", "other", 3, "TW.NACB"],
      ["d", "unassociated", null, "TW.NACB"],
      ["e", "unassociated", null, "TW.SSLB"],
    ])
  })

  it("draws only the current event's picks when the display is 目前事件", () => {
    expect(waveMarks(workspace(), "current").map((mark) => mark.id)).toEqual([
      "a",
    ])
    expect(waveMarks(null, "all")).toEqual([])
  })

  it("groups marks by station", () => {
    const byStation = marksByStation(waveMarks(workspace(), "all"))
    expect([...byStation.keys()]).toEqual(["TW.NACB", "TW.SSLB"])
    expect(byStation.get("TW.NACB")?.map((mark) => mark.id)).toEqual([
      "a",
      "b",
      "c",
      "d",
    ])
  })

  it("labels the current event's picks as before, others P·n, unassociated P?", () => {
    const marks = waveMarks(workspace(), "all")
    expect(marks.map((mark) => markLabel(mark))).toEqual([
      "P2",
      "P·2",
      "P·3",
      "P?",
      "S?",
    ])
    expect(
      markLabel({
        phase: "S",
        polarity: "down",
        weight: 0,
        owner: "current",
        number: 1,
      })
    ).toBe("S▼")
    expect(
      markLabel({
        phase: "P",
        polarity: "up",
        weight: 3,
        owner: "other",
        number: null,
      })
    ).toBe("P")
  })

  it("writes a probability with two decimals, or an em dash", () => {
    expect(probabilityText(0.4249)).toBe("0.42")
    expect(probabilityText(null)).toBe("—")
    expect(probabilityText(Number.NaN)).toBe("—")
  })
})

describe("hit testing", () => {
  const marks = waveMarks(workspace(), "all")
  const nacb = marksByStation(marks).get("TW.NACB") ?? []

  it("prefers the current event's marker over a nearer one of another owner", () => {
    // 10 px per second: a at 100 (current), d at 100.3 (unassociated).
    expect(hitMark(nacb, 100.3, 10)?.id).toBe("a")
    expect(hitMark(nacb, 100.25, 10)?.id).toBe("a")
  })

  it("takes the nearest in time among the others when no current marker is close", () => {
    expect(hitMark(nacb, 140.5, 10)?.id).toBe("b")
    expect(hitMark(nacb, 179.4, 10)?.id).toBe("c")
    // At 10 px/s, 8 px is 0.8 s: 0.79 s hits, 0.81 s is past it.
    expect(hitMark(nacb, 180.79, 10)?.id).toBe("c")
    expect(hitMark(nacb, 180.81, 10)).toBeNull()
  })

  it("misses outside 8 px, without a scale, and on phases other than P and S", () => {
    expect(hitMark(nacb, 120, 10)).toBeNull()
    expect(hitMark(nacb, 100, 0)).toBeNull()
    expect(hitMark(nacb, Number.NaN, 10)).toBeNull()
    const pn: WaveMark = { ...nacb[0]!, id: "pn", phase: "Pn", time: 300 }
    expect(hitMark([pn], 300, 10)).toBeNull()
    expect(hitMark([], 100, 10)).toBeNull()
  })
})

describe("pick lookup", () => {
  it("finds a pick in the current event or among the others", () => {
    const view = workspace()
    expect(findPick(view, "a")?.event_id).toBe("e1")
    expect(findPick(view, "d")?.event_id).toBeNull()
    expect(findPick(view, "zz")).toBeNull()
    expect(findPick(null, "a")).toBeNull()
    expect(hasPick(view, "c")).toBe(true)
    expect(hasPick(view, null)).toBe(false)
  })
})

describe("mark colours", () => {
  it("colours P and S by phase, anything else as text", () => {
    expect(phaseColor("P")).toBe("var(--phase-p)")
    expect(phaseColor("S")).toBe("var(--phase-s)")
    expect(phaseColor("Pn")).toBe("var(--foreground)")
  })

  it("gives predicted arrivals their own P and S colours", () => {
    expect(arrivalColor("P")).toBe("var(--phase-p-pred)")
    expect(arrivalColor("S")).toBe("var(--phase-s-pred)")
    expect(arrivalColor("Pn")).toBe("var(--muted-foreground)")
  })

  it("greys unassociated picks whatever their phase", () => {
    expect(markColor({ phase: "S", owner: "current" })).toBe("var(--phase-s)")
    expect(markColor({ phase: "P", owner: "other" })).toBe("var(--phase-p)")
    expect(markColor({ phase: "P", owner: "unassociated" })).toBe(
      "var(--muted-foreground)"
    )
  })
})

describe("autoPickMark", () => {
  const monitorPick = {
    id: "m1",
    nslc: "TW.NACB..BHN",
    phase: "S",
    time: 42.5,
    probability: 0.81,
    method: "phasenet",
  }

  it("draws a monitor event's pick as the current event's, in its phase colour", () => {
    const mark = autoPickMark({ ...monitorPick, auto_id: "qn-a" })
    expect(mark).toEqual({
      id: "m1",
      nslc: "TW.NACB..BHN",
      station: "TW.NACB",
      phase: "S",
      time: 42.5,
      polarity: "",
      weight: 0,
      owner: "current",
      eventId: "qn-a",
      number: null,
      method: "phasenet",
      probability: 0.81,
    })
    expect(markColor(mark)).toBe("var(--phase-s)")
    expect(markLabel(mark)).toBe("S")
  })

  it("draws a pick of no monitor event as unassociated: grey, `S?`", () => {
    const mark = autoPickMark({ ...monitorPick, auto_id: null })
    expect(mark.owner).toBe("unassociated")
    expect(mark.eventId).toBeNull()
    expect(markColor(mark)).toBe("var(--muted-foreground)")
    expect(markLabel(mark)).toBe("S?")
  })
})
