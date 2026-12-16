import { useMemo, useState } from "react"
import { Popover } from "@base-ui/react/popover"
import {
  CalendarClockIcon,
  ChevronDownIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
} from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { Segmented, SegmentedItem } from "@/components/ui/segmented.tsx"
import { useFollowedDraft } from "@/lib/useFollowedDraft.ts"
import {
  dateTimePartsToEpoch,
  epochToDateTimeParts,
  parseTimeInput,
} from "@/state/timeparse.ts"
import { useLocale } from "@/state/provider.tsx"
import { cn } from "cn"
import { MENU_POSITIONER } from "./menu.ts"

export const HISTORY_SPANS: readonly { secs: number; key: string }[] = [
  { secs: 300, key: "history.span_5m" },
  { secs: 600, key: "history.span_10m" },
  { secs: 1800, key: "history.span_30m" },
  { secs: 3600, key: "history.span_1h" },
  { secs: 7200, key: "history.span_2h" },
  { secs: 21600, key: "history.span_6h" },
]

const QUICK_AGO: readonly { secs: number; key: string }[] = [
  { secs: 900, key: "history.ago_15m" },
  { secs: 1800, key: "history.ago_30m" },
  { secs: 3600, key: "history.ago_1h" },
  { secs: 10800, key: "history.ago_3h" },
  { secs: 43200, key: "history.ago_12h" },
  { secs: 86400, key: "history.ago_24h" },
]

const NUDGES: readonly { delta: number; label: string }[] = [
  { delta: -3600, label: "-1h" },
  { delta: -600, label: "-10m" },
  { delta: -60, label: "-1m" },
  { delta: 60, label: "+1m" },
  { delta: 600, label: "+10m" },
  { delta: 3600, label: "+1h" },
]

function shortStamp(epoch: number, offsetSeconds: number): string {
  const parts = epochToDateTimeParts(epoch, offsetSeconds)
  if (!parts) {
    return "—"
  }
  return `${parts.date.slice(5)} ${parts.time}`
}

function fullStamp(epoch: number, offsetSeconds: number): string {
  const parts = epochToDateTimeParts(epoch, offsetSeconds)
  if (!parts) {
    return "—"
  }
  return `${parts.date} ${parts.time}`
}

function pad2(n: number): string {
  return String(Math.max(0, Math.floor(n))).padStart(2, "0")
}

/** The popover's fields, as typed: date, HH, MM, SS and the free-form stamp. */
interface TimeFields {
  date: string
  hour: string
  min: string
  sec: string
  paste: string
}

/** The fields of a start time, or `undefined` for a time with no parts. */
function timeFields(
  epoch: number,
  offsetSeconds: number
): TimeFields | undefined {
  const parts = epochToDateTimeParts(epoch, offsetSeconds)
  if (!parts) {
    return undefined
  }
  const [hour, min, sec] = parts.time.split(":")
  return {
    date: parts.date,
    hour: hour ?? "00",
    min: min ?? "00",
    sec: sec ?? "00",
    paste: `${parts.date} ${parts.time}`,
  }
}

/**
 * Ergonomic seismic history time-window picker:
 * - One-click relative presets ("15m ago", "30m ago", "1h ago"…)
 * - Direct paste/type input (`YYYY-MM-DD HH:MM:SS`, `HH:MM:SS`, `-20m`)
 * - Separate date + HH:MM:SS fields + ±1m / ±10m / ±1h nudges
 * - Pill duration selector (`5m` .. `6h`)
 */
export function HistoryTimePicker({
  startEpoch,
  spanS,
  nowS,
  offsetSeconds,
  tzLabel,
  onChangeStart,
  onChangeSpan,
}: {
  startEpoch: number
  spanS: number
  nowS: number
  offsetSeconds: number
  tzLabel: string
  onChangeStart: (epoch: number) => void
  onChangeSpan: (spanS: number) => void
}) {
  const { t } = useLocale()
  const [open, setOpen] = useState(false)

  const clampedStart = Math.min(startEpoch, nowS - 10)
  const endEpoch = Math.min(nowS, clampedStart + spanS)
  const parts = epochToDateTimeParts(clampedStart, offsetSeconds) ?? {
    date: "2026-01-01",
    time: "00:00:00",
  }

  // The fields follow the start time until the user types in one: a start
  // that moves meanwhile (the clock, a fetch) does not overwrite the typing.
  // Each field hands its edit over on Enter, on a complete value or on blur.
  const followed = useMemo(
    () => timeFields(clampedStart, offsetSeconds),
    [clampedStart, offsetSeconds]
  )
  const fields = useFollowedDraft<TimeFields>(followed, () => ({
    date: parts.date,
    hour: "00",
    min: "00",
    sec: "00",
    paste: "",
  }))
  const {
    date: dateDraft,
    hour: hourDraft,
    min: minDraft,
    sec: secDraft,
    paste: pasteDraft,
  } = fields.draft
  // The stamp that failed to parse; red while the field still shows it.
  const [invalidPaste, setInvalidPaste] = useState<string | null>(null)
  const pasteInvalid = invalidPaste !== null && invalidPaste === pasteDraft

  function applyEpoch(next: number) {
    if (!Number.isFinite(next)) {
      return
    }
    const maxAllowed = Math.max(0, Math.floor(nowS) - 10)
    onChangeStart(Math.min(Math.floor(next), maxAllowed))
  }

  function applyHms(d: string, hRaw: string, mRaw: string, sRaw: string) {
    const h = Number(hRaw)
    const m = Number(mRaw)
    const s = Number(sRaw)
    if (
      !Number.isInteger(h) ||
      !Number.isInteger(m) ||
      !Number.isInteger(s) ||
      h < 0 ||
      h > 23 ||
      m < 0 ||
      m > 59 ||
      s < 0 ||
      s > 59
    ) {
      return
    }
    const epoch = dateTimePartsToEpoch(
      d,
      `${pad2(h)}:${pad2(m)}:${pad2(s)}`,
      offsetSeconds
    )
    if (epoch !== null) {
      applyEpoch(epoch)
    }
  }

  /** Leaving an HH / MM / SS field applies the fields and ends the edit. */
  function commitHms() {
    applyHms(dateDraft, hourDraft, minDraft, secDraft)
    fields.commit()
  }

  function commitPaste() {
    const trimmed = pasteDraft.trim()
    if (!trimmed) {
      setInvalidPaste(null)
      fields.edit({ ...fields.draft, paste: `${parts.date} ${parts.time}` })
      fields.commit()
      return
    }
    // Support trailing Z (UTC ISO timestamp) transparently.
    const utcMatch =
      /^(\d{4}-\d{2}-\d{2})[T ](\d{2}:\d{2}(?::\d{2})?)(?:\.\d+)?Z$/i.exec(
        trimmed
      )
    if (utcMatch) {
      const parsedUtc = dateTimePartsToEpoch(utcMatch[1], utcMatch[2], 0)
      if (parsedUtc !== null) {
        setInvalidPaste(null)
        applyEpoch(parsedUtc)
        fields.commit()
        return
      }
    }
    const parsed = parseTimeInput(trimmed, nowS, offsetSeconds)
    if (parsed === null) {
      setInvalidPaste(pasteDraft)
      fields.commit()
      return
    }
    setInvalidPaste(null)
    applyEpoch(parsed)
    fields.commit()
  }

  const spanLabel = t(
    HISTORY_SPANS.find((s) => s.secs === spanS)?.key ?? "history.span_10m"
  )

  const stepBack = Math.max(60, Math.round(spanS / 2))
  const canStepForward = clampedStart + 10 < nowS - 10

  return (
    <div className="inline-flex shrink-0 items-center">
      <button
        type="button"
        tabIndex={0}
        data-ui="control"
        data-history-time-prev
        title={t("history.time_step_prev")}
        onClick={() => applyEpoch(clampedStart - stepBack)}
        className="inline-flex h-[26px] w-6 cursor-pointer items-center justify-center rounded-l-[3px] border border-r-0 border-input bg-panel text-muted-foreground transition-colors hover:bg-raised hover:text-foreground"
      >
        <ChevronLeftIcon className="size-3.5" />
      </button>

      <Popover.Root
        open={open}
        onOpenChange={(next) => {
          setOpen(next)
          // Closed mid-edit, the hidden fields follow the start time again.
          if (!next && fields.dirty) {
            fields.cancel()
          }
        }}
      >
        <Popover.Trigger
          data-ui="control"
          data-history-time-trigger
          title={`${fullStamp(clampedStart, offsetSeconds)} → ${fullStamp(endEpoch, offsetSeconds)} (${tzLabel})`}
          className="inline-flex h-[26px] cursor-pointer items-center gap-1.5 border border-input bg-panel px-2 font-mono text-[11px] text-foreground transition-colors outline-none hover:bg-raised focus-visible:border-accent"
        >
          <CalendarClockIcon className="size-3 text-accent" />
          <span className="tabular-nums">
            {shortStamp(clampedStart, offsetSeconds)}
          </span>
          <span className="text-dim">·</span>
          <span className="font-sans text-[11px] text-muted-foreground">
            {spanLabel}
          </span>
          <ChevronDownIcon className="size-3 text-muted-foreground" />
        </Popover.Trigger>

        <Popover.Portal>
          <Popover.Positioner
            className={MENU_POSITIONER}
            align="start"
            sideOffset={4}
          >
            <Popover.Popup
              data-history-time-popover
              className="flex w-[22rem] flex-col gap-3 rounded-[4px] border bg-panel p-3 text-foreground shadow-lg outline-none"
            >
              {/* Quick relative presets */}
              <div className="flex flex-col gap-1.5">
                <div className="flex items-center justify-between text-[11px]">
                  <span className="font-medium text-foreground">
                    {t("history.time_quick")}
                  </span>
                  <span className="font-mono text-[10px] text-dim">
                    {tzLabel}
                  </span>
                </div>
                <div className="grid grid-cols-3 gap-1">
                  {QUICK_AGO.map((item) => (
                    <button
                      key={item.secs}
                      type="button"
                      data-ui="control"
                      data-history-ago={item.secs}
                      onClick={() => {
                        // Align nicely to the nearest 10s for clean start timestamps.
                        const raw = Math.floor((nowS - item.secs) / 10) * 10
                        applyEpoch(raw)
                      }}
                      className="h-6 cursor-pointer rounded-[3px] border border-border/80 bg-background/60 px-2 text-[11px] text-foreground transition-colors hover:border-accent/60 hover:bg-accent/10 hover:text-accent"
                    >
                      {t(item.key)}
                    </button>
                  ))}
                </div>
              </div>

              {/* Exact date & HH:MM:SS + quick paste */}
              <div className="flex flex-col gap-1.5 border-t pt-2.5">
                <span className="text-[11px] font-medium text-foreground">
                  {t("history.start_time")}
                </span>
                <div className="flex items-center gap-1.5">
                  <input
                    type="date"
                    data-ui="control"
                    data-history-date
                    value={dateDraft}
                    max={epochToDateTimeParts(nowS, offsetSeconds)?.date}
                    onChange={(ev) => {
                      const v = ev.target.value
                      fields.edit({ ...fields.draft, date: v })
                      applyHms(v, hourDraft, minDraft, secDraft)
                      fields.commit()
                    }}
                    className="h-7 min-w-0 flex-1 rounded-[3px] border border-input bg-background px-2 font-mono text-[11px] text-foreground outline-none focus-visible:border-accent"
                  />
                  <div className="inline-flex h-7 items-center rounded-[3px] border border-input bg-background px-1 font-mono text-[11px]">
                    <input
                      type="text"
                      inputMode="numeric"
                      maxLength={2}
                      data-ui="control"
                      aria-label="HH"
                      value={hourDraft}
                      onFocus={(ev) => ev.currentTarget.select()}
                      onChange={(ev) => {
                        const v = ev.target.value.replace(/\D/g, "").slice(0, 2)
                        fields.edit({ ...fields.draft, hour: v })
                        if (v.length === 2) {
                          applyHms(dateDraft, v, minDraft, secDraft)
                          fields.commit()
                        }
                      }}
                      onBlur={commitHms}
                      className="w-6 bg-transparent text-center outline-none"
                    />
                    <span className="text-dim">:</span>
                    <input
                      type="text"
                      inputMode="numeric"
                      maxLength={2}
                      data-ui="control"
                      aria-label="MM"
                      value={minDraft}
                      onFocus={(ev) => ev.currentTarget.select()}
                      onChange={(ev) => {
                        const v = ev.target.value.replace(/\D/g, "").slice(0, 2)
                        fields.edit({ ...fields.draft, min: v })
                        if (v.length === 2) {
                          applyHms(dateDraft, hourDraft, v, secDraft)
                          fields.commit()
                        }
                      }}
                      onBlur={commitHms}
                      className="w-6 bg-transparent text-center outline-none"
                    />
                    <span className="text-dim">:</span>
                    <input
                      type="text"
                      inputMode="numeric"
                      maxLength={2}
                      data-ui="control"
                      aria-label="SS"
                      value={secDraft}
                      onFocus={(ev) => ev.currentTarget.select()}
                      onChange={(ev) => {
                        const v = ev.target.value.replace(/\D/g, "").slice(0, 2)
                        fields.edit({ ...fields.draft, sec: v })
                        if (v.length === 2) {
                          applyHms(dateDraft, hourDraft, minDraft, v)
                          fields.commit()
                        }
                      }}
                      onBlur={commitHms}
                      className="w-6 bg-transparent text-center outline-none"
                    />
                  </div>
                </div>

                {/* Free-form paste/type input */}
                <input
                  type="text"
                  data-ui="control"
                  data-history-time-paste
                  value={pasteDraft}
                  placeholder={t("history.time_paste_placeholder")}
                  onChange={(ev) => {
                    fields.edit({ ...fields.draft, paste: ev.target.value })
                    setInvalidPaste(null)
                  }}
                  onKeyDown={(ev) => {
                    if (ev.key === "Enter") {
                      ev.preventDefault()
                      commitPaste()
                    }
                  }}
                  onBlur={commitPaste}
                  className={cn(
                    "h-6 w-full rounded-[3px] border bg-background/70 px-2 font-mono text-[10px] text-foreground outline-none focus-visible:border-accent",
                    pasteInvalid ? "border-danger" : "border-border/80"
                  )}
                />

                {/* Fine nudge row */}
                <div className="grid grid-cols-6 gap-1">
                  {NUDGES.map((n) => (
                    <button
                      key={n.delta}
                      type="button"
                      data-ui="control"
                      onClick={() => applyEpoch(clampedStart + n.delta)}
                      className="h-5 cursor-pointer rounded-[2px] border border-border/70 bg-background/40 font-mono text-[10px] text-muted-foreground transition-colors hover:bg-raised hover:text-foreground"
                    >
                      {n.label}
                    </button>
                  ))}
                </div>
              </div>

              {/* Duration pills */}
              <div className="flex flex-col gap-1.5 border-t pt-2.5">
                <span className="text-[11px] font-medium text-foreground">
                  {t("history.duration")}
                </span>
                <Segmented
                  aria-label={t("history.duration")}
                  value={
                    HISTORY_SPANS.some((opt) => opt.secs === spanS)
                      ? String(spanS)
                      : null
                  }
                  className="grid grid-cols-3 gap-1"
                >
                  {HISTORY_SPANS.map((opt) => (
                    <SegmentedItem
                      key={opt.secs}
                      value={String(opt.secs)}
                      plain
                      data-ui="control"
                      data-history-span-opt={opt.secs}
                      onClick={() => onChangeSpan(opt.secs)}
                      className={(pressed) =>
                        cn(
                          "h-6 cursor-pointer rounded-[3px] border px-2 text-[11px] transition-colors",
                          pressed
                            ? "border-accent bg-accent/15 font-medium text-accent"
                            : "border-border/80 bg-background/60 text-muted-foreground hover:bg-raised hover:text-foreground"
                        )
                      }
                    >
                      {t(opt.key)}
                    </SegmentedItem>
                  ))}
                </Segmented>
              </div>

              {/* Window summary & close */}
              <div className="flex items-center justify-between gap-2 border-t pt-2">
                <span className="truncate font-mono text-[10px] text-muted-foreground tabular-nums">
                  {shortStamp(clampedStart, offsetSeconds)} →{" "}
                  {shortStamp(endEpoch, offsetSeconds)}
                </span>
                <Button
                  data-ui="control"
                  size="xs"
                  variant="default"
                  onClick={() => setOpen(false)}
                >
                  {t("action.close")}
                </Button>
              </div>
            </Popover.Popup>
          </Popover.Positioner>
        </Popover.Portal>
      </Popover.Root>

      <button
        type="button"
        tabIndex={0}
        data-ui="control"
        data-history-time-next
        disabled={!canStepForward}
        title={t("history.time_step_next")}
        onClick={() => applyEpoch(clampedStart + stepBack)}
        className="inline-flex h-[26px] w-6 cursor-pointer items-center justify-center rounded-r-[3px] border border-l-0 border-input bg-panel text-muted-foreground transition-colors hover:bg-raised hover:text-foreground disabled:cursor-not-allowed disabled:opacity-40"
      >
        <ChevronRightIcon className="size-3.5" />
      </button>
    </div>
  )
}
