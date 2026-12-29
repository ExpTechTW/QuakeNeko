import { describe, expect, it } from "vitest"

import type { TsunamiRunView } from "@/engine/tsunami.ts"
import { mockEventRequest } from "@/engine/tsunamiMock.ts"
import { isEmptyDraft, withNumber } from "./form.ts"
import {
  activeTab,
  closeTab,
  copyTab,
  firstTabs,
  isBusy,
  isEditable,
  layerMarks,
  LAYERS,
  openTab,
  patchTab,
  patchView,
  restoreRuns,
} from "./tabs.ts"

function run(id: number, state: TsunamiRunView["state"]): TsunamiRunView {
  return {
    id,
    state,
    error: null,
    name: `run ${id}`,
    model: "comcot",
    stage: null,
    done: 0,
    total: 0,
    simulated_s: 0,
    elapsed_s: 0,
    eta_s: null,
    eta_of: "run",
    frame: 0,
  }
}

/** Another event than the mock's. */
function eventNamed(name: string) {
  const request = mockEventRequest()
  request.source.name = { value: name, from: "hypocentre" }
  return request
}

const keys = (state: { tabs: readonly { key: number }[] }) =>
  state.tabs.map((tab) => tab.key)

describe("opening", () => {
  it("fills a blank tab that is there before it makes another", () => {
    const first = firstTabs(null)
    const filled = openTab(first, mockEventRequest())
    expect(keys(filled)).toEqual([1])
    expect(activeTab(filled).draft.name.text).toBe("Hualien offshore")
    const second = openTab(filled, eventNamed("Yilan"))
    expect(keys(second)).toEqual([1, 2])
    expect(second.active).toBe(2)
  })

  it("the same event goes to its tab until that is changed or started", () => {
    const state = openTab(firstTabs(mockEventRequest()), eventNamed("Yilan"))
    const again = openTab(state, mockEventRequest())
    expect(keys(again)).toEqual([1, 2])
    expect(again.active).toBe(1)
    const { draft } = activeTab(again)
    for (const patch of [
      { run: 7 },
      { starting: true },
      { draft: withNumber(draft, "mw", "7.6") },
    ]) {
      const changed = openTab(patchTab(again, 1, patch), mockEventRequest())
      expect(keys(changed)).toEqual([1, 2, 3])
      expect(changed.active).toBe(3)
    }
  })

  it("a blank one is not doubled", () => {
    const state = openTab(firstTabs(mockEventRequest()), null)
    expect(keys(state)).toEqual([1, 2])
    const again = openTab({ ...state, active: 1 }, null)
    expect(keys(again)).toEqual([1, 2])
    expect(again.active).toBe(2)
  })

  it("a copy has the form and no run", () => {
    const state = patchTab(firstTabs(mockEventRequest()), 1, { run: 7 })
    const copied = copyTab(state, 1)
    expect(activeTab(copied)).toMatchObject({ key: 2, run: null })
    expect(activeTab(copied).draft).toEqual(state.tabs[0]!.draft)
    expect(copyTab(state, 99)).toBe(state)
  })
})

describe("closing", () => {
  const three = () =>
    openTab(
      openTab(firstTabs(mockEventRequest()), eventNamed("Yilan")),
      eventNamed("Taitung")
    )

  it("the tab after the closed one becomes active, or the last", () => {
    const state = { ...three(), active: 2 }
    expect(closeTab(state, 2)).toMatchObject({ active: 3 })
    expect(closeTab({ ...state, active: 3 }, 3)).toMatchObject({ active: 2 })
    expect(closeTab(state, 1)).toMatchObject({ active: 2 })
    expect(closeTab(state, 99)).toBe(state)
  })

  it("there is always a tab", () => {
    const state = closeTab(firstTabs(mockEventRequest()), 1)
    expect(keys(state)).toEqual([2])
    expect(isEmptyDraft(activeTab(state).draft)).toBe(true)
  })
})

describe("the runs of before a reload", () => {
  it("each get a tab with their form, in place of the blank one", () => {
    const state = restoreRuns(firstTabs(null), [
      { id: 4, request: eventNamed("Yilan") },
      { id: 5, request: eventNamed("Taitung") },
    ])
    expect(state.tabs.map((tab) => [tab.run, tab.draft.name.text])).toEqual([
      [4, "Yilan"],
      [5, "Taitung"],
    ])
    expect(activeTab(state).run).toBe(5)
    expect(activeTab(state).draft.planes).not.toBeNull()
  })

  it("a filled tab stays and stays active", () => {
    const state = restoreRuns(firstTabs(mockEventRequest()), [
      { id: 4, request: eventNamed("Yilan") },
    ])
    expect(state.tabs.map((tab) => tab.run)).toEqual([4, null])
    expect(activeTab(state).run).toBeNull()
  })

  it("no runs change nothing", () => {
    const state = firstTabs(null)
    expect(restoreRuns(state, [])).toBe(state)
  })
})

it("a form can change until a run uses it, and again when that failed", () => {
  const tab = activeTab(firstTabs(null))
  expect(isEditable(tab, undefined)).toBe(true)
  expect(isEditable({ ...tab, starting: true }, undefined)).toBe(false)
  const started = { ...tab, run: 1 }
  const states = ["queued", "running", "done", "cancelled", "failed"] as const
  expect(states.map((s) => isEditable(started, run(1, s)))).toEqual([
    false,
    false,
    false,
    true,
    true,
  ])
  expect(states.map((s) => isBusy(started, run(1, s)))).toEqual([
    true,
    true,
    false,
    false,
    false,
  ])
  expect(isBusy(tab, undefined)).toBe(false)
  // The run is on its way, or the engine has not said a word of it yet.
  expect(isBusy({ ...tab, starting: true }, undefined)).toBe(true)
  expect(isBusy(started, undefined)).toBe(true)
})

it("what a tab shows is its own", () => {
  const state = openTab(firstTabs(mockEventRequest()), eventNamed("Yilan"))
  const changed = patchView(state, 1, { layer: "depth" })
  expect(changed.tabs.map((tab) => tab.view.layer)).toEqual([
    "depth",
    "max_eta",
  ])
})

it("the heights at the coast stand on the layers of the wave", () => {
  const without = LAYERS.filter((layer) => !layerMarks(layer).includes("coast"))
  expect(without).toEqual(["uplift", "initial", "depth"])
  expect(LAYERS.every((layer) => layerMarks(layer).includes("gauges"))).toBe(
    true
  )
})
