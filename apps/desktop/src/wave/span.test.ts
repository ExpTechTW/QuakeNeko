import { expect, it } from "vitest"

import { formatSpan, presetIndex, SPAN_PRESETS } from "./span.ts"

const templates: Record<string, string> = {
  "wave.seconds": "{n} s",
  "heli.minutes": "{n} min",
  "heli.hours": "{n} h",
}

const t = (key: string) => templates[key] ?? key

it("picks seconds, minutes, or hours and rounds when close to a whole unit", () => {
  expect(formatSpan(5, t)).toBe("5 s")
  expect(formatSpan(5.2, t)).toBe("5.2 s")
  expect(formatSpan(5.02, t)).toBe("5 s")
  expect(formatSpan(56, t)).toBe("56 s")
  expect(formatSpan(57, t)).toBe("1 min")
  expect(formatSpan(60, t)).toBe("1 min")
  expect(formatSpan(90, t)).toBe("1.5 min")
  expect(formatSpan(120, t)).toBe("2 min")
  expect(formatSpan(150, t)).toBe("2.5 min")
  expect(formatSpan(300, t)).toBe("5 min")
  expect(formatSpan(600, t)).toBe("10 min")
  expect(formatSpan(3000, t)).toBe("50 min")
  expect(formatSpan(3420, t)).toBe("1 h")
  expect(formatSpan(3600, t)).toBe("1 h")
  expect(formatSpan(5400, t)).toBe("1.5 h")
  expect(formatSpan(7200, t)).toBe("2 h")
  expect(formatSpan(Number.NaN, t)).toBe("0 s")
})

it("finds the preset a span is, within half a percent", () => {
  expect(SPAN_PRESETS).toEqual([
    10, 30, 60, 120, 300, 600, 1800, 3600, 7200, 21600,
  ])
  expect(presetIndex(120)).toBe(3)
  expect(presetIndex(120.4)).toBe(3)
  expect(presetIndex(121)).toBe(-1)
  expect(presetIndex(21600)).toBe(9)
  expect(presetIndex(0)).toBe(-1)
  expect(presetIndex(Number.NaN)).toBe(-1)
  expect(SPAN_PRESETS.map((s) => formatSpan(s, t))).toEqual([
    "10 s",
    "30 s",
    "1 min",
    "2 min",
    "5 min",
    "10 min",
    "30 min",
    "1 h",
    "2 h",
    "6 h",
  ])
})
