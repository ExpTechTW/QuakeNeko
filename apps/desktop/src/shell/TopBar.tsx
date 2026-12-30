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
  SquareArrowOutUpRightIcon,
  TriangleAlertIcon,
  WavesIcon,
} from "lucide-react"

import { NekoLogo } from "@/components/NekoLogo.tsx"
import { TimeField, useTimeField } from "@/components/TimeField.tsx"
import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { FOCUS_RING } from "@/components/ui/focus-ring.ts"
import { fill } from "@/i18n/index.ts"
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
import { reportOperationFailure } from "@/state/operationError.tsx"
import { useOpenTsunami } from "@/tsunami/open.ts"
import { cn } from "cn"
import { TopBarFrame } from "./AppShell.tsx"
import { MonitorControl } from "./MonitorControl.tsx"
import {
  LiveRoleChip,
  ReviewActions,
  ReviewRoleChip,
  ScopeChip,
} from "./ReviewDesk.tsx"
import { SourceControl } from "./SourceControl.tsx"

/**
 * The window's top bar, in the field order both windows share
 * (`TopBarFrame`). Live: `即時`, the source, the monitor, `跳到時間 ⌘G`,
 * then `開啟審閱台`. Review desk: `審閱 #1 ML 3.4 ● 未儲存`, the data
 * scope, `跳到時間 ⌘G`, then `⟲ ⟳ │ 儲存 ⌘S`. Both show `⚠ n` before
 * their actions while problems are unread, and end with the log and
 * Settings.
 */
export function TopBar() {
  const mode = useAppMode()
  return mode === "manual" ? <ReviewTopBar /> : <LiveTopBar />
}

function LiveTopBar() {
  const { t } = useLocale()
  const engine = useEngine()
  return (
    <TopBarFrame
      brand={<Brand />}
      role={<LiveRoleChip />}
      notice={<RestartUpdate />}
      data={<SourceControl />}
      monitor={<MonitorControl />}
      time={<GotoTime />}
      problems={<ProblemCount />}
      actions={
        // The monitor wall's primary action: solid accent, one step larger
        // than the other top-bar controls (docs/DESIGN.md,
        // "Decisions to keep").
        <Button
          data-ui="control"
          data-open-manual-window
          variant="default"
          className="h-[min(calc(var(--control-h)+4px),34px)] shrink-0 gap-1.5 px-3 font-medium"
          title={t("live.shell.open_review_tip")}
          onClick={() => {
            void engine
              .openManualWindow()
              .catch((error: unknown) =>
                reportOperationFailure("open_window", error)
              )
          }}
        >
          <SquareArrowOutUpRightIcon className="size-3.5" />
          {t("live.shell.open_review")}
        </Button>
      }
      tools={<WindowTools />}
    />
  )
}

function ReviewTopBar() {
  return (
    <TopBarFrame
      brand={<Brand />}
      role={<ReviewRoleChip />}
      notice={<RestartUpdate />}
      data={<ScopeChip />}
      time={<GotoTime />}
      problems={<ProblemCount />}
      actions={<ReviewActions />}
      tools={<WindowTools />}
    />
  )
}

/** Logo, wordmark and version. */
function Brand() {
  const version = useSessionSelector((state) => state.version)
  const ver = version ? versionLabel(version) : ""
  return (
    <>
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
    </>
  )
}

/** `重啟更新 {version}` once an update is staged. */
function RestartUpdate() {
  const { t } = useLocale()
  const { stagedVersion, restartToUpdate } = useAppUpdater()
  if (!stagedVersion) {
    return null
  }
  return (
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
  )
}

/**
 * `⚠ n`: the problems this window's engine reported since its log was last
 * opened from here (`unreadCount` of the monotonic `problemCount`), the
 * count the log button's dot stands for. A click opens the log, which
 * marks them seen. Nothing while none are unread.
 */
function ProblemCount() {
  const { t } = useLocale()
  const actions = useActions()
  const engine = useEngine()
  const problems = useSessionSelector((state) => state.problemCount)
  const logSeen = useWorkspace((state) => state.logSeen)
  const unread = unreadCount(problems, logSeen)
  if (unread <= 0) {
    return null
  }
  const label = fill(t("top.problems"), { n: String(unread) })
  return (
    <button
      type="button"
      tabIndex={0}
      data-ui="control"
      data-top-problems={unread}
      aria-label={label}
      title={label}
      className={cn(
        "flex h-[24px] shrink-0 cursor-pointer items-center gap-1 rounded-[3px] px-1.5 font-mono text-ui-sm text-danger transition-colors outline-none hover:bg-raised",
        FOCUS_RING
      )}
      onClick={() => {
        actions.setLogSeen(problems)
        void engine.openLogWindow().catch(() => undefined)
      }}
    >
      <TriangleAlertIcon aria-hidden="true" className="size-3.5" />
      {unread}
    </button>
  )
}

/** The log window (a dot while problems are unread) and Settings (`⌘,`). */
function WindowTools() {
  const { t } = useLocale()
  const actions = useActions()
  const engine = useEngine()
  const openTsunami = useOpenTsunami()
  const problems = useSessionSelector((state) => state.problemCount)
  const logSeen = useWorkspace((state) => state.logSeen)
  const unreadLogs = unreadCount(problems, logSeen)
  const keybindings = useKeybindings()
  const settingsShortcut = formatBinding(
    "global.settings",
    isMac(),
    keybindings
  )
  return (
    <>
      <Button
        data-ui="control"
        data-open="tsunami"
        size="icon"
        variant="ghost"
        aria-label={t("tsunami.title")}
        title={t("tsunami.open")}
        onClick={() => openTsunami()}
      >
        <WavesIcon className="size-3.5" />
      </Button>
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
          void engine
            .openLogWindow()
            .catch((error: unknown) =>
              reportOperationFailure("open_window", error)
            )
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
    </>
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
        className={cn(
          "inline-flex h-[24px] shrink-0 items-center gap-1.5 rounded-[3px] border border-input bg-transparent px-2 text-ui-sm font-medium text-foreground transition-colors outline-none hover:bg-raised focus-visible:border-accent",
          FOCUS_RING
        )}
      >
        <CalendarClockIcon className="size-3.5 text-muted-foreground" />
        <span>{t("top.goto")}</span>
        <span className="font-mono text-micro text-muted-foreground">
          {shortcutHint}
        </span>
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Positioner className="z-50" align="end" sideOffset={4}>
          <Popover.Popup
            data-overlay="popover"
            data-time-picker
            initialFocus={inputRef}
            className="w-72 rounded-[3px] border bg-panel p-2.5 text-ui text-foreground shadow-[0_8px_24px_rgb(0_0_0/0.35)] outline-none"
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
      <p className="mb-2 text-ui-sm font-medium text-foreground">
        {t("top.goto")}
      </p>
      {loadedRange && minParts && maxParts ? (
        <div className="mb-2.5 rounded-[2px] border bg-raised/50 px-2 py-1.5">
          <p className="text-micro text-muted-foreground">
            {t("top.goto_range")}
          </p>
          <p className="mt-0.5 font-mono text-micro text-foreground">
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
              className="h-[calc(var(--control-h)-2px)] flex-1 text-micro"
              onClick={() => jumpTo(loadedRange.t0)}
            >
              {t("top.goto_start")}
            </Button>
            <Button
              data-ui="control"
              data-time-jump="mid"
              size="xs"
              variant="ghost"
              className="h-[calc(var(--control-h)-2px)] flex-1 text-micro"
              onClick={() => jumpTo((loadedRange.t0 + loadedRange.t1) / 2)}
            >
              {t("top.goto_mid")}
            </Button>
            <Button
              data-ui="control"
              data-time-jump="end"
              size="xs"
              variant="ghost"
              className="h-[calc(var(--control-h)-2px)] flex-1 text-micro"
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
