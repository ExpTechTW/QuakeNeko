import {
  taiwanBhzRows,
  type AutoEventItem,
  type EventCommand,
  type IntensityScaleId,
  type MapMode,
  type RowKind,
  type TimeWindow,
  type WaveFilter,
} from "@/engine/client.ts"
import { nslcKey, toNslc } from "@/engine/nslc.ts"
import { markSeen, readSeen, type AutoSeen } from "@/monitor/unread.ts"
import type { WorkspaceLayout } from "./sections.ts"

// The NSLC helpers live in `engine/nslc.ts`; re-exported for existing importers.
export { nslcKey, stationOf, toNslc } from "@/engine/nslc.ts"

/**
 * All page state that is not engine output, in one store (docs/DESIGN.md,
 * "Frontend state"). Actions are pure `(state, ...args) => state` functions
 * that return the same object when nothing changes, so subscribers only
 * re-render on real changes.
 */

export type PaneId = "wave" | "top"
export type Phase = "P" | "S"
export type SelectMode = "only" | "toggle" | "range"
/**
 * The left column's tab. `data` (資料: the history query and file import)
 * is the review desk's only: the manual window's layout is not stored, so
 * a stored layout never names it.
 */
export type LeftTab = "data" | "map" | "channels" | "log"
export type RightTab = "locate" | "event"
export type MapBase = "standard" | "terrain" | "streets"
/**
 * The folds of the manual window's review inspector: its four numbered
 * sections and the event lists under them (`src/panes/EventPane.tsx`).
 */
export type EventSection =
  "summary" | "events" | "picks" | "locate" | "magnitude"

export interface WaveRow {
  nslc: string
  kind: RowKind
}

/**
 * What runs after the confirm-discard dialog, or at once when it would lose
 * no unsaved edits (docs/DESIGN.md, "Workspace": only removing an event or
 * clearing the workspace discards anything).
 */
export type ConfirmAction =
  | { kind: "remove_event"; id: string; keep_picks: boolean }
  | { kind: "clear_workspace" }

/**
 * Adds an event to the workspace or selects it there. Never discards
 * anything, so it never asks; the wave pane moves to the event once the
 * engine has answered.
 */
export type OpenAction =
  | { kind: "new_event" }
  | { kind: "load_catalog_event"; id: string }
  | { kind: "open_event"; path: string }
  | { kind: "open_auto_event"; id: string }

export type SettingsTab =
  | "general"
  | "sources"
  | "responses"
  | "display"
  | "monitor"
  | "discord"
  | "time"
  | "shortcuts"
  | "backup"
  | "about"

export type Modal =
  | null
  | { kind: "settings"; tab?: SettingsTab }
  | { kind: "shortcuts" }
  | { kind: "confirm"; then: ConfirmAction }
  | {
      kind: "confirm_autopick"
      manualCount: number
      cmd: EventCommand
    }
  | { kind: "delete_auto"; event: AutoEventItem }
  | { kind: "share_report"; waitAutoId?: string }
  /** The 震度 map as an image: the scale and window the map showed. */
  | { kind: "share_intensity"; scale: IntensityScaleId; t0: number; t1: number }
  /** A wave row's details over the time range it showed (`t0`..`t1`). */
  | { kind: "channel_details"; nslc: string; t0?: number; t1?: number }
  /** Response files dropped on the review desk: use them for now or save them. */
  | { kind: "response_import"; paths: string[] }

export interface LeftState {
  tab: LeftTab
  collapsed: boolean
}

/**
 * Whether the map's legend is open, per map mode (定位, 震度). Both start
 * collapsed, so the map is clear until the user opens the key. The user's
 * toggle is kept with the layout.
 */
export interface MapLegendState {
  locate: boolean
  intensity: boolean
}

/** A side column's width limits, CSS px. */
export interface SideWidthLimits {
  defaultPx: number
  minPx: number
  maxPx: number
}

/**
 * The left column's width (`leftWidthPx`); the engine checks the same range
 * (`LEFT_WIDTH_RANGE`, crates/qn-engine/src/config.rs).
 */
export const LEFT_WIDTH: SideWidthLimits = {
  defaultPx: 320,
  minPx: 240,
  maxPx: 680,
}

/** The right column's width (`rightWidthPx`; `RIGHT_WIDTH_RANGE` in Rust). */
export const RIGHT_WIDTH: SideWidthLimits = {
  defaultPx: 340,
  minPx: 280,
  maxPx: 720,
}

/** `px` rounded to a whole pixel and clamped to `limits`; the default when not finite. */
export function clampSideWidth(px: number, limits: SideWidthLimits): number {
  if (!Number.isFinite(px)) {
    return limits.defaultPx
  }
  return Math.min(limits.maxPx, Math.max(limits.minPx, Math.round(px)))
}

export interface EventPanelState {
  tab: RightTab
  collapsed: boolean
  open: Record<EventSection, boolean>
}

export interface HeliState {
  nslc: string | null
  follow: boolean
  line_s: number
  span_h: number
  /** Null follows now. Not persisted. */
  end: number | null
  filter: WaveFilter
  /** Display kind (`wave`, `spectrogram`, `spectra`, `particle_motion`). */
  kind: RowKind
}

/**
 * The map's base and layer toggles in the page's camelCase: the engine's
 * `map` section (docs/STATE.md P18).
 */
export interface MapState {
  base: MapBase
  showCatalog: boolean
  showLabels: boolean
  /** Draw gdms-eq P (solid) / S (dashed) arrival location circles on the map. */
  showCircles: boolean
  /** 定位 or 震度. */
  mode: MapMode
  /** The scale the 震度 mode draws. */
  intensityScale: IntensityScaleId
}

/** Which picks the wave rows draw (docs/DESIGN.md, "Workspace"). */
export type PickDisplay = "current" | "all"

export interface Cursor {
  t: number
  nslc: string | null
}

export interface WorkspaceState {
  rows: WaveRow[]
  /**
   * User's channel list captured before opening an event (catalogue, saved,
   * automatic) so exiting the event restores their channels and view kinds.
   * Transient — never persisted over the user's channels.
   */
  savedRows: WaveRow[] | null
  /**
   * User's time window captured before opening an event so exiting the event
   * restores their exact pre-event span (e.g. 10m / 1h live spectrogram).
   * Transient — never persisted over the user's window.
   */
  savedWindow: TimeWindow | null
  /** Selected rows, always in row order. */
  selection: string[]
  /** Where a range selection starts. */
  anchor: string | null
  window: TimeWindow
  history: TimeWindow[]
  filter: WaveFilter
  lastFilter: WaveFilter
  armed: Phase | null
  activePane: PaneId
  left: LeftState
  eventPanel: EventPanelState
  /** (P) The map's legend, open or closed per map mode. */
  mapLegend: MapLegendState
  /** The left column's width, CSS px, within `LEFT_WIDTH`. */
  leftWidthPx: number
  /** The right column's width, CSS px, within `RIGHT_WIDTH`. */
  rightWidthPx: number
  heli: HeliState
  cursor: Cursor | null
  /**
   * The selected pick (a `PickItem.id`): ringed on the rows, marked in the
   * tables, and the pick the pick keys act on. Not persisted.
   */
  selectedPick: string | null
  logSeen: number
  /** (P) Each automatic event's revision when the 事件 tab last showed it. */
  autoSeen: AutoSeen
  modal: Modal
  /**
   * Response files dropped while another modal was open: asked about once
   * it closes (`askResponses`). Not persisted.
   */
  pendingResponses: string[]
  /** A one-shot "fly here" or "return to default/latest" request for the map; `seq` makes repeats distinct. */
  mapFocus:
    | { lat: number; lon: number; seq: number }
    | { reset: true; seq: number }
    | null
  /**
   * A one-shot request for the review inspector to scroll a section into
   * view (`revealSection`); `seq` makes repeats distinct. The inspector
   * clears it once it has scrolled (`clearReveal`). Not persisted.
   */
  inspectorReveal: { section: EventSection; seq: number } | null
}

export const HISTORY_MAX = 50
export const MIN_SPAN_S = 0.5
export const MAX_SPAN_S = 2 * 86400
export const BOX_MIN_S = 0.5
// Default live startup window: 10 minutes.
export const DEFAULT_LIVE_SPAN_S = 600
export const STARTUP_SPAN_PRESETS = [
  60, 180, 300, 600, 900, 1800, 3600, 7200,
] as const
export const LINE_SECONDS = [300, 600, 900, 1800, 3600]
export const SPAN_HOURS = [2, 6, 12, 24, 48]

export const NO_FILTER: WaveFilter = { kind: "none" }
export const DEFAULT_LAST_FILTER: WaveFilter = {
  kind: "bandpass",
  low_hz: 1,
  high_hz: 10,
}

export function defaultRows(): WaveRow[] {
  return taiwanBhzRows().map((row) => ({
    nslc: nslcKey(row.nslc),
    kind: row.kind,
  }))
}

export function defaultWorkspace(): WorkspaceState {
  return {
    rows: defaultRows(),
    savedRows: null,
    savedWindow: null,
    selection: [],
    anchor: null,
    window: { kind: "live", span_s: DEFAULT_LIVE_SPAN_S },
    history: [],
    filter: NO_FILTER,
    lastFilter: DEFAULT_LAST_FILTER,
    armed: null,
    activePane: "wave",
    left: { tab: "map", collapsed: false },
    eventPanel: {
      tab: "locate",
      collapsed: false,
      open: {
        summary: true,
        events: true,
        picks: true,
        locate: true,
        magnitude: true,
      },
    },
    mapLegend: { locate: false, intensity: false },
    leftWidthPx: LEFT_WIDTH.defaultPx,
    rightWidthPx: RIGHT_WIDTH.defaultPx,
    heli: {
      nslc: null,
      follow: true,
      line_s: 900,
      span_h: 12,
      end: null,
      filter: NO_FILTER,
      kind: "wave",
    },
    cursor: null,
    selectedPick: null,
    logSeen: 0,
    autoSeen: {},
    modal: null,
    pendingResponses: [],
    mapFocus: null,
    inspectorReveal: null,
  }
}

// ---------------------------------------------------------------- helpers

export function clampSpan(span: number): number {
  if (!Number.isFinite(span)) {
    return DEFAULT_LIVE_SPAN_S
  }
  return Math.min(MAX_SPAN_S, Math.max(MIN_SPAN_S, span))
}

/** The window's edges; a live window ends at `now`. */
export function windowEdges(
  window: TimeWindow,
  now: number
): { t0: number; t1: number } {
  if (window.kind === "live") {
    return { t0: now - window.span_s, t1: now }
  }
  return { t0: window.t0, t1: window.t1 }
}

export function windowSpan(window: TimeWindow): number {
  return window.kind === "live" ? window.span_s : window.t1 - window.t0
}

/** A fixed window, shifted back so it never ends after `now`. */
export function fixedAt(t0: number, t1: number, now: number): TimeWindow {
  if (Number.isFinite(now) && t1 > now) {
    return { kind: "fixed", t0: t0 - (t1 - now), t1: now }
  }
  return { kind: "fixed", t0, t1 }
}

export function sameWindow(a: TimeWindow, b: TimeWindow): boolean {
  if (a.kind === "live" && b.kind === "live") {
    return a.span_s === b.span_s
  }
  if (a.kind === "fixed" && b.kind === "fixed") {
    return a.t0 === b.t0 && a.t1 === b.t1
  }
  return false
}

export function sameFilter(a: WaveFilter, b: WaveFilter): boolean {
  if (a.kind !== b.kind) {
    return false
  }
  if (a.kind === "none" || b.kind === "none") {
    return a.kind === b.kind
  }
  if (
    (a.order ?? 4) !== (b.order ?? 4) ||
    Boolean(a.zero_phase) !== Boolean(b.zero_phase)
  ) {
    return false
  }
  switch (a.kind) {
    case "highpass":
      return b.kind === "highpass" && a.low_hz === b.low_hz
    case "lowpass":
      return b.kind === "lowpass" && a.high_hz === b.high_hz
    case "bandpass":
      return (
        b.kind === "bandpass" &&
        a.low_hz === b.low_hz &&
        a.high_hz === b.high_hz
      )
  }
}

function pushHistory(history: TimeWindow[], window: TimeWindow): TimeWindow[] {
  return [...history, window].slice(-HISTORY_MAX)
}

function navigate(state: WorkspaceState, next: TimeWindow): WorkspaceState {
  if (sameWindow(state.window, next)) {
    return state
  }
  return {
    ...state,
    window: next,
    history: pushHistory(state.history, state.window),
  }
}

function inRowOrder(rows: WaveRow[], keys: Iterable<string>): string[] {
  const wanted = new Set(keys)
  return rows.filter((row) => wanted.has(row.nslc)).map((row) => row.nslc)
}

function sameList(a: string[], b: string[]): boolean {
  return a.length === b.length && a.every((value, index) => value === b[index])
}

function withSelection(
  state: WorkspaceState,
  selection: string[],
  anchor: string | null
): WorkspaceState {
  if (sameList(state.selection, selection) && state.anchor === anchor) {
    return state
  }
  return { ...state, selection, anchor }
}

function merge<T extends object>(current: T, patch: Partial<T>): T {
  const keys = Object.keys(patch) as (keyof T)[]
  if (keys.every((key) => Object.is(current[key], patch[key]))) {
    return current
  }
  return { ...current, ...patch }
}

function withSlice<K extends keyof WorkspaceState>(
  state: WorkspaceState,
  key: K,
  value: WorkspaceState[K]
): WorkspaceState {
  return Object.is(state[key], value) ? state : { ...state, [key]: value }
}

// ---------------------------------------------------------------- actions

/** The unified view kind shared by the wave pane rows (majority, else first, else `"wave"`). */
export function activeRowKind(rows: readonly WaveRow[]): RowKind {
  if (rows.length === 0) {
    return "wave"
  }
  const counts = new Map<RowKind, number>()
  let best: RowKind = rows[0]!.kind
  let bestCount = 0
  for (const row of rows) {
    const next = (counts.get(row.kind) ?? 0) + 1
    counts.set(row.kind, next)
    if (next > bestCount) {
      best = row.kind
      bestCount = next
    }
  }
  return best
}

function channelComponentRank(cha: string): number {
  const last = cha.at(-1)?.toUpperCase() ?? ""
  if (last === "Z") {
    return 0
  }
  if (last === "N" || last === "1") {
    return 1
  }
  if (last === "E" || last === "2") {
    return 2
  }
  return 3
}

/** Ordering among components of the same station: net, loc, band, Z -> N/1 -> E/2. */
function compareStationComponent(a: string, b: string): number {
  const [na = "", , la = "", ca = ""] = a.split(".")
  const [nb = "", , lb = "", cb = ""] = b.split(".")
  return (
    na.localeCompare(nb) ||
    la.localeCompare(lb) ||
    ca.slice(0, -1).localeCompare(cb.slice(0, -1)) ||
    channelComponentRank(ca) - channelComponentRank(cb) ||
    ca.localeCompare(cb)
  )
}

/**
 * Groups channels sharing the same station name together in canonical
 * three-component order (`Z`, `N`/`1`, `E`/`2`), preserving the first-appearance
 * order of distinct stations.
 */
export function groupStationRows(rows: WaveRow[]): WaveRow[] {
  if (rows.length <= 1) {
    return rows
  }
  const order: string[] = []
  const buckets = new Map<string, WaveRow[]>()
  for (const row of rows) {
    const sta = row.nslc.split(".")[1] || row.nslc
    let group = buckets.get(sta)
    if (!group) {
      group = []
      buckets.set(sta, group)
      order.push(sta)
    }
    group.push(row)
  }
  const grouped: WaveRow[] = []
  for (const sta of order) {
    const group = buckets.get(sta)!
    if (group.length > 1) {
      group.sort((a, b) => compareStationComponent(a.nslc, b.nslc))
    }
    grouped.push(...group)
  }
  return grouped
}

/** Adds channels not shown yet, grouping three components of the same station together. */
function addRows(
  state: WorkspaceState,
  nslcs: string[],
  kind?: RowKind
): WorkspaceState {
  const rowKind = kind ?? activeRowKind(state.rows)
  const present = new Set(state.rows.map((row) => row.nslc))
  const added: WaveRow[] = []
  for (const nslc of nslcs) {
    if (!present.has(nslc)) {
      present.add(nslc)
      added.push({ nslc, kind: rowKind })
    }
  }
  if (added.length === 0) {
    return state
  }
  const rows = groupStationRows([...state.rows, ...added])
  const selected = new Set(state.selection)
  const selection =
    selected.size > 1
      ? rows.filter((row) => selected.has(row.nslc)).map((row) => row.nslc)
      : state.selection
  return { ...state, rows, selection }
}

function removeRows(state: WorkspaceState, nslcs: string[]): WorkspaceState {
  const gone = new Set(nslcs)
  const rows = state.rows.filter((row) => !gone.has(row.nslc))
  if (rows.length === state.rows.length) {
    return state
  }
  return {
    ...state,
    rows,
    selection: state.selection.filter((nslc) => !gone.has(nslc)),
    anchor:
      state.anchor !== null && gone.has(state.anchor) ? null : state.anchor,
  }
}

/** Removes the channels when all are shown, otherwise adds the missing ones. */
function toggleRows(state: WorkspaceState, nslcs: string[]): WorkspaceState {
  if (nslcs.length === 0) {
    return state
  }
  const present = new Set(state.rows.map((row) => row.nslc))
  return nslcs.every((nslc) => present.has(nslc))
    ? removeRows(state, nslcs)
    : addRows(state, nslcs)
}

/** Moves a row up (`-1`) or down (`+1`), stopping at the ends. */
function moveRow(
  state: WorkspaceState,
  nslc: string,
  delta: number
): WorkspaceState {
  const from = state.rows.findIndex((row) => row.nslc === nslc)
  if (from < 0) {
    return state
  }
  return reorderRow(state, nslc, from + delta)
}

/** Moves a row directly to `targetIndex` (clamped to `[0, rows.length - 1]`). */
function reorderRow(
  state: WorkspaceState,
  nslc: string,
  targetIndex: number
): WorkspaceState {
  const from = state.rows.findIndex((row) => row.nslc === nslc)
  if (from < 0) {
    return state
  }
  const to = Math.min(state.rows.length - 1, Math.max(0, targetIndex))
  if (to === from) {
    return state
  }
  const rows = [...state.rows]
  const [moved] = rows.splice(from, 1)
  if (!moved) {
    return state
  }
  rows.splice(to, 0, moved)
  return {
    ...state,
    rows,
    selection: inRowOrder(rows, state.selection),
  }
}

function setKind(
  state: WorkspaceState,
  nslcs: string[],
  kind: RowKind
): WorkspaceState {
  const targets = new Set(nslcs)
  if (!state.rows.some((row) => targets.has(row.nslc) && row.kind !== kind)) {
    return state
  }
  return {
    ...state,
    rows: state.rows.map((row) =>
      targets.has(row.nslc) ? { ...row, kind } : row
    ),
  }
}

/** Switches every wave row uniformly to `kind`. */
function setAllKind(state: WorkspaceState, kind: RowKind): WorkspaceState {
  if (!state.rows.some((row) => row.kind !== kind)) {
    return state
  }
  return {
    ...state,
    rows: state.rows.map((row) => (row.kind === kind ? row : { ...row, kind })),
  }
}

function select(
  state: WorkspaceState,
  nslc: string,
  mode: SelectMode
): WorkspaceState {
  const index = state.rows.findIndex((row) => row.nslc === nslc)
  if (index < 0) {
    return state
  }
  if (mode === "only") {
    return withSelection(state, [nslc], nslc)
  }
  if (mode === "toggle") {
    const next = state.selection.includes(nslc)
      ? state.selection.filter((item) => item !== nslc)
      : inRowOrder(state.rows, [...state.selection, nslc])
    return withSelection(state, next, nslc)
  }
  const anchorIndex =
    state.anchor === null
      ? -1
      : state.rows.findIndex((row) => row.nslc === state.anchor)
  if (anchorIndex < 0) {
    return withSelection(state, [nslc], nslc)
  }
  const lo = Math.min(anchorIndex, index)
  const hi = Math.max(anchorIndex, index)
  return withSelection(
    state,
    state.rows.slice(lo, hi + 1).map((row) => row.nslc),
    state.anchor
  )
}

function selectAll(state: WorkspaceState): WorkspaceState {
  return withSelection(
    state,
    state.rows.map((row) => row.nslc),
    state.anchor ?? state.rows[0]?.nslc ?? null
  )
}

function clearSelection(state: WorkspaceState): WorkspaceState {
  return withSelection(state, [], null)
}

function step(state: WorkspaceState, delta: 1 | -1): WorkspaceState {
  const count = state.rows.length
  if (count === 0) {
    return state
  }
  const focus = state.anchor ?? state.selection.at(-1) ?? null
  const at =
    focus === null ? -1 : state.rows.findIndex((row) => row.nslc === focus)
  const next =
    at < 0
      ? delta > 0
        ? 0
        : count - 1
      : Math.min(count - 1, Math.max(0, at + delta))
  const nslc = state.rows[next]?.nslc
  return nslc === undefined ? state : withSelection(state, [nslc], nslc)
}

function selectPrev(state: WorkspaceState): WorkspaceState {
  return step(state, -1)
}

function selectNext(state: WorkspaceState): WorkspaceState {
  return step(state, 1)
}

/**
 * Sets the window. With `push`, the previous window goes on the history.
 * With `now`, a fixed window is shifted back so it does not end in the future.
 */
function setWindow(
  state: WorkspaceState,
  window: TimeWindow,
  options: { push?: boolean; now?: number } = {}
): WorkspaceState {
  let next = window
  if (next.kind === "fixed") {
    if (!(next.t1 > next.t0)) {
      return state
    }
    if (options.now !== undefined) {
      next = fixedAt(next.t0, next.t1, options.now)
    }
  } else {
    next = { kind: "live", span_s: clampSpan(next.span_s) }
  }
  if (sameWindow(state.window, next)) {
    return state
  }
  return options.push ? navigate(state, next) : { ...state, window: next }
}

function restoreSavedRows(state: WorkspaceState): WorkspaceState {
  const savedRows = state.savedRows
  const savedWindow = state.savedWindow
  if (!savedRows && !savedWindow) {
    return state
  }
  const rows = savedRows ?? state.rows
  const kept = new Set(rows.map((row) => row.nslc))
  const selection = rows
    .filter((row) => state.selection.includes(row.nslc))
    .map((row) => row.nslc)
  const window = savedWindow
    ? savedWindow.kind === "live"
      ? { kind: "live" as const, span_s: clampSpan(savedWindow.span_s) }
      : savedWindow
    : state.window
  return {
    ...state,
    rows,
    savedRows: null,
    savedWindow: null,
    window,
    selection,
    anchor:
      state.anchor !== null && kept.has(state.anchor) ? state.anchor : null,
  }
}

/**
 * Switches the wave window to an opened event's scope, preserving the user's
 * pre-event window in `savedWindow` (captured once per event session so
 * hopping from event A to event B keeps the original live/fixed span intact).
 */
function enterEventWindow(
  state: WorkspaceState,
  next: TimeWindow,
  options: { push?: boolean; now?: number } = {}
): WorkspaceState {
  const savedWindow = state.savedWindow ?? state.window
  const updated = setWindow(state, next, options)
  return updated.savedWindow === savedWindow
    ? updated
    : { ...updated, savedWindow }
}

/**
 * Replaces the wave rows with an opened event's channels, preserving the user's
 * original channels in `savedRows` (only captured once per event session so
 * hopping from event A to event B keeps the pre-event channels intact).
 */
function enterEventRows(
  state: WorkspaceState,
  nslcs: string[]
): WorkspaceState {
  const savedRows = state.savedRows ?? state.rows
  const savedWindow = state.savedWindow ?? state.window
  const kind = activeRowKind(state.rows)
  const seen = new Set<string>()
  const deduped: WaveRow[] = []
  for (const nslc of nslcs) {
    if (!seen.has(nslc)) {
      seen.add(nslc)
      deduped.push({ nslc, kind })
    }
  }
  const rows = groupStationRows(deduped)
  const selection = rows
    .filter((row) => state.selection.includes(row.nslc))
    .map((row) => row.nslc)
  return {
    ...state,
    rows,
    savedRows,
    savedWindow,
    selection,
    anchor:
      state.anchor !== null && seen.has(state.anchor) ? state.anchor : null,
  }
}

function back(state: WorkspaceState): WorkspaceState {
  const previous = state.history.at(-1)
  if (!previous) {
    return state
  }
  const next: WorkspaceState = {
    ...state,
    window: previous,
    history: state.history.slice(0, -1),
  }
  if (previous.kind !== "live") {
    return next
  }
  return restoreSavedRows({ ...next, savedWindow: null })
}

/** Follows now again, restoring pre-event channels and pre-event span if saved. */
function goLive(state: WorkspaceState): WorkspaceState {
  const targetSpan = clampSpan(windowSpan(state.savedWindow ?? state.window))
  const hadSavedWindow = state.savedWindow !== null
  const restored = restoreSavedRows(state)
  const next: TimeWindow = { kind: "live", span_s: targetSpan }
  if (
    restored.window.kind === "live" &&
    restored.window.span_s === targetSpan
  ) {
    return restored
  }
  if (hadSavedWindow) {
    return { ...restored, window: next }
  }
  return navigate(restored, next)
}

/**
 * Moves the window by `fraction` of its span (positive is later). A live
 * window cannot move later; moving it earlier fixes it.
 */
function pan(
  state: WorkspaceState,
  fraction: number,
  now: number
): WorkspaceState {
  if (!Number.isFinite(fraction) || fraction === 0) {
    return state
  }
  if (state.window.kind === "live" && (fraction > 0 || !Number.isFinite(now))) {
    return state
  }
  const { t0, t1 } = windowEdges(state.window, now)
  const shift = fraction * (t1 - t0)
  return navigate(state, fixedAt(t0 + shift, t1 + shift, now))
}

/** Multiplies the span around the centre (2 = out, 0.5 = in). Live stays live. */
function zoom(
  state: WorkspaceState,
  factor: number,
  now: number
): WorkspaceState {
  if (!(factor > 0)) {
    return state
  }
  if (state.window.kind === "live") {
    return navigate(state, {
      kind: "live",
      span_s: clampSpan(state.window.span_s * factor),
    })
  }
  const { t0, t1 } = windowEdges(state.window, now)
  const span = clampSpan((t1 - t0) * factor)
  const mid = (t0 + t1) / 2
  return navigate(state, fixedAt(mid - span / 2, mid + span / 2, now))
}

/** Zooms to `[a, b]` in either order; shorter than `BOX_MIN_S` does nothing. */
function boxZoom(
  state: WorkspaceState,
  a: number,
  b: number,
  now: number
): WorkspaceState {
  if (!Number.isFinite(a) || !Number.isFinite(b)) {
    return state
  }
  const t0 = Math.min(a, b)
  const t1 = Math.max(a, b)
  if (t1 - t0 < BOX_MIN_S) {
    return state
  }
  const span = clampSpan(t1 - t0)
  return navigate(state, fixedAt(t0, t0 + span, now))
}

/** A fixed window of the current span with `t` at `at` (0..1) from the left. */
function goTo(
  state: WorkspaceState,
  t: number,
  now: number,
  at = 0.5
): WorkspaceState {
  if (!Number.isFinite(t)) {
    return state
  }
  const span = clampSpan(windowSpan(state.window))
  const t0 = t - at * span
  return navigate(state, fixedAt(t0, t0 + span, now))
}

function setFilter(state: WorkspaceState, filter: WaveFilter): WorkspaceState {
  if (sameFilter(state.filter, filter)) {
    return state
  }
  return {
    ...state,
    filter,
    lastFilter: filter.kind === "none" ? state.lastFilter : filter,
  }
}

/** `F`: off when on; otherwise back to the last filter that was on. */
function toggleFilter(state: WorkspaceState): WorkspaceState {
  if (state.filter.kind !== "none") {
    return { ...state, filter: NO_FILTER, lastFilter: state.filter }
  }
  const next =
    state.lastFilter.kind === "none" ? DEFAULT_LAST_FILTER : state.lastFilter
  return { ...state, filter: next, lastFilter: next }
}

function setArmed(state: WorkspaceState, armed: Phase | null): WorkspaceState {
  return withSlice(state, "armed", armed)
}

function setActivePane(state: WorkspaceState, pane: PaneId): WorkspaceState {
  return withSlice(state, "activePane", pane)
}

function setLeft(
  state: WorkspaceState,
  patch: Partial<LeftState>
): WorkspaceState {
  return withSlice(state, "left", merge(state.left, patch))
}

function setEventPanel(
  state: WorkspaceState,
  patch: {
    tab?: RightTab
    collapsed?: boolean
    open?: Partial<Record<EventSection, boolean>>
  }
): WorkspaceState {
  const open = patch.open
    ? merge(state.eventPanel.open, patch.open)
    : state.eventPanel.open
  const next = merge(state.eventPanel, {
    ...(patch.tab !== undefined ? { tab: patch.tab } : {}),
    ...(patch.collapsed !== undefined ? { collapsed: patch.collapsed } : {}),
    open,
  })
  return withSlice(state, "eventPanel", next)
}

/** Opens or closes the map's legend of one map mode or both. */
function setMapLegend(
  state: WorkspaceState,
  patch: Partial<MapLegendState>
): WorkspaceState {
  return withSlice(state, "mapLegend", merge(state.mapLegend, patch))
}

/** The left column's width, clamped to `LEFT_WIDTH`. */
function setLeftWidth(state: WorkspaceState, px: number): WorkspaceState {
  return withSlice(state, "leftWidthPx", clampSideWidth(px, LEFT_WIDTH))
}

/** The right column's width, clamped to `RIGHT_WIDTH`. */
function setRightWidth(state: WorkspaceState, px: number): WorkspaceState {
  return withSlice(state, "rightWidthPx", clampSideWidth(px, RIGHT_WIDTH))
}

function setHeli(
  state: WorkspaceState,
  patch: Partial<HeliState>
): WorkspaceState {
  return withSlice(state, "heli", merge(state.heli, patch))
}

function setCursor(
  state: WorkspaceState,
  cursor: Cursor | null
): WorkspaceState {
  const current = state.cursor
  if (
    current === cursor ||
    (current &&
      cursor &&
      current.t === cursor.t &&
      current.nslc === cursor.nslc)
  ) {
    return state
  }
  return { ...state, cursor }
}

function setSelectedPick(
  state: WorkspaceState,
  selectedPick: string | null
): WorkspaceState {
  return state.selectedPick === selectedPick
    ? state
    : { ...state, selectedPick }
}

function setLogSeen(state: WorkspaceState, count: number): WorkspaceState {
  return withSlice(state, "logSeen", count)
}

/** Marks every listed automatic event as viewed (the 事件 tab is showing it). */
function markAutoSeen(
  state: WorkspaceState,
  items: Pick<AutoEventItem, "id" | "revision">[]
): WorkspaceState {
  return withSlice(state, "autoSeen", markSeen(state.autoSeen, items))
}

/**
 * Opens `modal` in the one modal slot. One modal at a time: while one is
 * open, another does not open over it or replace it (Settings and the
 * channel details, either way round).
 */
function openModal(state: WorkspaceState, modal: Modal): WorkspaceState {
  if (state.modal !== null && modal !== null) {
    return state
  }
  return withSlice(state, "modal", modal)
}

/**
 * Closes the open modal. Response files dropped meanwhile are asked about
 * next: their dialog takes the slot.
 */
function closeModal(state: WorkspaceState): WorkspaceState {
  if (state.pendingResponses.length > 0) {
    return {
      ...state,
      modal: { kind: "response_import", paths: state.pendingResponses },
      pendingResponses: [],
    }
  }
  return withSlice(state, "modal", null)
}

/**
 * Asks how to use response files dropped on the review desk: their dialog
 * opens now, or, while another modal holds the one slot (another response
 * dialog too), once that one closes. A path asked about already is not
 * asked about twice.
 */
function askResponses(
  state: WorkspaceState,
  paths: readonly string[]
): WorkspaceState {
  const fresh = [...new Set(paths)].filter((path) => path.length > 0)
  if (state.modal === null) {
    return fresh.length > 0
      ? withSlice(state, "modal", { kind: "response_import", paths: fresh })
      : state
  }
  const asked = state.modal.kind === "response_import" ? state.modal.paths : []
  const queued = fresh.filter(
    (path) => !asked.includes(path) && !state.pendingResponses.includes(path)
  )
  return queued.length > 0
    ? withSlice(state, "pendingResponses", [
        ...state.pendingResponses,
        ...queued,
      ])
    : state
}

/**
 * True while Settings is open (also on its shortcuts tab). Settings owns
 * every file dropped on the window then: its responses panel saves them,
 * and the review desk's own drop handler does nothing.
 */
export function settingsOpen(state: Pick<WorkspaceState, "modal">): boolean {
  return state.modal?.kind === "settings" || state.modal?.kind === "shortcuts"
}

/** Flies the map camera to a point without changing which left tab is open. */
function focusMap(
  state: WorkspaceState,
  at: { lat: number; lon: number } | null
): WorkspaceState {
  if (!at || !Number.isFinite(at.lat) || !Number.isFinite(at.lon)) {
    return state
  }
  return {
    ...state,
    mapFocus: { lat: at.lat, lon: at.lon, seq: (state.mapFocus?.seq ?? 0) + 1 },
  }
}

/** Returns the map camera to the active event / latest earthquake / all stations. */
function resetMapFocus(state: WorkspaceState): WorkspaceState {
  return {
    ...state,
    mapFocus: { reset: true, seq: (state.mapFocus?.seq ?? 0) + 1 },
  }
}

/** Switches to and expands the left-column map tab, optionally flying to a point. */
function showOnMap(
  state: WorkspaceState,
  at: { lat: number; lon: number } | null = null
): WorkspaceState {
  const shown = setLeft(state, { tab: "map", collapsed: false })
  return focusMap(shown, at)
}

function openLog(state: WorkspaceState): WorkspaceState {
  return setLeft(state, { tab: "log", collapsed: false })
}

/**
 * Unfolds the event column and `section`, and asks the review inspector to
 * scroll the section into view once it is drawn. The other sections keep
 * their folds.
 */
function revealSection(
  state: WorkspaceState,
  section: EventSection
): WorkspaceState {
  const shown = setEventPanel(state, {
    collapsed: false,
    open: { [section]: true },
  })
  return {
    ...shown,
    inspectorReveal: { section, seq: (state.inspectorReveal?.seq ?? 0) + 1 },
  }
}

/** The inspector has scrolled for request `seq`: the request is done. */
function clearReveal(state: WorkspaceState, seq: number): WorkspaceState {
  return state.inspectorReveal?.seq === seq
    ? { ...state, inspectorReveal: null }
    : state
}

/**
 * The review desk's layout once the user starts an automatic pick
 * (docs/UI_REDESIGN.md, decision 7): the left panel unfolded on 地圖, the
 * inspector unfolded with 4 定位 open and scrolled into view; the other
 * sections keep their folds. The user's own action, so a decided exception
 * to "nothing reorganises itself" (docs/DESIGN.md, principle 5).
 */
function showAutoPickLayout(state: WorkspaceState): WorkspaceState {
  return revealSection(
    setLeft(state, { tab: "map", collapsed: false }),
    "locate"
  )
}

export const actions = {
  addRows,
  removeRows,
  toggleRows,
  moveRow,
  reorderRow,
  setKind,
  setAllKind,
  enterEventRows,
  enterEventWindow,
  restoreSavedRows,
  select,
  selectAll,
  clearSelection,
  selectPrev,
  selectNext,
  setWindow,
  back,
  goLive,
  pan,
  zoom,
  boxZoom,
  goTo,
  setFilter,
  toggleFilter,
  setArmed,
  setActivePane,
  setLeft,
  setEventPanel,
  setMapLegend,
  setLeftWidth,
  setRightWidth,
  setHeli,
  setCursor,
  setSelectedPick,
  setLogSeen,
  markAutoSeen,
  openModal,
  closeModal,
  askResponses,
  focusMap,
  resetMapFocus,
  showOnMap,
  openLog,
  revealSection,
  clearReveal,
  showAutoPickLayout,
}

type Actions = typeof actions

export type BoundActions = {
  [K in keyof Actions]: Actions[K] extends (
    state: WorkspaceState,
    ...args: infer A
  ) => WorkspaceState
    ? (...args: A) => void
    : never
}

/** The engine command an open or confirmed action sends. */
export function commandFor(action: ConfirmAction | OpenAction): EventCommand {
  switch (action.kind) {
    case "remove_event":
      return {
        type: "remove_event",
        id: action.id,
        keep_picks: action.keep_picks,
      }
    case "clear_workspace":
      return { type: "clear_workspace" }
    case "new_event":
      return { type: "new_event" }
    case "load_catalog_event":
      return { type: "load_catalog_event", id: action.id }
    case "open_event":
      return { type: "open_event", path: action.path }
    case "open_auto_event":
      return { type: "open_auto_event", id: action.id }
  }
}

// ------------------------------------------------------------ persistence

export type KeyValueStore = Pick<Storage, "getItem" | "setItem">

/**
 * The slices of the state that the `workspace` section keeps (docs/STATE.md
 * P18, format 4.12), with the live span. Only the main window persists them.
 */
export const LAYOUT_SLICES = [
  "rows",
  "filter",
  "lastFilter",
  "left",
  "eventPanel",
  "mapLegend",
  "leftWidthPx",
  "rightWidthPx",
  "heli",
  "autoSeen",
] as const

export type LayoutSlice = (typeof LAYOUT_SLICES)[number]

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value)
}

function isHz(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value) && value > 0
}

const ROW_KINDS: RowKind[] = [
  "wave",
  "spectrogram",
  "spectra",
  "particle_motion",
]

function readRows(value: unknown): WaveRow[] | null {
  if (!Array.isArray(value)) {
    return null
  }
  const rows: WaveRow[] = []
  const seen = new Set<string>()
  for (const item of value) {
    if (!isRecord(item)) {
      return null
    }
    const { nslc, kind } = item
    if (
      typeof nslc !== "string" ||
      toNslc(nslc) === null ||
      !ROW_KINDS.includes(kind as RowKind)
    ) {
      return null
    }
    if (!seen.has(nslc)) {
      seen.add(nslc)
      rows.push({ nslc, kind: kind as RowKind })
    }
  }
  return rows
}

function filterExtras(value: Record<string, unknown>): {
  order?: number
  zero_phase?: boolean
} {
  const extras: { order?: number; zero_phase?: boolean } = {}
  if (
    typeof value.order === "number" &&
    Number.isInteger(value.order) &&
    value.order >= 1 &&
    value.order <= 12 &&
    value.order !== 4
  ) {
    extras.order = value.order
  }
  if (value.zero_phase === true) {
    extras.zero_phase = true
  }
  return extras
}

export function readFilter(value: unknown): WaveFilter | null {
  if (!isRecord(value)) {
    return null
  }
  switch (value.kind) {
    case "none":
      return NO_FILTER
    case "highpass":
      return isHz(value.low_hz)
        ? { kind: "highpass", low_hz: value.low_hz, ...filterExtras(value) }
        : null
    case "lowpass":
      return isHz(value.high_hz)
        ? { kind: "lowpass", high_hz: value.high_hz, ...filterExtras(value) }
        : null
    case "bandpass":
      return isHz(value.low_hz) &&
        isHz(value.high_hz) &&
        value.low_hz < value.high_hz
        ? {
            kind: "bandpass",
            low_hz: value.low_hz,
            high_hz: value.high_hz,
            ...filterExtras(value),
          }
        : null
    default:
      return null
  }
}

function readBool(value: unknown, fallback: boolean): boolean {
  return typeof value === "boolean" ? value : fallback
}

function readOneOf<T extends string>(
  value: unknown,
  choices: readonly T[],
  fallback: T
): T {
  return choices.includes(value as T) ? (value as T) : fallback
}

function readLeft(value: unknown, fallback: LeftState): LeftState {
  if (!isRecord(value)) {
    return fallback
  }
  return {
    tab: readOneOf(
      value.tab,
      ["map", "channels", "log"] as const,
      fallback.tab
    ),
    collapsed: readBool(value.collapsed, fallback.collapsed),
  }
}

function readMapLegend(
  value: unknown,
  fallback: MapLegendState
): MapLegendState {
  if (!isRecord(value)) {
    return fallback
  }
  return {
    locate: readBool(value.locate, fallback.locate),
    intensity: readBool(value.intensity, fallback.intensity),
  }
}

function readEventPanel(
  value: unknown,
  fallback: EventPanelState
): EventPanelState {
  if (!isRecord(value)) {
    return fallback
  }
  const open = isRecord(value.open) ? value.open : {}
  return {
    tab: readOneOf(value.tab, ["locate", "event"] as const, fallback.tab),
    collapsed: readBool(value.collapsed, fallback.collapsed),
    open: {
      summary: readBool(open.summary, fallback.open.summary),
      events: readBool(open.events, fallback.open.events),
      picks: readBool(open.picks, fallback.open.picks),
      locate: readBool(open.locate, fallback.open.locate),
      magnitude: readBool(open.magnitude, fallback.open.magnitude),
    },
  }
}

/** A stored width: a whole number of pixels within `limits`, else the default. */
function readSideWidth(value: unknown, limits: SideWidthLimits): number {
  return typeof value === "number" &&
    Number.isInteger(value) &&
    value >= limits.minPx &&
    value <= limits.maxPx
    ? value
    : limits.defaultPx
}

function readHeli(value: unknown, fallback: HeliState): HeliState {
  if (!isRecord(value)) {
    return fallback
  }
  const nslc =
    typeof value.nslc === "string" && toNslc(value.nslc) !== null
      ? value.nslc
      : null
  return {
    nslc,
    follow: readBool(value.follow, fallback.follow),
    line_s: LINE_SECONDS.includes(value.line_s as number)
      ? (value.line_s as number)
      : fallback.line_s,
    span_h: SPAN_HOURS.includes(value.span_h as number)
      ? (value.span_h as number)
      : fallback.span_h,
    end: null,
    filter: readFilter(value.filter) ?? fallback.filter,
    kind: readOneOf(value.kind, ROW_KINDS, fallback.kind),
  }
}

/** The layout of a new main window: `defaultWorkspace()`'s. */
export function defaultLayout(): WorkspaceLayout {
  return layoutOf(defaultWorkspace(), DEFAULT_LIVE_SPAN_S)
}

/**
 * A layout in the page's camelCase (a `workspace` section through
 * `fromSection`), each field read with its own checks and falling back to
 * its default on its own, so one broken value does not reset the rest.
 * Unknown fields are ignored.
 */
export function readLayout(raw: unknown): WorkspaceLayout {
  const base = defaultLayout()
  if (!isRecord(raw)) {
    return base
  }
  const lastFilter = readFilter(raw.lastFilter)
  const heli = readHeli(raw.heli, { ...base.heli, end: null })
  return {
    rows: groupStationRows(readRows(raw.rows) ?? base.rows),
    liveSpan:
      typeof raw.liveSpan === "number" && Number.isFinite(raw.liveSpan)
        ? clampSpan(raw.liveSpan)
        : base.liveSpan,
    filter: readFilter(raw.filter) ?? base.filter,
    lastFilter:
      lastFilter && lastFilter.kind !== "none" ? lastFilter : base.lastFilter,
    left: readLeft(raw.left, base.left),
    eventPanel: readEventPanel(raw.eventPanel, base.eventPanel),
    mapLegend: readMapLegend(raw.mapLegend, base.mapLegend),
    leftWidthPx: readSideWidth(raw.leftWidthPx, LEFT_WIDTH),
    rightWidthPx: readSideWidth(raw.rightWidthPx, RIGHT_WIDTH),
    heli: {
      nslc: heli.nslc,
      follow: heli.follow,
      line_s: heli.line_s,
      span_h: heli.span_h,
      filter: heli.filter,
      kind: heli.kind,
    },
    autoSeen: readSeen(raw.autoSeen),
  }
}

/** What `state` persists, with `liveSpan` the last live window's span. */
export function layoutOf(
  state: WorkspaceState,
  liveSpan: number
): WorkspaceLayout {
  return {
    // Persist the user's pre-event channels when temporarily inspecting an event.
    rows: state.savedRows ?? state.rows,
    liveSpan,
    filter: state.filter,
    lastFilter: state.lastFilter,
    left: state.left,
    eventPanel: state.eventPanel,
    mapLegend: state.mapLegend,
    leftWidthPx: state.leftWidthPx,
    rightWidthPx: state.rightWidthPx,
    heli: {
      nslc: state.heli.nslc,
      follow: state.heli.follow,
      line_s: state.heli.line_s,
      span_h: state.heli.span_h,
      filter: state.heli.filter,
      kind: state.heli.kind,
    },
    autoSeen: state.autoSeen,
  }
}

/**
 * `state` with the `slices` of `layout` (all by default). A selection of
 * rows that are gone is dropped.
 */
export function withLayout(
  state: WorkspaceState,
  layout: WorkspaceLayout,
  slices: readonly LayoutSlice[] = LAYOUT_SLICES
): WorkspaceState {
  const next: WorkspaceState = { ...state }
  for (const slice of slices) {
    switch (slice) {
      case "rows":
        next.rows = layout.rows
        break
      case "filter":
        next.filter = layout.filter
        break
      case "lastFilter":
        next.lastFilter = layout.lastFilter
        break
      case "left":
        next.left = layout.left
        break
      case "eventPanel":
        next.eventPanel = layout.eventPanel
        break
      case "mapLegend":
        next.mapLegend = layout.mapLegend
        break
      case "leftWidthPx":
        next.leftWidthPx = layout.leftWidthPx
        break
      case "rightWidthPx":
        next.rightWidthPx = layout.rightWidthPx
        break
      case "heli":
        next.heli = { ...layout.heli, end: null }
        break
      case "autoSeen":
        next.autoSeen = layout.autoSeen
        break
    }
  }
  if (next.rows !== state.rows) {
    const shown = new Set(next.rows.map((row) => row.nslc))
    next.selection = state.selection.filter((nslc) => shown.has(nslc))
    next.anchor =
      state.anchor !== null && shown.has(state.anchor) ? state.anchor : null
  }
  return next
}

// ------------------------------------------------------------------ store

/**
 * The page store. `subscribe` and `getState` fit `useSyncExternalStore`.
 * It keeps no storage: the main window persists its layout through the
 * engine's store (`state/layout.ts`).
 */
export class WorkspaceStore {
  readonly actions: BoundActions
  private state: WorkspaceState
  private readonly listeners = new Set<() => void>()

  constructor(initial: WorkspaceState) {
    this.state = initial
    const bound: Record<string, (...args: never[]) => void> = {}
    for (const [name, action] of Object.entries(actions)) {
      const run = action as (
        state: WorkspaceState,
        ...args: unknown[]
      ) => WorkspaceState
      bound[name] = (...args: unknown[]) => {
        this.update((state) => run(state, ...args))
      }
    }
    this.actions = bound as unknown as BoundActions
  }

  getState = (): WorkspaceState => this.state

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener)
    return () => {
      this.listeners.delete(listener)
    }
  }

  update(change: (state: WorkspaceState) => WorkspaceState): void {
    const previous = this.state
    const next = change(previous)
    if (next === previous) {
      return
    }
    this.state = next
    for (const listener of this.listeners) {
      listener()
    }
  }
}
