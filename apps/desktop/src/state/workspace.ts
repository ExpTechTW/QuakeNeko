import {
  taiwanBhzRows,
  type AutoEventItem,
  type EventCommand,
  type Nslc,
  type RowKind,
  type TimeWindow,
  type WaveFilter,
} from "@/engine/client.ts"
import { markSeen, readSeen, type AutoSeen } from "@/monitor/unread.ts"
import {
  DEFAULT_SPECTRO_DB,
  DEFAULT_SPECTRO_WINDOW_S,
  normalizeSpectroDb,
  normalizeSpectroWindowS,
  SPECTRO_PALETTES,
  type SpectroDbRange,
  type SpectroPalette,
} from "@/wave/spectro.ts"

/**
 * All page state that is not engine output, in one store (docs/DESIGN.md,
 * "Frontend state"). Actions are pure `(state, ...args) => state` functions
 * that return the same object when nothing changes, so subscribers only
 * re-render on real changes.
 */

export type PaneId = "wave" | "top"
export type Phase = "P" | "S"
export type SelectMode = "only" | "toggle" | "range"
export type TopTab = "helicorder" | "map"
export type LeftTab = "map" | "channels" | "log"
export type RightTab = "locate" | "event"
export type MapBase = "standard" | "terrain" | "streets"
export type EventSection = "events" | "picks" | "locate" | "magnitude"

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
  | "display"
  | "monitor"
  | "time"
  | "shortcuts"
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

export interface TopState {
  tab: TopTab
  collapsed: boolean
  /** Share of the centre column the top pane takes. */
  fraction: number
}

export interface LeftState {
  tab: LeftTab
  collapsed: boolean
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

export interface MapState {
  base: MapBase
  showCatalog: boolean
  showLabels: boolean
  /** Draw gdms-eq P (solid) / S (dashed) arrival location circles on the map. */
  showCircles: boolean
}

/** Which picks the wave rows draw (docs/DESIGN.md, "Workspace"). */
export type PickDisplay = "current" | "all"

export interface Prefs {
  method: string
  model: string
  stationTerms: boolean
  pickDisplay: PickDisplay
  spectroPalette: SpectroPalette
  spectroDb: SpectroDbRange
  /** Per-channel (`NET.STA.LOC.CHA`) spectrogram dB overrides, persisted across restarts. */
  channelSpectroDb: Record<string, SpectroDbRange>
  /** Global spectrogram STFT window length in seconds (default 2 s). */
  spectroWindowS: number
  /** Per-channel (`NET.STA.LOC.CHA`) spectrogram window length overrides (seconds). */
  channelSpectroWindowS: Record<string, number>
  /** Fixed channel row height in CSS px (`null` = auto-fit to viewport). */
  rowHeightPx: number | null
  /** Default live waveform window span (seconds) used on startup. */
  startupSpanS: number
  /** Closing the main window hides it into the system tray instead of exiting. */
  runInBackground: boolean
  /** Use GPU hardware acceleration for WebView, WebGL2 waveforms, and MapLibre. Default true. */
  hardwareAcceleration: boolean
}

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
  top: TopState
  left: LeftState
  eventPanel: EventPanelState
  heli: HeliState
  map: MapState
  prefs: Prefs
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
  /** A one-shot "fly here" or "return to default/latest" request for the map; `seq` makes repeats distinct. */
  mapFocus:
    | { lat: number; lon: number; seq: number }
    | { reset: true; seq: number }
    | null
}

export const STORAGE_KEY = "qn.workspace.v2"
export const HISTORY_MAX = 50
export const MIN_SPAN_S = 0.5
export const MAX_SPAN_S = 2 * 86400
export const BOX_MIN_S = 0.5
// Default live startup window: 10 minutes.
export const DEFAULT_LIVE_SPAN_S = 600
export const STARTUP_SPAN_PRESETS = [
  60, 180, 300, 600, 900, 1800, 3600, 7200,
] as const
export const TOP_MIN_FRACTION = 0.15
export const TOP_MAX_FRACTION = 0.85
export const LINE_SECONDS = [300, 600, 900, 1800, 3600]
export const SPAN_HOURS = [2, 6, 12, 24, 48]

export const NO_FILTER: WaveFilter = { kind: "none" }
export const DEFAULT_LAST_FILTER: WaveFilter = {
  kind: "bandpass",
  low_hz: 1,
  high_hz: 10,
}

/** `NET.STA.LOC.CHA`; an empty location gives two dots in a row. */
export function nslcKey(nslc: Nslc): string {
  return `${nslc.net}.${nslc.sta}.${nslc.loc}.${nslc.cha}`
}

/** Inverse of `nslcKey`. A `--` location reads as empty. */
export function toNslc(key: string): Nslc | null {
  const parts = key.split(".")
  if (parts.length !== 4) {
    return null
  }
  const [net = "", sta = "", loc = "", cha = ""] = parts
  if (sta === "" || cha === "") {
    return null
  }
  return { net, sta, loc: loc === "--" ? "" : loc, cha }
}

/** `NET.STA` of an NSLC key. */
export function stationOf(key: string): string {
  const parts = key.split(".")
  return `${parts[0] ?? ""}.${parts[1] ?? ""}`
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
    top: { tab: "helicorder", collapsed: false, fraction: 0.4 },
    left: { tab: "map", collapsed: false },
    eventPanel: {
      tab: "locate",
      collapsed: false,
      open: { events: true, picks: true, locate: true, magnitude: true },
    },
    heli: {
      nslc: null,
      follow: true,
      line_s: 900,
      span_h: 12,
      end: null,
      filter: NO_FILTER,
      kind: "wave",
    },
    map: {
      base: "standard",
      showCatalog: true,
      showLabels: true,
      showCircles: true,
    },
    prefs: {
      method: "phasenet",
      model: "taiwan_h14_1d",
      stationTerms: true,
      pickDisplay: "all",
      spectroPalette: "inferno",
      spectroDb: { ...DEFAULT_SPECTRO_DB },
      channelSpectroDb: {},
      spectroWindowS: DEFAULT_SPECTRO_WINDOW_S,
      channelSpectroWindowS: {},
      rowHeightPx: null,
      startupSpanS: DEFAULT_LIVE_SPAN_S,
      runInBackground: true,
      hardwareAcceleration: true,
    },
    cursor: null,
    selectedPick: null,
    logSeen: 0,
    autoSeen: {},
    modal: null,
    mapFocus: null,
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
    rows: state.rows.map((row) =>
      row.kind === kind ? row : { ...row, kind }
    ),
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
function enterEventRows(state: WorkspaceState, nslcs: string[]): WorkspaceState {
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

function setTop(
  state: WorkspaceState,
  patch: Partial<TopState>
): WorkspaceState {
  const fixedPatch =
    patch.fraction === undefined
      ? patch
      : {
          ...patch,
          fraction: Math.min(
            TOP_MAX_FRACTION,
            Math.max(TOP_MIN_FRACTION, patch.fraction)
          ),
        }
  return withSlice(state, "top", merge(state.top, fixedPatch))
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

function setHeli(
  state: WorkspaceState,
  patch: Partial<HeliState>
): WorkspaceState {
  return withSlice(state, "heli", merge(state.heli, patch))
}

function setMap(
  state: WorkspaceState,
  patch: Partial<MapState>
): WorkspaceState {
  return withSlice(state, "map", merge(state.map, patch))
}

function setPrefs(
  state: WorkspaceState,
  patch: Partial<Prefs>
): WorkspaceState {
  let nextPatch = patch
  if (patch.rowHeightPx !== undefined) {
    const normalized =
      patch.rowHeightPx === null
        ? null
        : Number.isFinite(patch.rowHeightPx)
          ? Math.round(Math.min(360, Math.max(48, patch.rowHeightPx)))
          : state.prefs.rowHeightPx
    nextPatch = { ...nextPatch, rowHeightPx: normalized }
  }
  if (patch.startupSpanS !== undefined) {
    const clamped = Number.isFinite(patch.startupSpanS)
      ? clampSpan(patch.startupSpanS)
      : state.prefs.startupSpanS
    nextPatch = { ...nextPatch, startupSpanS: clamped }
  }
  if (nextPatch.spectroDb) {
    const nextDb = normalizeSpectroDb(
      nextPatch.spectroDb,
      state.prefs.spectroDb
    )
    const cur = state.prefs.spectroDb
    nextPatch = {
      ...nextPatch,
      spectroDb:
        nextDb.mode === cur.mode &&
        nextDb.min === cur.min &&
        nextDb.max === cur.max
          ? cur
          : nextDb,
    }
  }
  if (nextPatch.spectroWindowS !== undefined) {
    nextPatch = {
      ...nextPatch,
      spectroWindowS: normalizeSpectroWindowS(
        nextPatch.spectroWindowS,
        state.prefs.spectroWindowS
      ),
    }
  }
  return withSlice(state, "prefs", merge(state.prefs, nextPatch))
}

function setChannelSpectroDb(
  state: WorkspaceState,
  nslc: string,
  range: SpectroDbRange | null
): WorkspaceState {
  if (!nslc) {
    return state
  }
  const currentMap = state.prefs.channelSpectroDb
  if (range === null) {
    if (!(nslc in currentMap)) {
      return state
    }
    const nextMap = { ...currentMap }
    delete nextMap[nslc]
    return withSlice(state, "prefs", {
      ...state.prefs,
      channelSpectroDb: nextMap,
    })
  }
  const cur = currentMap[nslc]
  const nextDb = normalizeSpectroDb(range, cur ?? state.prefs.spectroDb)
  if (
    cur &&
    cur.mode === nextDb.mode &&
    cur.min === nextDb.min &&
    cur.max === nextDb.max
  ) {
    return state
  }
  return withSlice(state, "prefs", {
    ...state.prefs,
    channelSpectroDb: {
      ...currentMap,
      [nslc]: nextDb,
    },
  })
}

function clearChannelSpectroDb(state: WorkspaceState): WorkspaceState {
  if (Object.keys(state.prefs.channelSpectroDb).length === 0) {
    return state
  }
  return withSlice(state, "prefs", {
    ...state.prefs,
    channelSpectroDb: {},
  })
}

function setChannelSpectroWindow(
  state: WorkspaceState,
  nslc: string,
  seconds: number | null
): WorkspaceState {
  if (!nslc) {
    return state
  }
  const currentMap = state.prefs.channelSpectroWindowS
  if (seconds === null) {
    if (!(nslc in currentMap)) {
      return state
    }
    const nextMap = { ...currentMap }
    delete nextMap[nslc]
    return withSlice(state, "prefs", {
      ...state.prefs,
      channelSpectroWindowS: nextMap,
    })
  }
  const nextVal = normalizeSpectroWindowS(
    seconds,
    currentMap[nslc] ?? state.prefs.spectroWindowS
  )
  if (currentMap[nslc] === nextVal) {
    return state
  }
  return withSlice(state, "prefs", {
    ...state.prefs,
    channelSpectroWindowS: {
      ...currentMap,
      [nslc]: nextVal,
    },
  })
}

function clearChannelSpectroWindow(state: WorkspaceState): WorkspaceState {
  if (Object.keys(state.prefs.channelSpectroWindowS).length === 0) {
    return state
  }
  return withSlice(state, "prefs", {
    ...state.prefs,
    channelSpectroWindowS: {},
  })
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

function openModal(state: WorkspaceState, modal: Modal): WorkspaceState {
  return withSlice(state, "modal", modal)
}

function closeModal(state: WorkspaceState): WorkspaceState {
  return withSlice(state, "modal", null)
}

/** Shows a channel in the helicorder: switches and expands the top pane. */
function showInHelicorder(state: WorkspaceState, nslc: string): WorkspaceState {
  return setTop(setHeli(state, { nslc, follow: false }), {
    tab: "helicorder",
    collapsed: false,
  })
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
  setTop,
  setLeft,
  setEventPanel,
  setHeli,
  setMap,
  setPrefs,
  setChannelSpectroDb,
  clearChannelSpectroDb,
  setChannelSpectroWindow,
  clearChannelSpectroWindow,
  setCursor,
  setSelectedPick,
  setLogSeen,
  markAutoSeen,
  openModal,
  closeModal,
  showInHelicorder,
  focusMap,
  resetMapFocus,
  showOnMap,
  openLog,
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

interface Persisted {
  rows: WaveRow[]
  liveSpan: number
  filter: WaveFilter
  lastFilter: WaveFilter
  top: TopState
  left: LeftState
  eventPanel: EventPanelState
  heli: Omit<HeliState, "end">
  map: MapState
  prefs: Prefs
  autoSeen: AutoSeen
}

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

function readTop(value: unknown, fallback: TopState): TopState {
  if (!isRecord(value)) {
    return fallback
  }
  const fraction =
    typeof value.fraction === "number" && Number.isFinite(value.fraction)
      ? Math.min(TOP_MAX_FRACTION, Math.max(TOP_MIN_FRACTION, value.fraction))
      : fallback.fraction
  return {
    tab: readOneOf(value.tab, ["helicorder", "map"] as const, fallback.tab),
    collapsed: readBool(value.collapsed, fallback.collapsed),
    fraction,
  }
}

function readLeft(value: unknown, fallback: LeftState): LeftState {
  if (!isRecord(value)) {
    return fallback
  }
  return {
    tab: readOneOf(value.tab, ["map", "channels", "log"] as const, fallback.tab),
    collapsed: readBool(value.collapsed, fallback.collapsed),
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
      events: readBool(open.events, fallback.open.events),
      picks: readBool(open.picks, fallback.open.picks),
      locate: readBool(open.locate, fallback.open.locate),
      magnitude: readBool(open.magnitude, fallback.open.magnitude),
    },
  }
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

function readMap(value: unknown, fallback: MapState): MapState {
  if (!isRecord(value)) {
    return fallback
  }
  return {
    base: readOneOf(
      value.base,
      ["standard", "terrain", "streets"] as const,
      fallback.base
    ),
    showCatalog: readBool(value.showCatalog, fallback.showCatalog),
    showLabels: readBool(value.showLabels, fallback.showLabels),
    showCircles: readBool(value.showCircles, fallback.showCircles),
  }
}

function readChannelSpectroDb(
  value: unknown,
  fallback: SpectroDbRange
): Record<string, SpectroDbRange> {
  if (!isRecord(value)) {
    return {}
  }
  const out: Record<string, SpectroDbRange> = {}
  for (const [key, entry] of Object.entries(value)) {
    if (key.length > 0 && isRecord(entry)) {
      out[key] = normalizeSpectroDb(entry as Partial<SpectroDbRange>, fallback)
    }
  }
  return out
}

function readChannelSpectroWindowS(value: unknown): Record<string, number> {
  if (!isRecord(value)) {
    return {}
  }
  const out: Record<string, number> = {}
  for (const [key, entry] of Object.entries(value)) {
    if (
      key.length > 0 &&
      typeof entry === "number" &&
      Number.isFinite(entry) &&
      entry > 0
    ) {
      out[key] = normalizeSpectroWindowS(entry)
    }
  }
  return out
}

function readPrefs(value: unknown, fallback: Prefs): Prefs {
  if (!isRecord(value)) {
    return fallback
  }
  const spectroDb = normalizeSpectroDb(
    isRecord(value.spectroDb)
      ? (value.spectroDb as Partial<SpectroDbRange>)
      : undefined,
    fallback.spectroDb
  )
  return {
    method:
      typeof value.method === "string" && value.method !== ""
        ? value.method
        : fallback.method,
    model:
      typeof value.model === "string" && value.model !== ""
        ? value.model
        : fallback.model,
    stationTerms: readBool(value.stationTerms, fallback.stationTerms),
    pickDisplay:
      value.pickDisplay === "current" || value.pickDisplay === "all"
        ? value.pickDisplay
        : fallback.pickDisplay,
    spectroPalette: readOneOf(
      value.spectroPalette,
      SPECTRO_PALETTES,
      fallback.spectroPalette
    ),
    spectroDb,
    channelSpectroDb: readChannelSpectroDb(value.channelSpectroDb, spectroDb),
    spectroWindowS: normalizeSpectroWindowS(
      value.spectroWindowS,
      fallback.spectroWindowS
    ),
    channelSpectroWindowS: readChannelSpectroWindowS(
      value.channelSpectroWindowS
    ),
    rowHeightPx:
      value.rowHeightPx === null
        ? null
        : typeof value.rowHeightPx === "number" &&
            Number.isFinite(value.rowHeightPx)
          ? Math.round(Math.min(360, Math.max(48, value.rowHeightPx)))
          : fallback.rowHeightPx,
    startupSpanS:
      typeof value.startupSpanS === "number" &&
      Number.isFinite(value.startupSpanS)
        ? clampSpan(value.startupSpanS)
        : fallback.startupSpanS,
    runInBackground: readBool(value.runInBackground, fallback.runInBackground),
    hardwareAcceleration: readBool(
      value.hardwareAcceleration,
      fallback.hardwareAcceleration
    ),
  }
}

/**
 * The persisted workspace, or defaults. Each field falls back on its own, so
 * one broken value does not reset the rest.
 */
export function loadWorkspace(storage: KeyValueStore | null): WorkspaceState {
  const base = defaultWorkspace()
  let raw: unknown = null
  try {
    const text = storage?.getItem(STORAGE_KEY) ?? null
    raw = text === null ? null : (JSON.parse(text) as unknown)
  } catch {
    raw = null
  }
  if (!isRecord(raw)) {
    return base
  }
  const prefs = readPrefs(raw.prefs, base.prefs)
  const filter = readFilter(raw.filter) ?? base.filter
  const lastFilter = readFilter(raw.lastFilter)
  return {
    ...base,
    rows: groupStationRows(readRows(raw.rows) ?? base.rows),
    window: { kind: "live", span_s: prefs.startupSpanS },
    filter,
    lastFilter:
      lastFilter && lastFilter.kind !== "none" ? lastFilter : base.lastFilter,
    top: readTop(raw.top, base.top),
    left: readLeft(raw.left, base.left),
    eventPanel: readEventPanel(raw.eventPanel, base.eventPanel),
    heli: readHeli(raw.heli, base.heli),
    map: readMap(raw.map, base.map),
    prefs,
    autoSeen: readSeen(raw.autoSeen),
  }
}

function persistedOf(state: WorkspaceState, liveSpan: number): Persisted {
  const heli = {
    nslc: state.heli.nslc,
    follow: state.heli.follow,
    line_s: state.heli.line_s,
    span_h: state.heli.span_h,
    filter: state.heli.filter,
    kind: state.heli.kind,
  }
  return {
    // Persist the user's pre-event channels when temporarily inspecting an event.
    rows: state.savedRows ?? state.rows,
    liveSpan,
    filter: state.filter,
    lastFilter: state.lastFilter,
    top: state.top,
    left: state.left,
    eventPanel: state.eventPanel,
    heli,
    map: state.map,
    prefs: state.prefs,
    autoSeen: state.autoSeen,
  }
}

const PERSISTED_SLICES = [
  "rows",
  "filter",
  "lastFilter",
  "top",
  "left",
  "eventPanel",
  "heli",
  "map",
  "prefs",
  "autoSeen",
] as const

// ------------------------------------------------------------------ store

/** The page store. `subscribe` and `getState` fit `useSyncExternalStore`. */
export class WorkspaceStore {
  readonly actions: BoundActions
  private state: WorkspaceState
  private readonly listeners = new Set<() => void>()
  private readonly storage: KeyValueStore | null
  private liveSpan: number

  constructor(initial: WorkspaceState, storage: KeyValueStore | null = null) {
    this.state = initial
    this.storage = storage
    this.liveSpan =
      initial.window.kind === "live"
        ? initial.window.span_s
        : DEFAULT_LIVE_SPAN_S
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
    this.persist(previous, next)
    for (const listener of this.listeners) {
      listener()
    }
  }

  private persist(previous: WorkspaceState, next: WorkspaceState): void {
    if (!this.storage) {
      return
    }
    let changed = PERSISTED_SLICES.some((key) => previous[key] !== next[key])
    if (next.window.kind === "live" && next.window.span_s !== this.liveSpan) {
      this.liveSpan = next.window.span_s
      changed = true
    }
    if (!changed) {
      return
    }
    try {
      this.storage.setItem(
        STORAGE_KEY,
        JSON.stringify(persistedOf(next, this.liveSpan))
      )
    } catch {
      // Blocked or full storage keeps the state for this session only.
    }
  }
}
