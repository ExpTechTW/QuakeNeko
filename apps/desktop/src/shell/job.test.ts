import { expect, it } from "vitest"

import {
  formatEta,
  historyProgressDisplay,
  jobFraction,
  jobText,
  progressFigures,
  progressPercent,
  shownProgress,
  stageHandover,
} from "./job.ts"

const en: Record<string, string> = {
  "job.loading": "Loading waveforms",
  "job.model": "Loading picker model",
  "job.picking": "Auto-picking",
  "job.associating": "Associating picks",
  "job.locating": "Locating",
  "job.magnitudes": "Computing magnitudes",
  "job.global_query": "Querying global stations",
  "job.global_adding": "Adding global stations",
  "job.far_picking": "Picking distant stations",
  "job.far_repicking": "Picking distant stations again",
  "job.depth_phases": "Stacking depth phases",
  "job.stations": "{done} / {total} stations",
  "job.channels": "{done} / {total} channels",
  "history.loading": "Fetching historical waveforms from FDSN…",
  "history.stage_discovering": "Querying station & channel list…",
  "history.stage_responses": "Fetching instrument responses…",
  "history.stage_fallback": "Trying other sources for missing stations…",
  "history.eta_soon": "Almost done",
  "history.eta_seconds": "~{s}s remaining",
  "history.eta_minutes": "~{m}m {s}s remaining",
}

const t = (key: string) => en[key] ?? key

it("fills a counted stage with its unit and the others with a bare count, each with its percentage", () => {
  expect(jobText({ stage: "loading", done: 3, total: 8 }, t)).toEqual({
    stage: "Loading waveforms",
    count: "3 / 8 channels",
    percent: "38%",
    fraction: 3 / 8,
  })
  expect(jobText({ stage: "picking", done: 5, total: 8 }, t)).toEqual({
    stage: "Auto-picking",
    count: "5 / 8 stations",
    percent: "63%",
    fraction: 5 / 8,
  })
  expect(jobText({ stage: "global_adding", done: 6, total: 24 }, t)).toEqual({
    stage: "Adding global stations",
    count: "6 / 24 stations",
    percent: "25%",
    fraction: 6 / 24,
  })
  expect(jobText({ stage: "far_picking", done: 3, total: 12 }, t)).toEqual({
    stage: "Picking distant stations",
    count: "3 / 12 stations",
    percent: "25%",
    fraction: 3 / 12,
  })
  expect(jobText({ stage: "far_repicking", done: 1, total: 4 }, t)).toEqual({
    stage: "Picking distant stations again",
    count: "1 / 4 stations",
    percent: "25%",
    fraction: 1 / 4,
  })
  for (const stage of [
    "model",
    "associating",
    "locating",
    "magnitudes",
    "global_query",
  ]) {
    expect(jobText({ stage, done: 3, total: 8 }, t)).toEqual({
      stage: en[`job.${stage}`],
      count: "3 / 8",
      percent: "38%",
      fraction: 3 / 8,
    })
  }
})

it("never shows 100 % before the work is done", () => {
  expect(progressPercent(199, 200)).toBe(99)
  expect(progressPercent(200, 200)).toBe(100)
  expect(progressPercent(1, 3)).toBe(33)
  expect(progressPercent(0, 0)).toBeNull()
  expect(progressFigures(199, 200)).toEqual({
    fraction: 199 / 200,
    count: "199 / 200",
    percent: "99%",
  })
  expect(progressFigures(2, 5, "2 / 5 stations").count).toBe("2 / 5 stations")
  expect(progressFigures(0, 0, "0 / 0 stations")).toEqual({
    fraction: null,
    count: null,
    percent: null,
  })
})

it("is indeterminate when the engine has no total", () => {
  for (const stage of [
    "loading",
    "model",
    "picking",
    "associating",
    "locating",
    "magnitudes",
    "global_query",
    "global_adding",
    "far_picking",
    "far_repicking",
    "depth_phases",
  ]) {
    expect(jobText({ stage, done: 0, total: 0 }, t)).toEqual({
      stage: en[`job.${stage}`],
      count: null,
      percent: null,
      fraction: null,
    })
  }
  expect(jobFraction(0, 0)).toBeNull()
  expect(jobFraction(4, 4)).toBe(1)
  expect(jobFraction(9, 8)).toBe(1)
  expect(jobFraction(Number.NaN, 4)).toBeNull()
})

it("hands over to the final message instead of a count the engine has passed", () => {
  const early = { stage: "picking", done: 0, total: 8 }
  const live = { stage: "associating", done: 0, total: 0 }
  expect(shownProgress(live, early, 50, false, 700)).toBe(live)
  // picking 8/8, associating and the result landed in one frame: the bar
  // last drew 0 / 8. With a result message, that stale count is not shown.
  expect(shownProgress(null, early, 300, true, 700)).toBeNull()
  // A job that ends without a message stays readable for the minimum time.
  expect(shownProgress(null, early, 300, false, 700)).toBe(early)
  expect(shownProgress(null, early, 700, false, 700)).toBeNull()
  expect(shownProgress(null, null, 0, false, 700)).toBeNull()
})

it("counts loading in channels and picking in stations, up to the total", () => {
  expect(jobText({ stage: "loading", done: 24, total: 24 }, t)).toEqual({
    stage: "Loading waveforms",
    count: "24 / 24 channels",
    percent: "100%",
    fraction: 1,
  })
  expect(jobText({ stage: "picking", done: 8, total: 8 }, t).count).toBe(
    "8 / 8 stations"
  )
})

it("shows a stage at its full count before the next one takes over", () => {
  const partial = { stage: "loading", done: 16, total: 24 }
  const full = { stage: "loading", done: 24, total: 24 }
  const picking = { stage: "picking", done: 0, total: 0 }
  const associating = { stage: "associating", done: 0, total: 0 }
  // The last 8 channels settled and picking started in the same instant: the
  // bar last drew 16 / 24, so it first draws 24 / 24 for the minimum time.
  expect(stageHandover(picking, partial, null, 1000, 400)).toEqual({
    progress: full,
    until: 1400,
  })
  // Later stages landing meanwhile do not cut the full count short.
  expect(stageHandover(associating, full, 1000, 1200, 400)).toEqual({
    progress: full,
    until: 1400,
  })
  // Nor does the end of the job: the result message follows the full count.
  expect(stageHandover(null, full, 1000, 1300, 400)).toEqual({
    progress: full,
    until: 1400,
  })
  expect(stageHandover(associating, full, 1000, 1400, 400)).toEqual({
    progress: associating,
    until: null,
  })
  // A full count already drawn long enough hands over at once.
  expect(stageHandover(picking, full, 0, 1000, 400).progress).toBe(picking)
})

it("hands over at once when nothing was counted or the job stopped short", () => {
  const partial = { stage: "loading", done: 16, total: 24 }
  const more = { stage: "loading", done: 20, total: 24 }
  const model = { stage: "model", done: 0, total: 0 }
  const picking = { stage: "picking", done: 0, total: 8 }
  expect(stageHandover(more, partial, null, 1000, 400)).toEqual({
    progress: more,
    until: null,
  })
  expect(stageHandover(picking, model, null, 1000, 400).progress).toBe(picking)
  expect(stageHandover(picking, null, null, 1000, 400).progress).toBe(picking)
  // Ended before the count was full (cancelled, failed): not shown as done.
  expect(stageHandover(null, partial, null, 1000, 400)).toEqual({
    progress: null,
    until: null,
  })
})

it("formats history fetch progress and estimated remaining time", () => {
  expect(formatEta(null, t)).toBeNull()
  expect(formatEta(-1, t)).toBeNull()
  expect(formatEta(0.4, t)).toBe("Almost done")
  expect(formatEta(11.2, t)).toBe("~12s remaining")
  expect(formatEta(75.1, t)).toBe("~1m 16s remaining")

  expect(
    historyProgressDisplay(
      { stage: "discovering", done: 0, total: 0, eta_s: null },
      t
    )
  ).toEqual({
    stageLabel: "Querying station & channel list…",
    fraction: null,
    percent: null,
    done: 0,
    total: 0,
    etaLabel: null,
  })
  expect(
    historyProgressDisplay(
      { stage: "waveforms", done: 30, total: 120, eta_s: 14.3 },
      t
    )
  ).toEqual({
    stageLabel: "Fetching historical waveforms from FDSN…",
    fraction: 0.25,
    percent: 25,
    done: 30,
    total: 120,
    etaLabel: "~15s remaining",
  })
  expect(
    historyProgressDisplay(
      { stage: "responses", done: 118, total: 120, eta_s: 0.5 },
      t
    )
  ).toEqual({
    stageLabel: "Fetching instrument responses…",
    fraction: 118 / 120,
    percent: 98,
    done: 118,
    total: 120,
    etaLabel: "Almost done",
  })
  // Other sources for stations left without data: the engine's real counts.
  expect(
    historyProgressDisplay(
      { stage: "fallback", done: 120, total: 126, eta_s: null },
      t
    )
  ).toEqual({
    stageLabel: "Trying other sources for missing stations…",
    fraction: 120 / 126,
    percent: 95,
    done: 120,
    total: 126,
    etaLabel: null,
  })
})
