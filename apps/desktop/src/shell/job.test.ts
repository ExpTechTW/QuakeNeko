import { expect, it } from "vitest"

import { jobFraction, jobText } from "./job.ts"

const en: Record<string, string> = {
  "job.loading": "Loading waveforms",
  "job.model": "Loading the PhaseNet model",
  "job.picking": "Auto-picking",
  "job.associating": "Associating picks",
  "job.locating": "Locating",
  "job.magnitudes": "Computing magnitudes",
  "job.stations": "{done} / {total} stations",
  "job.channels": "{done} / {total} channels",
}

const t = (key: string) => en[key] ?? key

it("fills a counted stage and leaves the others without a unit", () => {
  expect(jobText({ stage: "loading", done: 3, total: 8 }, t)).toEqual({
    stage: "Loading waveforms",
    count: "3 / 8 channels",
    fraction: 3 / 8,
  })
  expect(jobText({ stage: "picking", done: 5, total: 8 }, t)).toEqual({
    stage: "Auto-picking",
    count: "5 / 8 stations",
    fraction: 5 / 8,
  })
  for (const stage of ["model", "associating", "locating", "magnitudes"]) {
    expect(jobText({ stage, done: 3, total: 8 }, t)).toEqual({
      stage: en[`job.${stage}`],
      count: null,
      fraction: 3 / 8,
    })
  }
})

it("is indeterminate when the engine has no total", () => {
  for (const stage of [
    "loading",
    "model",
    "picking",
    "associating",
    "locating",
    "magnitudes",
  ]) {
    expect(jobText({ stage, done: 0, total: 0 }, t)).toEqual({
      stage: en[`job.${stage}`],
      count: null,
      fraction: null,
    })
  }
  expect(jobFraction(0, 0)).toBeNull()
  expect(jobFraction(4, 4)).toBe(1)
  expect(jobFraction(9, 8)).toBe(1)
  expect(jobFraction(Number.NaN, 4)).toBeNull()
})
