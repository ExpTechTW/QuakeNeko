import { createElement } from "react"
import { renderToStaticMarkup } from "react-dom/server"
import { expect, it } from "vitest"

import { progressFigures } from "@/shell/job.ts"
import { ProgressLabel, ProgressTrack } from "./ProgressBar.tsx"

it("fills the track as far as the engine's fraction, with the value for assistive tech", () => {
  const html = renderToStaticMarkup(
    createElement(ProgressTrack, {
      fraction: 0.375,
      label: "Fetching",
      fillData: { "data-x-fill": "" },
    })
  )
  expect(html).toContain('role="progressbar"')
  expect(html).toContain('aria-valuenow="37"')
  expect(html).toContain("width:37.5%")
  expect(html).toContain("data-x-fill")
  expect(html).toContain("bg-foreground")
  expect(html).not.toContain("qn-progress-pulse")
})

it("pulses the whole track while the total is unknown, with no value", () => {
  const html = renderToStaticMarkup(
    createElement(ProgressTrack, {
      fraction: null,
      label: "Fetching",
      pulseData: { "data-x-pulse": "" },
    })
  )
  expect(html).toContain("qn-progress-pulse")
  expect(html).toContain("w-full")
  expect(html).toContain("data-x-pulse")
  expect(html).not.toContain("aria-valuenow")
  expect(html).not.toContain("data-progress-fill")
})

it("labels every bar the same way: stage, done / total, percentage", () => {
  const html = renderToStaticMarkup(
    createElement(ProgressLabel, {
      stage: "Auto-picking",
      figures: progressFigures(3, 8, "3 / 8 stations"),
      countData: { "data-x-count": "" },
    })
  )
  expect(html).toMatch(
    /Auto-picking<\/span><span[^>]*data-x-count="">3 \/ 8 stations<\/span><span[^>]*>38%<\/span>/
  )
  const unknown = renderToStaticMarkup(
    createElement(ProgressLabel, {
      stage: "Locating",
      figures: progressFigures(0, 0),
    })
  )
  expect(unknown).toContain("Locating")
  expect(unknown).not.toContain("%")
  expect(unknown).not.toContain(" / ")
})
