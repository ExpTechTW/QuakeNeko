import { useId, useRef, useState, type Ref } from "react"

import { FOCUS_RING_WITHIN } from "@/components/ui/focus-ring.ts"
import { zoneLabel } from "@/event/format.ts"
import { useFollowedDraft } from "@/lib/useFollowedDraft.ts"
import { useLocale } from "@/state/provider.tsx"
import {
  epochToDateTimeParts,
  isNowInput,
  parseTimeInput,
} from "@/state/timeparse.ts"
import { cn } from "cn"

/**
 * The one time input (docs/DESIGN.md, "Time entry"): 24 h ISO in the display
 * zone, which it shows beside the text. It reads what `parseTimeInput`
 * reads, `-10m` and `now` included, and keeps a draft while the user types.
 * Enter or leaving the field commits; Esc cancels; an entry it cannot read,
 * or one outside its limits, shows an inline error and commits nothing.
 *
 * The state is the host's (`useTimeField`), so an apply button or a snap can
 * commit or change the draft; `TimeField` draws it.
 */

/** What the field allows; nothing given allows every time. */
export interface TimeLimits {
  /** The earliest time (inclusive, to the second below). */
  min?: number | null
  /** The latest time (inclusive, to the second above). */
  max?: number | null
  /** Refuse a time later than now. */
  noFuture?: boolean
}

/** Why an entry did not commit. */
export type TimeFieldError = "invalid" | "range" | "future"

/** What asked for the commit: Enter, leaving the field, or a host button. */
export type TimeFieldVia = "enter" | "blur" | "submit"

/** What a commit does with the field's text. */
export type TimeFieldOutcome =
  /** Leaving an untouched field: nothing happens. */
  | { kind: "keep" }
  /** An emptied field shows its value again. */
  | { kind: "revert" }
  /** A time the host takes; `now` is true for the text `now` (follow now). */
  | { kind: "commit"; epoch: number; now: boolean }
  /** An entry the field refuses: it keeps the text and shows why. */
  | { kind: "error"; error: TimeFieldError }

/** The field's text, as it decides a commit. */
export interface TimeFieldEntry {
  /** What the input shows. */
  text: string
  /** True while the user has typed since the text last followed `value`. */
  dirty: boolean
  /** The time the field follows, or null for none. */
  value: number | null
}

export interface TimeFieldContext {
  /** The engine's clock (`useEngineNow`); NaN before the first one. */
  now: number
  offsetSeconds: number
  limits?: TimeLimits | null
}

/** `YYYY-MM-DD HH:MM:SS` of `epoch` in the zone (whole seconds), or "". */
export function formatTimeField(
  epoch: number | null,
  offsetSeconds: number
): string {
  if (epoch === null) {
    return ""
  }
  const parts = epochToDateTimeParts(epoch, offsetSeconds)
  return parts ? `${parts.date} ${parts.time}` : ""
}

/** `epoch` checked against the limits: a commit, or the error. */
function withinLimits(
  epoch: number,
  now: boolean,
  context: TimeFieldContext
): TimeFieldOutcome {
  const limits = context.limits
  if (limits) {
    const { min, max } = limits
    if (
      (min !== null && min !== undefined && epoch < Math.floor(min)) ||
      (max !== null && max !== undefined && epoch > Math.ceil(max))
    ) {
      return { kind: "error", error: "range" }
    }
    if (
      limits.noFuture &&
      Number.isFinite(context.now) &&
      epoch > context.now
    ) {
      return { kind: "error", error: "future" }
    }
  }
  return { kind: "commit", epoch, now }
}

/**
 * The commit rules. Leaving an untouched field does nothing; Enter or a
 * button on one takes its value as it is. Typed text is read with
 * `parseTimeInput`, a clock time on the day of the value; an emptied field
 * goes back to the value. Then the limits apply.
 */
export function timeFieldOutcome(
  entry: TimeFieldEntry,
  via: TimeFieldVia,
  context: TimeFieldContext
): TimeFieldOutcome {
  const value =
    entry.value !== null && Number.isFinite(entry.value) ? entry.value : null
  if (!entry.dirty) {
    if (via === "blur") {
      return { kind: "keep" }
    }
    if (value !== null) {
      return withinLimits(value, false, context)
    }
  }
  const text = entry.text.trim()
  if (text === "") {
    return { kind: "revert" }
  }
  const epoch = parseTimeInput(
    text,
    context.now,
    context.offsetSeconds,
    value ?? undefined
  )
  if (epoch === null) {
    return { kind: "error", error: "invalid" }
  }
  return withinLimits(epoch, isNowInput(text), context)
}

/**
 * The time a snap shows: what the text (or, when it does not read, the
 * value) means, moved into `min`–`max`. Null with nothing to snap.
 */
export function snapTimeField(
  entry: TimeFieldEntry,
  context: TimeFieldContext
): number | null {
  const value =
    entry.value !== null && Number.isFinite(entry.value) ? entry.value : null
  const typed = parseTimeInput(
    entry.text,
    context.now,
    context.offsetSeconds,
    value ?? undefined
  )
  const epoch = typed ?? value
  if (epoch === null) {
    return null
  }
  const min = context.limits?.min ?? null
  const max = context.limits?.max ?? null
  let snapped = epoch
  if (min !== null && snapped < min) {
    snapped = min
  }
  if (max !== null && snapped > max) {
    snapped = max
  }
  return snapped
}

/** The locale key of an error's message. */
export const TIME_FIELD_ERROR_KEY: Record<TimeFieldError, string> = {
  invalid: "top.goto_invalid",
  range: "top.goto_out_of_range",
  future: "top.goto_future",
}

export interface TimeFieldOptions {
  /** The time the field follows until the user types; null shows nothing. */
  value: number | null
  offsetSeconds: number
  /** The engine's clock, for `now`, `-10m` and a time of today. */
  now: () => number
  limits?: TimeLimits | null
  /** A committed time; `now` is true for the text `now`. */
  onCommit: (epoch: number, info: { via: TimeFieldVia; now: boolean }) => void
}

export interface TimeFieldState {
  text: string
  dirty: boolean
  /** The last refused commit's reason, until the next edit. */
  error: TimeFieldError | null
  /** True when a commit now would succeed (for an apply button). */
  valid: boolean
  /** A snap could fix the error: the entry is outside `min`–`max`. */
  canSnap: boolean
  offsetSeconds: number
  edit: (text: string) => void
  /** Commits the text, or shows why not. True when it committed. */
  commit: (via: TimeFieldVia) => boolean
  /** Drops the edit and the error: the field shows its value. */
  cancel: () => void
  /** Moves the entry into `min`–`max`, as typed text to commit. */
  snap: () => void
}

/** A time field's state; draw it with `TimeField`. */
export function useTimeField(options: TimeFieldOptions): TimeFieldState {
  const { value, offsetSeconds, now, limits, onCommit } = options
  const shown =
    value !== null && Number.isFinite(value)
      ? formatTimeField(value, offsetSeconds) || undefined
      : undefined
  const draft = useFollowedDraft<string>(shown, () => "")
  const [error, setError] = useState<TimeFieldError | null>(null)
  const entry: TimeFieldEntry = {
    text: draft.draft,
    dirty: draft.dirty,
    value,
  }
  const context = (): TimeFieldContext => ({
    now: now(),
    offsetSeconds,
    limits,
  })
  const valid = timeFieldOutcome(entry, "submit", context()).kind === "commit"
  return {
    text: draft.draft,
    dirty: draft.dirty,
    error,
    valid,
    canSnap: error === "range",
    offsetSeconds,
    edit: (text) => {
      setError(null)
      draft.edit(text)
    },
    commit: (via) => {
      const outcome = timeFieldOutcome(entry, via, context())
      switch (outcome.kind) {
        case "keep":
          return false
        case "revert":
          setError(null)
          draft.cancel()
          return false
        case "error":
          setError(outcome.error)
          return false
        case "commit":
          setError(null)
          draft.commit()
          onCommit(outcome.epoch, { via, now: outcome.now })
          return true
      }
    },
    cancel: () => {
      setError(null)
      draft.cancel()
    },
    snap: () => {
      const snapped = snapTimeField(entry, context())
      if (snapped !== null) {
        setError(null)
        draft.edit(formatTimeField(snapped, offsetSeconds))
      }
    },
  }
}

/**
 * The input of a `useTimeField` state: a labelled text field with the zone
 * beside it and the error under it (`aria-describedby`). Enter and leaving
 * it commit, Esc cancels (and lets a popover around it close).
 */
export function TimeField({
  field,
  label,
  inputRef,
}: {
  field: TimeFieldState
  label: string
  inputRef?: Ref<HTMLInputElement>
}) {
  const { t } = useLocale()
  const id = useId()
  const zoneId = `${id}-zone`
  const errorId = `${id}-error`
  // Esc cancels; the blur it brings (a popover closing, `GlobalKeys`) must
  // not commit what was just dropped.
  const cancelled = useRef(false)
  const { error } = field
  return (
    <div className="flex flex-col gap-1">
      <label htmlFor={id} className="text-micro text-muted-foreground">
        {label}
      </label>
      <div
        className={cn(
          "flex h-[calc(var(--control-h)+4px)] min-w-0 items-center rounded-[3px] border bg-background",
          FOCUS_RING_WITHIN,
          error === "invalid"
            ? "border-danger"
            : error !== null
              ? "border-warn"
              : "border-input"
        )}
      >
        <input
          ref={inputRef}
          id={id}
          type="text"
          data-ui="control"
          data-time-input
          value={field.text}
          placeholder="YYYY-MM-DD HH:MM:SS"
          autoComplete="off"
          autoCorrect="off"
          autoCapitalize="off"
          spellCheck={false}
          aria-invalid={error !== null}
          aria-describedby={error !== null ? `${zoneId} ${errorId}` : zoneId}
          className="h-full min-w-0 flex-1 bg-transparent px-1.5 font-mono text-ui-sm text-foreground tabular-nums outline-none placeholder:text-muted-foreground"
          onFocus={(ev) => {
            cancelled.current = false
            ev.currentTarget.select()
          }}
          onChange={(ev) => {
            cancelled.current = false
            field.edit(ev.target.value)
          }}
          onKeyDown={(ev) => {
            if (ev.nativeEvent.isComposing) {
              return
            }
            if (ev.key === "Enter") {
              ev.preventDefault()
              field.commit("enter")
            } else if (ev.key === "Escape") {
              cancelled.current = true
              field.cancel()
            }
          }}
          onBlur={() => {
            if (cancelled.current) {
              cancelled.current = false
              return
            }
            field.commit("blur")
          }}
        />
        <span
          id={zoneId}
          data-time-zone
          className="shrink-0 border-l border-input px-1.5 font-mono text-micro text-muted-foreground"
        >
          {zoneLabel(field.offsetSeconds)}
        </span>
      </div>
      {error !== null ? (
        <div
          id={errorId}
          role="alert"
          data-time-error={error}
          className={cn(
            "flex items-center justify-between gap-2 rounded-[2px] border px-2 py-1 text-micro",
            error === "invalid"
              ? "border-danger/40 bg-danger/10 text-danger"
              : "border-warn/40 bg-warn/10 text-warn"
          )}
        >
          <span>{t(TIME_FIELD_ERROR_KEY[error])}</span>
          {field.canSnap ? (
            <button
              type="button"
              tabIndex={0}
              data-ui="control"
              data-time-snap
              className="shrink-0 cursor-pointer font-medium underline underline-offset-2 hover:text-foreground"
              onMouseDown={(ev) => {
                // The input keeps focus: leaving it would commit again.
                ev.preventDefault()
              }}
              onClick={field.snap}
            >
              {t("top.goto_snap")}
            </button>
          ) : null}
        </div>
      ) : null}
    </div>
  )
}
