import { useCallback, useEffect, useMemo, useRef, useState } from "react"
import { Popover } from "@base-ui/react/popover"
import { CalendarClockIcon } from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { zoneLabel } from "@/event/format.ts"
import { formatBinding, useKeybindings } from "@/state/keybindings.ts"
import { isMac } from "@/state/keys.ts"
import {
  useActions,
  useEngineNow,
  useKeyRegistry,
  useLocale,
  useSessionSelector,
  useWorkspace,
} from "@/state/provider.tsx"
import {
  dateTimePartsToEpoch,
  epochToDateTimeParts,
} from "@/state/timeparse.ts"

/** `⌘G` (Manual mode): foolproof date & time picker popover to jump the wave window. */
export function TimePickerField() {
  const { t } = useLocale()
  const actions = useActions()
  const now = useEngineNow()
  const keys = useKeyRegistry()
  const { offsetSeconds } = useTimeZone()
  const waveWindow = useWorkspace((state) => state.window)
  const mseed = useSessionSelector((state) => state.mseed)
  const history = useSessionSelector((state) => state.history)
  const [open, setOpen] = useState(false)
  const [date, setDate] = useState("")
  const [time, setTime] = useState("")
  const timeRef = useRef<HTMLInputElement>(null)
  const mac = isMac()
  const keybindings = useKeybindings()
  const tzLabel = zoneLabel(offsetSeconds)

  const loaded =
    mseed &&
    Number.isFinite(mseed.t0) &&
    Number.isFinite(mseed.t1) &&
    mseed.t1 > mseed.t0
      ? mseed
      : history?.state === "ready" &&
          history.t0 !== null &&
          history.t1 !== null &&
          history.t1 > history.t0
        ? history
        : null
  const loadedT0 = loaded?.t0 ?? null
  const loadedT1 = loaded?.t1 ?? null
  // Kept by value, so `openPicker` (and the ⌘G registration) only changes
  // with the loaded span, not on every render.
  const loadedRange = useMemo(
    () =>
      loadedT0 !== null && loadedT1 !== null
        ? { t0: loadedT0, t1: loadedT1 }
        : null,
    [loadedT0, loadedT1]
  )

  const seedFromCurrent = useCallback(() => {
    const clock = now()
    let target =
      waveWindow.kind === "fixed"
        ? (waveWindow.t0 + waveWindow.t1) / 2
        : loadedRange
          ? (loadedRange.t0 + loadedRange.t1) / 2
          : clock
    if (loadedRange) {
      target = Math.min(Math.max(target, loadedRange.t0), loadedRange.t1)
    } else if (target > clock) {
      target = clock
    }
    const parts = epochToDateTimeParts(target, offsetSeconds)
    if (parts) {
      setDate(parts.date)
      setTime(parts.time)
    }
  }, [loadedRange, now, offsetSeconds, waveWindow])

  const openPicker = useCallback(() => {
    seedFromCurrent()
    setOpen(true)
    requestAnimationFrame(() => {
      timeRef.current?.focus()
    })
  }, [seedFromCurrent])

  useEffect(() => {
    keys.setTimeField(openPicker)
    return () => keys.setTimeField(null)
  }, [keys, openPicker])

  const clock = Math.floor(now())
  const pickedEpoch = dateTimePartsToEpoch(date, time, offsetSeconds)
  const minParts = loadedRange
    ? epochToDateTimeParts(loadedRange.t0, offsetSeconds)
    : null
  const maxParts = loadedRange
    ? epochToDateTimeParts(loadedRange.t1, offsetSeconds)
    : epochToDateTimeParts(clock, offsetSeconds)

  const outOfRange =
    loadedRange !== null &&
    pickedEpoch !== null &&
    (pickedEpoch < Math.floor(loadedRange.t0) ||
      pickedEpoch > Math.ceil(loadedRange.t1))
  const inFuture =
    loadedRange === null && pickedEpoch !== null && pickedEpoch > clock
  const canSubmit = pickedEpoch !== null && !outOfRange && !inFuture

  function jumpTo(epoch: number) {
    actions.goTo(epoch, now())
    setOpen(false)
  }

  function submit() {
    if (!canSubmit || pickedEpoch === null) {
      return
    }
    jumpTo(pickedEpoch)
  }

  function snapToBounds() {
    if (!loadedRange || pickedEpoch === null) {
      return
    }
    const clamped = Math.min(
      Math.max(pickedEpoch, loadedRange.t0),
      loadedRange.t1
    )
    const parts = epochToDateTimeParts(clamped, offsetSeconds)
    if (parts) {
      setDate(parts.date)
      setTime(parts.time)
    }
  }

  const shortcutHint = formatBinding("global.goto", mac, keybindings)

  return (
    <Popover.Root
      open={open}
      onOpenChange={(next) => {
        if (next) {
          seedFromCurrent()
        }
        setOpen(next)
      }}
    >
      <Popover.Trigger
        data-ui="control"
        data-time-field
        aria-label={t("top.goto")}
        title={`${t("top.goto")} (${shortcutHint})`}
        className="inline-flex h-[24px] shrink-0 items-center gap-1.5 rounded-[3px] border border-input bg-transparent px-2 text-[11px] font-medium text-foreground transition-colors hover:bg-raised focus-visible:border-accent focus-visible:outline-none"
      >
        <CalendarClockIcon className="size-3.5 text-muted-foreground" />
        <span>{t("top.goto")}</span>
        <span className="font-mono text-[10px] text-muted-foreground">
          {shortcutHint}
        </span>
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Positioner className="z-50" align="end" sideOffset={4}>
          <Popover.Popup
            data-overlay="popover"
            data-time-picker
            className="w-72 rounded-[3px] border bg-panel p-2.5 text-[12px] text-foreground shadow-[0_8px_24px_rgb(0_0_0/0.35)] outline-none"
          >
            <div className="mb-2 flex items-center justify-between gap-2">
              <span className="text-[11px] font-medium text-foreground">
                {t("top.goto")}
              </span>
              <span className="rounded-[2px] border bg-raised px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground">
                {tzLabel}
              </span>
            </div>
            {loadedRange && minParts && maxParts ? (
              <div className="mb-2.5 rounded-[2px] border bg-raised/50 px-2 py-1.5">
                <p className="text-[10px] text-muted-foreground">
                  {t("top.goto_range")}
                </p>
                <p className="mt-0.5 font-mono text-[10px] text-foreground">
                  {minParts.date === maxParts.date
                    ? `${minParts.date} ${minParts.time} – ${maxParts.time}`
                    : `${minParts.date} ${minParts.time} – ${maxParts.date} ${maxParts.time}`}
                </p>
                <div className="mt-1.5 flex items-center gap-1">
                  <Button
                    data-ui="control"
                    data-time-jump="start"
                    size="xs"
                    variant="ghost"
                    className="h-5 flex-1 text-[10px]"
                    onClick={() => jumpTo(loadedRange.t0)}
                  >
                    {t("top.goto_start")}
                  </Button>
                  <Button
                    data-ui="control"
                    data-time-jump="mid"
                    size="xs"
                    variant="ghost"
                    className="h-5 flex-1 text-[10px]"
                    onClick={() =>
                      jumpTo((loadedRange.t0 + loadedRange.t1) / 2)
                    }
                  >
                    {t("top.goto_mid")}
                  </Button>
                  <Button
                    data-ui="control"
                    data-time-jump="end"
                    size="xs"
                    variant="ghost"
                    className="h-5 flex-1 text-[10px]"
                    onClick={() => jumpTo(loadedRange.t1)}
                  >
                    {t("top.goto_end")}
                  </Button>
                </div>
              </div>
            ) : null}
            <div className="grid grid-cols-2 gap-1.5">
              <label className="flex flex-col gap-1">
                <span className="text-[10px] text-muted-foreground">
                  {t("top.goto_date")}
                </span>
                <input
                  type="date"
                  data-ui="control"
                  data-time-date
                  value={date}
                  min={minParts?.date}
                  max={maxParts?.date}
                  className="h-[26px] w-full rounded-[3px] border border-input bg-background px-1.5 font-mono text-[11px] text-foreground outline-none focus-visible:border-accent"
                  onChange={(ev) => setDate(ev.target.value)}
                  onKeyDown={(ev) => {
                    if (ev.key === "Enter") {
                      ev.preventDefault()
                      submit()
                    }
                  }}
                />
              </label>
              <label className="flex flex-col gap-1">
                <span className="text-[10px] text-muted-foreground">
                  {t("top.goto_time")}
                </span>
                <input
                  ref={timeRef}
                  type="time"
                  step={1}
                  data-ui="control"
                  data-time-clock
                  value={time}
                  className="h-[26px] w-full rounded-[3px] border border-input bg-background px-1.5 font-mono text-[11px] text-foreground outline-none focus-visible:border-accent"
                  onChange={(ev) => setTime(ev.target.value)}
                  onKeyDown={(ev) => {
                    if (ev.key === "Enter") {
                      ev.preventDefault()
                      submit()
                    }
                  }}
                />
              </label>
            </div>
            {outOfRange ? (
              <div
                role="alert"
                data-time-error
                className="mt-2 flex items-center justify-between gap-2 rounded-[2px] border border-warn/40 bg-warn/10 px-2 py-1 text-[10px] text-warn"
              >
                <span>{t("top.goto_out_of_range")}</span>
                <button
                  type="button"
                  data-ui="control"
                  className="shrink-0 font-medium underline underline-offset-2 hover:text-foreground"
                  onClick={snapToBounds}
                >
                  {t("top.goto_snap")}
                </button>
              </div>
            ) : inFuture ? (
              <p
                role="alert"
                data-time-error
                className="mt-2 rounded-[2px] border border-warn/40 bg-warn/10 px-2 py-1 text-[10px] text-warn"
              >
                {t("top.goto_future")}
              </p>
            ) : null}
            <div className="mt-2.5 flex items-center justify-end gap-1.5">
              <Button
                data-ui="control"
                size="xs"
                variant="ghost"
                onClick={() => setOpen(false)}
              >
                {t("confirm.cancel")}
              </Button>
              <Button
                data-ui="control"
                data-time-submit
                size="xs"
                variant="default"
                disabled={!canSubmit}
                onClick={submit}
              >
                {t("top.goto_apply")}
              </Button>
            </div>
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  )
}
