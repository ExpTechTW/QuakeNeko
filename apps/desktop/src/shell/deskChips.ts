import type {
  EventView,
  HeadlineMagnitude,
  HistoryView,
  MessageView,
  MseedLoadedView,
} from "@/engine/client.ts"
import { preferredMagnitude } from "@/event/format.ts"
import { magnitudeWarnings, NO_WARNINGS } from "@/event/panel.ts"
import { fill } from "@/i18n/index.ts"
import { magnitudeLabel, windowText } from "@/monitor/format.ts"
import type { DeskScope } from "@/state/review.ts"
import { historyProgressDisplay } from "./job.ts"

/**
 * The text of the review desk's two top-bar chips (docs/UI_REDESIGN.md
 * 3.2): the role chip `審閱 #1 ML 3.4 ● 未儲存` and the data scope chip
 * `自動事件 qn-a · 8 站 · 03:42:50–03:45:50`. Every part comes from the
 * engine or the window; a part that does not exist is left out.
 */

type Translate = (key: string) => string

const SEP = " · "

/** `manual-3` → 3: the review desk's number; null for any other label. */
export function windowNumber(label: string | null): number | null {
  const match = label === null ? null : /^manual-(\d+)$/.exec(label)
  if (!match) {
    return null
  }
  const n = Number(match[1])
  return Number.isSafeInteger(n) && n > 0 ? n : null
}

/**
 * The current event's magnitude: its row's (the engine's headline), else
 * the magnitude the engine marks as the headline; null without one.
 * `lower_bound`: the method saturates, the true magnitude may be larger.
 * `warnings`: why it may be inaccurate (the engine's own list, or one
 * shared empty list, so a selector of it returns the same value).
 */
export function currentMagnitude(
  event:
    | (Pick<EventView, "events" | "current_id" | "magnitudes"> &
        Partial<Pick<EventView, "origin">>)
    | null
): Required<HeadlineMagnitude> | null {
  if (event === null) {
    return null
  }
  const row = event.events.find((item) => item.id === event.current_id)
  if (row?.magnitude && Number.isFinite(row.magnitude.value)) {
    return {
      value: row.magnitude.value,
      type: row.magnitude.type,
      lower_bound: row.magnitude.lower_bound === true,
      warnings: magnitudeWarnings(row.magnitude),
    }
  }
  const preferred = preferredMagnitude(event.magnitudes)
  return preferred
    ? {
        value: preferred.value,
        type: preferred.mag_type,
        lower_bound: preferred.lower_bound === true,
        warnings: magnitudeWarnings(preferred),
      }
    : null
}

/** The desk has edits not saved: the current event or any other one. */
export function deskDirty(
  event: Pick<EventView, "dirty" | "events"> | null
): boolean {
  return (
    event !== null && (event.dirty || event.events.some((item) => item.dirty))
  )
}

export interface RoleChipView {
  /** `審閱 #1`, or `審閱` when the window's number is unknown. */
  role: string
  /** `ML 3.4` (`Mw ≥6.6` for a lower bound), or null without a magnitude. */
  magnitude: string | null
  /** The magnitude shown is a lower bound: the method saturates. */
  lowerBound: boolean
  /** Why the magnitude shown may be inaccurate; empty when none. */
  warnings: MessageView[]
  /**
   * The magnitude is the catalogue reference's (a catalogue hand-off), not
   * one of the desk's events.
   */
  fromReference: boolean
  /** `未儲存` while the desk has unsaved edits, else null. */
  unsaved: string | null
  /** The whole chip: `審閱 #1 ML 3.4 ● 未儲存`. */
  text: string
}

/** A magnitude worth showing: a finite value. */
function shown(
  magnitude: { value: number | null; type: string | null } | null | undefined
): magnitude is { value: number; type: string | null } {
  return (
    magnitude !== null &&
    magnitude !== undefined &&
    typeof magnitude.value === "number" &&
    Number.isFinite(magnitude.value)
  )
}

/**
 * The review desk's role chip. The magnitude is the current event's, else
 * the catalogue reference's (`reference`: the earthquake a catalogue
 * hand-off named, `DeskReference` in src/state/review.ts), never mixed.
 */
export function roleChipView(
  input: {
    number: number | null
    magnitude: HeadlineMagnitude | null
    /** The catalogue reference's magnitude, when the desk keeps one. */
    reference?: { value: number | null; type: string | null } | null
    dirty: boolean
  },
  t: Translate
): RoleChipView {
  const word = t("review.shell.role")
  const role = input.number === null ? word : `${word} #${input.number}`
  const own = shown(input.magnitude) ? input.magnitude : null
  const reference =
    own === null && shown(input.reference) ? input.reference : null
  const pick = own ?? reference
  // The catalogue's magnitude carries no bound or warning: only the desk's
  // own can.
  const lowerBound = own?.lower_bound === true
  const warnings = own ? magnitudeWarnings(own) : NO_WARNINGS
  const magnitude = pick
    ? magnitudeLabel(pick.value, pick.type, lowerBound)
    : null
  const unsaved = input.dirty ? t("eventpanel.unsaved") : null
  const text = [role, magnitude, unsaved === null ? null : `● ${unsaved}`]
    .filter((part) => part !== null)
    .join(" ")
  return {
    role,
    magnitude,
    lowerBound,
    warnings,
    fromReference: reference !== null,
    unsaved,
    text,
  }
}

/**
 * Where the desk's data stands: nothing loaded, a fetch asked for and not
 * reported yet, reported loading, landed, failed; or files loaded.
 */
export type ScopeState = "none" | "requested" | "loading" | "ready" | "error"

export interface ScopeChipView {
  kind: DeskScope["kind"] | "none"
  state: ScopeState
  /** What was loaded: `自動事件 qn-a · 8 站 · 03:42:50–03:45:50`. */
  label: string
  /** The fetch's state: `撈取中 42%`, `撈取中…`, `撈取失敗`; else null. */
  status: string | null
  /** The fetch's progress, 0–1, while the engine reports a total; else null. */
  fraction: number | null
  /** The whole chip: the label, then the status. */
  text: string
}

export interface ScopeChipInput {
  /** What the desk asked for last (`DeskState.scope`). */
  scope: DeskScope | null
  /** The engine's history fetch. */
  history: Pick<
    HistoryView,
    "state" | "t0" | "t1" | "channels" | "progress"
  > | null
  /** The engine's loaded files. */
  mseed: Pick<MseedLoadedView, "files" | "channels" | "t0" | "t1"> | null
  /** The display zone. */
  offsetSeconds: number
}

/** `NET.STA` codes in `channels`, once each. */
function stationCount(channels: readonly { net: string; sta: string }[]) {
  return new Set(channels.map((ch) => `${ch.net}.${ch.sta}`)).size
}

function range(t0: number, t1: number, offsetSeconds: number): string | null {
  return Number.isFinite(t0) && Number.isFinite(t1) && t1 > t0
    ? windowText(t0, t1, offsetSeconds)
    : null
}

function join(parts: (string | null)[]): string {
  return parts.filter((part) => part !== null && part !== "").join(SEP)
}

function stationsText(n: number | null, t: Translate): string | null {
  return n !== null && n > 0
    ? fill(t("channels.station_count"), { n: String(n) })
    : null
}

/** The event a hand-off loaded: `自動事件 qn-a`, `目錄地震 …`, `已存事件 …`. */
function eventName(
  scope: Extract<DeskScope, { id: string }>,
  t: Translate
): string {
  return fill(t(`review.shell.scope_${scope.kind}`), { id: scope.id })
}

/**
 * The review desk's data scope chip. The scope the desk asked for names
 * the data (an event, a query or files); the engine's history fetch over
 * that window gives its state, and its real progress while loading: before
 * the engine reports the fetch, no progress shows. A fetch over another
 * window (one the desk did not ask for here) shows as a history query.
 * Once landed, the station count is the stations that loaded.
 */
export function scopeChipView(
  input: ScopeChipInput,
  t: Translate
): ScopeChipView {
  const { scope, history, mseed, offsetSeconds } = input
  const fetch =
    history !== null &&
    history.state !== "idle" &&
    history.t0 !== null &&
    history.t1 !== null
      ? {
          state: history.state,
          t0: history.t0,
          t1: history.t1,
          channels: history.channels,
          progress: history.progress,
        }
      : null
  const finish = (
    kind: ScopeChipView["kind"],
    state: ScopeState,
    label: string
  ): ScopeChipView => {
    let status: string | null = null
    let fraction: number | null = null
    if (state === "loading") {
      const info = historyProgressDisplay(fetch?.progress, t)
      fraction = info.fraction
      // The progress bars' label pattern: stage, `done / total`, percentage.
      status =
        info.percent !== null
          ? fill(t("review.shell.scope_loading"), {
              done: String(info.done),
              total: String(info.total),
              percent: String(info.percent),
            })
          : t("history.loading_short")
    } else if (state === "error") {
      status = t("review.shell.scope_failed")
    }
    const text = status === null ? label : `${label}${SEP}${status}`
    return { kind, state, label, status, fraction, text }
  }
  const fileView = (files: NonNullable<ScopeChipInput["mseed"]>) =>
    finish(
      "file",
      "ready",
      join([
        fill(t("file.loaded_summary"), {
          files: String(files.files.length),
          channels: String(files.channels.length),
        }),
        range(files.t0, files.t1, offsetSeconds),
      ])
    )
  const loaded =
    fetch?.state === "ready" ? stationCount(fetch.channels) || null : null

  if (scope?.kind === "file" && mseed !== null) {
    return fileView(mseed)
  }
  if (scope !== null && scope.kind !== "file") {
    const own = fetch !== null && fetch.t0 === scope.t0 && fetch.t1 === scope.t1
    if (own || fetch === null) {
      const name =
        scope.kind === "query"
          ? t("review.shell.scope_query")
          : eventName(scope, t)
      return finish(
        scope.kind,
        own ? fetch.state : "requested",
        join([
          name,
          stationsText((own ? loaded : null) ?? scope.stations, t),
          range(scope.t0, scope.t1, offsetSeconds),
        ])
      )
    }
  }
  if (fetch !== null) {
    return finish(
      "query",
      fetch.state,
      join([
        t("review.shell.scope_query"),
        stationsText(loaded, t),
        range(fetch.t0, fetch.t1, offsetSeconds),
      ])
    )
  }
  if (mseed !== null) {
    return fileView(mseed)
  }
  return finish("none", "none", t("review.shell.scope_none"))
}
