import type {
  TsunamiError,
  TsunamiOutcome,
  TsunamiRequest,
  TsunamiRunView,
} from "@/engine/tsunami.ts"
import { draftOf, emptyDraft, isEmptyDraft, type Draft } from "./form.ts"

/**
 * The tabs of the window, one per simulation. A tab holds its form and, once
 * started, the id of its run; the engine keeps the run. There is always a tab.
 */

/** What the map shows of a finished run. */
export const LAYERS = [
  "max_eta",
  "arrival_s",
  "surface",
  "max_speed",
  "uplift",
  "initial",
  "depth",
] as const
export type Layer = (typeof LAYERS)[number]

export const PANELS = ["zones", "gauges", "parameters", "diagnostics"] as const
export type Panel = (typeof PANELS)[number]

export const MARK_KINDS = ["coast", "gauges", "zones"] as const
export type MarkKind = (typeof MARK_KINDS)[number]

/**
 * The marks that stand on a layer. The heights at the coast belong to the wave;
 * on the sea floor and at the start they would cover what there is to see.
 */
export function layerMarks(layer: Layer): readonly MarkKind[] {
  return layer === "uplift" || layer === "initial" || layer === "depth"
    ? ["gauges"]
    : MARK_KINDS
}

export interface ResultView {
  layer: Layer
  /** The moment of the wave field that is shown, by its index. */
  frame: number
  panel: Panel
  /** Marks that are switched off. */
  hidden: readonly MarkKind[]
}

const FIRST_VIEW: ResultView = {
  layer: "max_eta",
  frame: 0,
  panel: "zones",
  hidden: [],
}

export interface Tab {
  key: number
  draft: Draft
  /** The engine's id of the run; null before the start. */
  run: number | null
  starting: boolean
  outcome: TsunamiOutcome | null
  /** Why it did not start, until the form changes. */
  failure: TsunamiError | null
  view: ResultView
}

export interface TabsState {
  tabs: readonly Tab[]
  active: number
  /** The key of the next tab. */
  next: number
}

function tabOf(key: number, draft: Draft, run: number | null = null): Tab {
  return {
    key,
    draft,
    run,
    starting: false,
    outcome: null,
    failure: null,
    view: FIRST_VIEW,
  }
}

function draftOrEmpty(request: TsunamiRequest | null): Draft {
  return request === null ? emptyDraft() : draftOf(request)
}

export function firstTabs(request: TsunamiRequest | null): TabsState {
  return { tabs: [tabOf(1, draftOrEmpty(request))], active: 1, next: 2 }
}

export function activeTab(state: TabsState): Tab {
  return state.tabs.find((tab) => tab.key === state.active) ?? state.tabs[0]!
}

function isBlank(tab: Tab): boolean {
  return tab.run === null && !tab.starting && isEmptyDraft(tab.draft)
}

function append(state: TabsState, draft: Draft): TabsState {
  return {
    tabs: [...state.tabs, tabOf(state.next, draft)],
    active: state.next,
    next: state.next + 1,
  }
}

/**
 * A tab filled from `request`; null asks for a blank one. A tab that has the
 * same form and was not started is taken, then a blank one.
 */
export function openTab(
  state: TabsState,
  request: TsunamiRequest | null
): TabsState {
  const draft = draftOrEmpty(request)
  const form = JSON.stringify(draft)
  const taken =
    state.tabs.find(
      (tab) =>
        tab.run === null && !tab.starting && JSON.stringify(tab.draft) === form
    ) ?? state.tabs.find(isBlank)
  return taken === undefined
    ? append(state, draft)
    : { ...patchTab(state, taken.key, { draft }), active: taken.key }
}

/** A new tab with the form of tab `key`: a run's own form stays as it was. */
export function copyTab(state: TabsState, key: number): TabsState {
  const tab = state.tabs.find((other) => other.key === key)
  return tab === undefined ? state : append(state, tab.draft)
}

/** The tabs without `key`; the next one, or a blank one, takes its place. */
export function closeTab(state: TabsState, key: number): TabsState {
  const at = state.tabs.findIndex((tab) => tab.key === key)
  if (at < 0) {
    return state
  }
  const tabs = state.tabs.filter((tab) => tab.key !== key)
  if (tabs.length === 0) {
    return append({ ...state, tabs }, emptyDraft())
  }
  return {
    ...state,
    tabs,
    active:
      state.active === key
        ? tabs[Math.min(at, tabs.length - 1)]!.key
        : state.active,
  }
}

export function patchTab(
  state: TabsState,
  key: number,
  patch: Partial<Omit<Tab, "key">>
): TabsState {
  return {
    ...state,
    tabs: state.tabs.map((tab) =>
      tab.key === key ? { ...tab, ...patch } : tab
    ),
  }
}

export function patchView(
  state: TabsState,
  key: number,
  patch: Partial<ResultView>
): TabsState {
  return {
    ...state,
    tabs: state.tabs.map((tab) =>
      tab.key === key ? { ...tab, view: { ...tab.view, ...patch } } : tab
    ),
  }
}

/** A run of the engine and what it was started with. */
export interface KnownRun {
  id: number
  request: TsunamiRequest
}

/**
 * A tab for each of the engine's runs that the page does not know, as after a
 * reload. A blank tab that was only there because there is always one goes.
 */
export function restoreRuns(
  state: TabsState,
  runs: readonly KnownRun[]
): TabsState {
  if (runs.length === 0) {
    return state
  }
  const kept = state.tabs.filter((tab) => !isBlank(tab))
  let next = state.next
  const tabs = [
    ...runs.map(({ id, request }) => {
      const tab = tabOf(next, draftOf(request), id)
      next += 1
      return tab
    }),
    ...kept,
  ]
  return {
    tabs,
    active: kept.some((tab) => tab.key === state.active)
      ? state.active
      : tabs[tabs.length - 1]!.key,
    next,
  }
}

/** The tab with its outcome, at the first moment of the wave field. */
export function withOutcome(
  state: TabsState,
  key: number,
  outcome: TsunamiOutcome
): TabsState {
  const tab = state.tabs.find((other) => other.key === key)
  return tab === undefined
    ? state
    : patchTab(state, key, {
        outcome,
        view: { ...tab.view, frame: 0 },
      })
}

/** What the engine last said of the run of `tab`. */
export function runOf(
  tab: Tab,
  runs: ReadonlyMap<number, TsunamiRunView>
): TsunamiRunView | undefined {
  return tab.run === null ? undefined : runs.get(tab.run)
}

/**
 * Whether its simulation starts, waits or runs: closing the tab stops it. The
 * engine has said nothing yet of a run that just started.
 */
export function isBusy(tab: Tab, run: TsunamiRunView | undefined): boolean {
  return (
    tab.starting ||
    (tab.run !== null &&
      (run === undefined || run.state === "queued" || run.state === "running"))
  )
}

/** Whether the form still can change: it cannot once a run used it. */
export function isEditable(tab: Tab, run: TsunamiRunView | undefined): boolean {
  if (tab.starting) {
    return false
  }
  return (
    tab.run === null || run?.state === "failed" || run?.state === "cancelled"
  )
}
