import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type RefObject,
} from "react"
import { Popover } from "@base-ui/react/popover"
import {
  ArrowUpCircleIcon,
  CalendarClockIcon,
  ScrollTextIcon,
  SettingsIcon,
  SlidersHorizontalIcon,
} from "lucide-react"

import { NekoLogo } from "@/components/NekoLogo.tsx"
import { TimeField, useTimeField } from "@/components/TimeField.tsx"
import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { fill } from "@/i18n/index.ts"
import { monitorActive } from "@/monitor/format.ts"
import { formatBinding, useKeybindings } from "@/state/keybindings.ts"
import { isMac } from "@/state/keys.ts"
import {
  useActions,
  useAppMode,
  useEngine,
  useEngineNow,
  useEventActions,
  useKeyRegistry,
  useLocale,
  useSessionSelector,
  useWorkspace,
} from "@/state/provider.tsx"
import { unreadCount } from "@/state/readout.ts"
import { epochToDateTimeParts } from "@/state/timeparse.ts"
import { useAppUpdater, versionLabel } from "@/state/updater.ts"
import { cn } from "cn"
import { ManualSourceBar } from "./ManualSourceBar.tsx"
import { MonitorControl } from "./MonitorControl.tsx"
import { SourceControl } from "./SourceControl.tsx"

/** Wordmark, mode controls, the time field (`⌘G`), log and Settings. */
export function TopBar() {
  const { t } = useLocale()
  const actions = useActions()
  const mode = useAppMode()
  const engine = useEngine()
  const version = useSessionSelector((state) => state.version)
  const monitorState = useSessionSelector(
    (state) => state.monitor?.state ?? null
  )
  const autoRunning = mode === "live" && monitorActive(monitorState)
  const problems = useSessionSelector((state) => state.problemCount)
  const logSeen = useWorkspace((state) => state.logSeen)
  const unreadLogs = unreadCount(problems, logSeen)
  const { stagedVersion, restartToUpdate } = useAppUpdater()
  const keybindings = useKeybindings()
  const settingsShortcut = formatBinding(
    "global.settings",
    isMac(),
    keybindings
  )
  const ver = version ? versionLabel(version) : ""
  return (
    <header className="flex h-9 shrink-0 items-center gap-3 border-b bg-panel px-2">
      <div className="flex shrink-0 items-center gap-1.5">
        <NekoLogo className="size-4.5 shrink-0 text-foreground" />
        <span
          data-ui="label"
          data-app-title
          className="shrink-0 font-medium whitespace-nowrap"
        >
          QuakeNeko
          {ver ? (
            <span className="font-mono font-normal text-muted-foreground">
              {" "}
              • {ver}
            </span>
          ) : null}
        </span>
        <span
          data-ui="label"
          data-mode-badge={
            mode === "manual" ? "manual" : autoRunning ? "auto" : "live"
          }
          className={cn(
            "inline-flex h-4 shrink-0 items-center rounded-[2px] border px-1 text-[10px] font-medium whitespace-nowrap",
            mode === "manual"
              ? "border-accent/40 bg-accent/10 text-accent"
              : autoRunning
                ? "border-live/40 bg-live/10 text-live"
                : "border-sky-500/40 bg-sky-500/10 text-sky-400"
          )}
        >
          {t(
            mode === "manual"
              ? "mode.manual"
              : autoRunning
                ? "mode.live"
                : "waves.live"
          )}
        </span>
        {stagedVersion ? (
          <Button
            data-ui="control"
            data-restart-update
            size="xs"
            variant="default"
            className="shrink-0 gap-1"
            title={fill(t("update.ready_tip"), {
              version: versionLabel(stagedVersion),
            })}
            onClick={restartToUpdate}
          >
            <ArrowUpCircleIcon className="size-3" />
            {fill(t("update.restart_button"), {
              version: versionLabel(stagedVersion),
            })}
          </Button>
        ) : null}
      </div>
      {mode === "live" ? (
        <>
          <SourceControl />
          <MonitorControl />
          <Button
            data-ui="control"
            data-open-manual-window
            size="xs"
            variant="default"
            className="shrink-0 gap-1"
            title={t("mode.open_manual_tip")}
            onClick={() => {
              void engine.openManualWindow().catch(() => undefined)
            }}
          >
            <SlidersHorizontalIcon className="size-3" />
            {t("mode.open_manual")}
          </Button>
        </>
      ) : (
        <ManualSourceBar />
      )}
      <div className="min-w-0 flex-1" />
      <GotoTime />
      <div className="flex shrink-0 items-center gap-0.5">
        <Button
          data-ui="control"
          data-open="log"
          size="icon"
          variant="ghost"
          className="relative"
          aria-label={t("panel.log")}
          title={t("log.header")}
          onClick={() => {
            actions.setLogSeen(problems)
            void engine.openLogWindow().catch(() => undefined)
          }}
        >
          <ScrollTextIcon className="size-3.5" />
          {unreadLogs > 0 ? (
            <span
              data-log-unread
              className="absolute top-0.5 right-0.5 size-1.5 rounded-full bg-danger"
            />
          ) : null}
        </Button>
        <Button
          data-ui="control"
          data-open="settings"
          size="icon"
          variant="ghost"
          aria-label={t("action.settings")}
          title={
            settingsShortcut
              ? `${t("action.settings")} (${settingsShortcut})`
              : t("action.settings")
          }
          onClick={() => actions.openModal({ kind: "settings" })}
        >
          <SettingsIcon className="size-3.5" />
        </Button>
      </div>
    </header>
  )
}

/** The loaded data's span (a file, else a finished history fetch), or null. */
function useLoadedRange(): { t0: number; t1: number } | null {
  const mseed = useSessionSelector((state) => state.mseed)
  const history = useSessionSelector((state) => state.history)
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
  const t0 = loaded?.t0 ?? null
  const t1 = loaded?.t1 ?? null
  // Kept by value: a new session object with the same span changes nothing.
  return useMemo(
    () => (t0 !== null && t1 !== null ? { t0, t1 } : null),
    [t0, t1]
  )
}

/**
 * `跳到時間 ⌘G` in both windows: a popover with the time field over the
 * wave window. In the manual window it also offers the loaded data's start,
 * middle and end, and refuses a time outside it; in the live window a time
 * leaves live follow (as the helicorder's click does) and `now` goes back to
 * live.
 */
function GotoTime() {
  const { t } = useLocale()
  const keys = useKeyRegistry()
  const keybindings = useKeybindings()
  const [open, setOpen] = useState(false)
  const inputRef = useRef<HTMLInputElement>(null)
  const openPicker = useCallback(() => setOpen(true), [])

  useEffect(() => {
    keys.setTimeField(openPicker)
    return () => keys.setTimeField(null)
  }, [keys, openPicker])

  const shortcutHint = formatBinding("global.goto", isMac(), keybindings)
  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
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
            initialFocus={inputRef}
            className="w-72 rounded-[3px] border bg-panel p-2.5 text-[12px] text-foreground shadow-[0_8px_24px_rgb(0_0_0/0.35)] outline-none"
          >
            <GotoTimePanel inputRef={inputRef} onDone={() => setOpen(false)} />
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  )
}

/** The popover's content; mounted while open, so each opening starts afresh. */
function GotoTimePanel({
  inputRef,
  onDone,
}: {
  inputRef: RefObject<HTMLInputElement | null>
  onDone: () => void
}) {
  const { t } = useLocale()
  const actions = useActions()
  const events = useEventActions()
  const mode = useAppMode()
  const now = useEngineNow()
  const { offsetSeconds } = useTimeZone()
  const waveWindow = useWorkspace((state) => state.window)
  const loadedRange = useLoadedRange()
  // The field starts on the window's middle (or the loaded data's, or now),
  // inside the loaded data and not later than now.
  const [target, setTarget] = useState<number | null>(() => {
    const clock = now()
    let start =
      waveWindow.kind === "fixed"
        ? (waveWindow.t0 + waveWindow.t1) / 2
        : loadedRange
          ? (loadedRange.t0 + loadedRange.t1) / 2
          : clock
    if (loadedRange) {
      start = Math.min(Math.max(start, loadedRange.t0), loadedRange.t1)
    } else if (start > clock) {
      start = clock
    }
    return Number.isFinite(start) ? start : null
  })

  function jumpTo(epoch: number) {
    actions.goTo(epoch, now())
    onDone()
  }

  const field = useTimeField({
    value: target,
    offsetSeconds,
    now,
    limits: loadedRange
      ? { min: loadedRange.t0, max: loadedRange.t1 }
      : { noFuture: true },
    onCommit: (epoch, { via, now: follow }) => {
      if (via === "blur") {
        // Leaving the field keeps its time for 前往; only Enter goes.
        setTarget(epoch)
      } else if (follow && mode === "live") {
        events.returnToLive()
        onDone()
      } else {
        jumpTo(epoch)
      }
    },
  })

  const minParts = loadedRange
    ? epochToDateTimeParts(loadedRange.t0, offsetSeconds)
    : null
  const maxParts = loadedRange
    ? epochToDateTimeParts(loadedRange.t1, offsetSeconds)
    : null

  return (
    <>
      <p className="mb-2 text-[11px] font-medium text-foreground">
        {t("top.goto")}
      </p>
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
              onClick={() => jumpTo((loadedRange.t0 + loadedRange.t1) / 2)}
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
      <TimeField field={field} label={t("top.goto_time")} inputRef={inputRef} />
      <div className="mt-2.5 flex items-center justify-end gap-1.5">
        <Button data-ui="control" size="xs" variant="ghost" onClick={onDone}>
          {t("confirm.cancel")}
        </Button>
        <Button
          data-ui="control"
          data-time-submit
          size="xs"
          variant="default"
          disabled={!field.valid}
          onClick={() => field.commit("submit")}
        >
          {t("top.goto_apply")}
        </Button>
      </div>
    </>
  )
}
