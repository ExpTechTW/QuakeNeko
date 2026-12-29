import { describe, expect, it } from "vitest"

import { mockEventRequest } from "@/engine/tsunamiMock.ts"
import {
  choosePlane,
  draftOf,
  emptyDraft,
  isEmptyDraft,
  parseNumber,
  planeChoice,
  requestOf,
  withAngle,
  withNumber,
  type Draft,
} from "./form.ts"

function filled(): Draft {
  let draft = emptyDraft()
  draft = withNumber(draft, "lat", "23.8")
  draft = withNumber(draft, "lon", "121.9")
  return withNumber(draft, "mw", "7.4")
}

describe("a blank form", () => {
  it("asks for nothing: every value is null, not a guess", () => {
    const { request, invalid } = requestOf(emptyDraft())
    const values = [
      ...Object.entries(request.source),
      ...Object.entries(request.run),
    ]
    for (const [key, value] of values) {
      expect([key, value]).toEqual([
        key,
        key === "faults" || key === "gauges" ? [] : null,
      ])
    }
    expect(invalid.size).toBe(0)
    expect(isEmptyDraft(emptyDraft())).toBe(true)
    expect(isEmptyDraft(filled())).toBe(false)
  })
})

describe("numbers", () => {
  it("reads what a user types, a minus of either kind too", () => {
    expect(parseNumber(" 7.4 ")).toBe(7.4)
    expect(parseNumber("-12")).toBe(-12)
    expect(parseNumber("\u221212")).toBe(-12)
    expect(parseNumber(".5")).toBe(0.5)
    expect(parseNumber("3e1")).toBe(30)
    for (const text of ["", "7,4", "7.4 km", "0x10", "Infinity", "--1", "."]) {
      expect([text, parseNumber(text)]).toEqual([text, null])
    }
  })

  it("names a text that is no number and leaves it out of the request", () => {
    const { request, invalid } = requestOf(
      withNumber(filled(), "length_km", "about 80")
    )
    expect(request.source.length_km).toBeNull()
    expect([...invalid]).toEqual(["length_km"])
  })

  it("marks a typed value as the user's, over the event's", () => {
    const draft = withNumber(draftOf(mockEventRequest()), "mw", "7.6")
    const { source } = requestOf(draft).request
    expect(source.mw).toEqual({ value: 7.6, from: "user" })
    // The event's scale does not describe a typed magnitude.
    expect(source.mag_type).toBeNull()
    expect(source.lat?.from).toBe("hypocentre")
  })

  it("an emptied field is not filled in again", () => {
    const draft = withNumber(draftOf(mockEventRequest()), "depth_km", "")
    expect(requestOf(draft).request.source.depth_km).toBeNull()
  })
})

it("an event's request comes back from the form as it was", () => {
  const request = mockEventRequest()
  expect(requestOf(draftOf(request)).request).toEqual(request)
})

it("an event's depth held by the locator keeps saying so", () => {
  const request = mockEventRequest()
  request.source.depth_km = { value: 10, from: "held_depth" }
  expect(requestOf(draftOf(request)).request.source.depth_km).toEqual({
    value: 10,
    from: "held_depth",
  })
})

describe("areas and gauges", () => {
  it("an area needs its four sides", () => {
    const area = { west: "118", east: "126", south: "20", north: "" }
    const part = requestOf({ ...filled(), area })
    expect(part.request.run.area).toBeNull()
    expect([...part.invalid]).toEqual(["area"])
    const whole = requestOf({ ...filled(), area: { ...area, north: "27.5" } })
    expect(whole.request.run.area).toEqual({
      value: { west: 118, east: 126, south: 20, north: 27.5 },
      from: "user",
    })
  })

  it("a blank gauge row is no gauge, a half one is an error", () => {
    const blank = { name: "", lat: "", lon: "" }
    const port = { name: " Port ", lat: "24.1", lon: "121.7" }
    const good = requestOf({ ...filled(), gauges: [blank, port] })
    expect(good.request.run.gauges).toEqual([
      { name: "Port", lat: 24.1, lon: 121.7 },
    ])
    expect(good.invalid.size).toBe(0)
    const half = requestOf({
      ...filled(),
      gauges: [{ ...port, lon: "" }],
    })
    expect(half.request.run.gauges).toEqual([])
    expect([...half.invalid]).toEqual(["gauges"])
  })
})

describe("the nodal planes of an event", () => {
  const event = () => draftOf(mockEventRequest())

  it("leaves the choice to the engine at first and sends both", () => {
    const draft = event()
    expect(planeChoice(draft)).toBe("auto")
    const { source } = requestOf(draft).request
    expect(source.strike).toEqual({ value: 57, from: "w_phase" })
    expect(source.other_plane).toEqual([211, 32, 66])
  })

  it("sends a chosen plane alone, as the solution's", () => {
    const draft = choosePlane(event(), "second")
    expect(planeChoice(draft)).toBe("second")
    const { source } = requestOf(draft).request
    expect([source.strike, source.dip, source.rake]).toEqual([
      { value: 211, from: "w_phase" },
      { value: 32, from: "w_phase" },
      { value: 66, from: "w_phase" },
    ])
    expect(source.other_plane).toBeNull()
    expect(planeChoice(choosePlane(draft, "auto"))).toBe("auto")
  })

  it("only the angle that is typed into a chosen plane is the user's", () => {
    const draft = withAngle(choosePlane(event(), "first"), "rake", "90", null)
    const { source } = requestOf(draft).request
    expect([source.strike, source.dip, source.rake]).toEqual([
      { value: 57, from: "w_phase" },
      { value: 61, from: "w_phase" },
      { value: 90, from: "user" },
    ])
  })

  it("a typed angle keeps the other two of the plane that was shown", () => {
    const draft = withAngle(event(), "dip", "25", [211, 32, 66])
    expect(planeChoice(draft)).toBeNull()
    const { source } = requestOf(draft).request
    expect(source.strike).toEqual({ value: 211, from: "w_phase" })
    expect(source.dip).toEqual({ value: 25, from: "user" })
    expect(source.rake).toEqual({ value: 66, from: "w_phase" })
    expect(source.other_plane).toBeNull()
  })

  it("does nothing without planes", () => {
    const draft = filled()
    expect(choosePlane(draft, "first")).toBe(draft)
    expect(planeChoice(draft)).toBeNull()
    expect(withAngle(draft, "strike", "30", null).numbers.strike.text).toBe(
      "30"
    )
  })
})

describe("the form of a request that comes back", () => {
  it("is the one it was made from, digit for digit", () => {
    let draft = filled()
    draft = withNumber(draft, "arrival_m", "0.0001")
    draft = withNumber(draft, "sea_level_m", "1.2345")
    draft = withNumber(draft, "lat", "23.83612345")
    draft = {
      ...draft,
      name: { text: "Test", from: "user" },
      choices: {
        ...draft.choices,
        model: { value: "jagurs", from: "user" },
        kajiura: { value: false, from: "user" },
      },
      area: { west: "118.00417", east: "126", south: "20", north: "27" },
      gauges: [{ name: "Port", lat: "24.123456", lon: "121.7" }],
    }
    expect(draftOf(requestOf(draft).request)).toEqual(draft)
  })

  it("keeps who gave each value, and the usual digits of an event's", () => {
    const request = mockEventRequest()
    request.source.depth_km = { value: 22.4567, from: "hypocentre" }
    const draft = draftOf(request)
    expect(draft.name).toEqual({
      text: "Hualien offshore",
      from: "hypocentre",
    })
    expect(draft.numbers.depth_km).toEqual({ text: "22.5", from: "hypocentre" })
    expect(draftOf(requestOf(draft).request)).toEqual(draft)
    // A chosen plane stands for itself.
    const chosen = choosePlane(draft, "second")
    const back = draftOf(requestOf(chosen).request)
    expect(back.numbers).toEqual(chosen.numbers)
  })
})
