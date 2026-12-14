import { useCallback, useEffect, useRef, useState } from "react"
import { Menu } from "@base-ui/react/menu"
import { Popover } from "@base-ui/react/popover"
import {
  ArrowUpCircleIcon,
  CalendarClockIcon,
  ChevronDownIcon,
  DownloadIcon,
  FilePlus2Icon,
  FileUpIcon,
  FolderOpenIcon,
  HistoryIcon,
  ScrollTextIcon,
  SettingsIcon,
  SlidersHorizontalIcon,
} from "lucide-react"

import { NekoLogo } from "@/components/NekoLogo.tsx"
import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import {
  historySourcesOf,
  protocolLabel,
  readSources,
  type DataSourceConfig,
} from "@/engine/sources.ts"
import { fill } from "@/i18n/index.ts"
import { monitorActive } from "@/monitor/format.ts"
import { formatBinding, useKeybindings } from "@/state/keybindings.ts"
import { isMac } from "@/state/keys.ts"
import {
  useActions,
  useAppMode,
  useEngine,
  useEngineNow,
  useKeyRegistry,
  useLocale,
  useSessionSelector,
  useWorkspace,
} from "@/state/provider.tsx"
import { unreadCount } from "@/state/readout.ts"
import {
  dateTimeLocalToEpoch,
  dateTimePartsToEpoch,
  epochToDateTimeLocal,
  epochToDateTimeParts,
} from "@/state/timeparse.ts"
import { useAppUpdater, versionLabel } from "@/state/updater.ts"
import { cn } from "cn"
import { MENU_ITEM, MENU_POPUP, MENU_POSITIONER } from "./menu.ts"
import { MonitorControl } from "./MonitorControl.tsx"

/** Wordmark, mode controls, manual time picker, log and Settings. */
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
  const problems = useSessionSelector((state) => state.problems.length)
  const logSeen = useWorkspace((state) => state.logSeen)
  const unreadLogs = unreadCount(problems, logSeen)
  const { stagedVersion, restartToUpdate } = useAppUpdater()
  const keybindings = useKeybindings()
  const settingsShortcut = formatBinding("global.settings", isMac(), keybindings)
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
      {mode === "manual" ? <TimePickerField /> : null}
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

/** LED, source name(s) and link state; the menu controls each enabled source individually and opens source settings. */
function SourceControl() {
  const { t } = useLocale()
  const actions = useActions()
  const phase = useSessionSelector((state) => state.phase)
  const source = useSessionSelector((state) => state.source)
  const detail = useSessionSelector((state) => state.detail)
  const sources = useSessionSelector((state) => state.sources)
  const engine = useEngine()
  const [configured, setConfigured] = useState<DataSourceConfig[]>(() =>
    readSources()
  )
  const up =
    phase === "connected" || phase === "connecting" || phase === "reconnecting"
  const failed = phase === "error"
  const state =
    phase === "error"
      ? fill(t("source.error"), { detail: detail || "—" })
      : t(`source.${phase}`) === `source.${phase}`
        ? phase
        : t(`source.${phase}`)

  const liveById = new Map(sources.map((s) => [s.id, s]))
  const enabledConfigured = configured.filter((s) => s.enabled)
  const configuredIds = new Set(enabledConfigured.map((s) => s.id))
  const menuRows = [
    ...enabledConfigured.map((cfg) => ({
      id: cfg.id,
      name: cfg.name,
      protocol: cfg.protocol,
      cfg,
      live: liveById.get(cfg.id),
    })),
    ...sources
      .filter((s) => !configuredIds.has(s.id))
      .map((live) => ({
        id: live.id,
        name: live.name,
        protocol: live.protocol,
        cfg: null as DataSourceConfig | null,
        live,
      })),
  ]

  function isRowActive(live?: (typeof sources)[number]): boolean {
    return live !== undefined && live.phase !== "disconnected"
  }

  function toggleOneSource(id: string, connect: boolean) {
    const latest = readSources()
    setConfigured(latest)
    const activeIds = new Set(
      sources.filter((s) => s.phase !== "disconnected").map((s) => s.id)
    )
    if (connect) {
      activeIds.add(id)
    } else {
      activeIds.delete(id)
    }
    const next = latest.filter((s) => s.enabled && activeIds.has(s.id))
    if (next.length === 0) {
      void engine.disconnect().catch(() => undefined)
    } else {
      void engine.connectSources(next, false).catch(() => undefined)
    }
  }

  const hasActive = menuRows.some((row) => isRowActive(row.live))
  const hasDisconnected = enabledConfigured.some(
    (cfg) => !isRowActive(liveById.get(cfg.id))
  )

  return (
    <Menu.Root
      onOpenChange={(open) => {
        if (open) {
          setConfigured(readSources())
        }
      }}
    >
      <Menu.Trigger
        data-ui="control"
        data-source-control
        data-phase={phase}
        className="flex h-[22px] min-w-0 items-center gap-1.5 rounded-[3px] px-1.5 hover:bg-raised"
      >
        <span
          data-led="source"
          data-state={phase === "connected" ? "live" : failed ? "error" : "off"}
          className={cn(
            "size-1.5 shrink-0 rounded-full",
            phase === "connected"
              ? "bg-live"
              : failed
                ? "bg-danger"
                : up
                  ? "animate-pulse bg-accent"
                  : "bg-dim"
          )}
        />
        <span data-source className="max-w-36 truncate font-mono">
          {source || "—"}
        </span>
        <span
          data-source-state
          className={cn(
            "max-w-72 truncate",
            failed ? "text-danger" : "text-muted-foreground"
          )}
        >
          {state}
        </span>
        <ChevronDownIcon className="size-3 shrink-0 text-muted-foreground" />
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner
          className={MENU_POSITIONER}
          align="start"
          sideOffset={4}
        >
          <Menu.Popup className={cn(MENU_POPUP, "min-w-72 max-w-[26rem]")}>
            {menuRows.length > 0 ? (
              <div className="flex flex-col gap-1 px-2 py-1">
                {menuRows.map((row) => {
                  const active = isRowActive(row.live)
                  const rowPhase = row.live?.phase ?? "disconnected"
                  return (
                    <div
                      key={row.id}
                      data-topbar-source={row.id}
                      className="flex items-center gap-1.5 text-[11px]"
                    >
                      <span
                        className={cn(
                          "size-1.5 shrink-0 rounded-full",
                          rowPhase === "connected"
                            ? "bg-live"
                            : rowPhase === "error"
                              ? "bg-danger"
                              : rowPhase === "disconnected"
                                ? "bg-dim"
                                : "bg-accent"
                        )}
                      />
                      <span
                        className={cn(
                          "truncate font-medium",
                          !active && "text-muted-foreground"
                        )}
                      >
                        {row.name}
                      </span>
                      <span className="shrink-0 rounded-[2px] border px-1 font-mono text-[9px] text-muted-foreground">
                        {protocolLabel(row.protocol)}
                      </span>
                      <span className="ml-auto shrink-0 font-mono text-[10px] text-muted-foreground">
                        {active && row.live
                          ? row.live.channels > 0
                            ? fill(t("sources.channel_count"), {
                                n: String(row.live.channels),
                              })
                            : row.live.detail || row.live.phase
                          : t("source.disconnected")}
                      </span>
                      {row.cfg || active ? (
                        <button
                          type="button"
                          data-ui="control"
                          data-topbar-source-action={row.id}
                          onClick={() => toggleOneSource(row.id, !active)}
                          className={cn(
                            "shrink-0 cursor-pointer rounded-[2px] border px-1.5 py-0.5 text-[10px] leading-none transition-colors",
                            active
                              ? "border-border/80 text-muted-foreground hover:border-danger/60 hover:bg-danger/10 hover:text-danger"
                              : "border-live/50 bg-live/10 text-live hover:bg-live/20"
                          )}
                        >
                          {active
                            ? t("sources.disconnect_one")
                            : t("action.connect")}
                        </button>
                      ) : null}
                    </div>
                  )
                })}
              </div>
            ) : (
              <div className="px-2 py-1 text-[11px] break-words text-muted-foreground">
                {detail || source || "—"}
              </div>
            )}
            <Menu.Separator className="my-1 h-px bg-border" />
            {hasDisconnected ? (
              <Menu.Item
                data-menu="connect"
                className={MENU_ITEM}
                onClick={() => {
                  const latest = readSources()
                  setConfigured(latest)
                  const enabled = latest.filter((s) => s.enabled)
                  if (enabled.length > 0) {
                    void engine
                      .connectSources(enabled, false)
                      .catch(() => undefined)
                  } else {
                    actions.openModal({ kind: "settings", tab: "sources" })
                  }
                }}
              >
                {menuRows.length > 1
                  ? t("sources.connect_all")
                  : t("action.connect")}
              </Menu.Item>
            ) : null}
            {hasActive ? (
              <Menu.Item
                data-menu="disconnect"
                className={MENU_ITEM}
                onClick={() => {
                  void engine.disconnect().catch(() => undefined)
                }}
              >
                {menuRows.length > 1
                  ? t("sources.disconnect_all")
                  : t("action.disconnect")}
              </Menu.Item>
            ) : null}
            {!hasActive && !hasDisconnected ? (
              <Menu.Item
                data-menu="connect"
                className={MENU_ITEM}
                onClick={() =>
                  actions.openModal({ kind: "settings", tab: "sources" })
                }
              >
                {t("action.connect")}
              </Menu.Item>
            ) : null}
            <Menu.Item
              data-menu="manage-sources"
              className={MENU_ITEM}
              onClick={() =>
                actions.openModal({ kind: "settings", tab: "sources" })
              }
            >
              {t("sources.manage")}
            </Menu.Item>
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  )
}

/** `⌘G` (Manual mode): foolproof date & time picker popover to jump the wave window. */
function TimePickerField() {
  const { t } = useLocale()
  const actions = useActions()
  const now = useEngineNow()
  const keys = useKeyRegistry()
  const { zone, offsetSeconds } = useTimeZone()
  const waveWindow = useWorkspace((state) => state.window)
  const mseed = useSessionSelector((state) => state.mseed)
  const history = useSessionSelector((state) => state.history)
  const [open, setOpen] = useState(false)
  const [date, setDate] = useState("")
  const [time, setTime] = useState("")
  const timeRef = useRef<HTMLInputElement>(null)
  const mac = isMac()
  const keybindings = useKeybindings()
  const tzLabel = zone === "utc" ? "UTC" : "UTC+8"

  const loadedRange =
    mseed && Number.isFinite(mseed.t0) && Number.isFinite(mseed.t1) && mseed.t1 > mseed.t0
      ? { t0: mseed.t0, t1: mseed.t1 }
      : history?.state === "ready" &&
          history.t0 !== null &&
          history.t1 !== null &&
          history.t1 > history.t0
        ? { t0: history.t0, t1: history.t1 }
        : null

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
        <Popover.Positioner
          className="z-50"
          align="end"
          sideOffset={4}
        >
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

const HISTORY_SPANS = [
  { secs: 300, key: "history.span_5m" },
  { secs: 600, key: "history.span_10m" },
  { secs: 1800, key: "history.span_30m" },
  { secs: 3600, key: "history.span_1h" },
  { secs: 7200, key: "history.span_2h" },
] as const

interface InjectedWindowParams {
  mode?: string | null
  tab?: string | null
  t0?: number | null
  t1?: number | null
}

function readInitialManualParams(): {
  tab: "history" | "file"
  t0: number | null
  t1: number | null
} {
  if (typeof window === "undefined") {
    return { tab: "history", t0: null, t1: null }
  }
  const injected = (
    window as Window & { __QN_WINDOW_PARAMS__?: InjectedWindowParams }
  ).__QN_WINDOW_PARAMS__
  const params = new URLSearchParams(window.location.search)
  const modeParam = injected?.mode ?? params.get("mode")
  const tabParam = injected?.tab ?? params.get("tab")
  const tab: "history" | "file" =
    tabParam === "file" || modeParam === "file" ? "file" : "history"
  const rawT0 =
    typeof injected?.t0 === "number" ? injected.t0 : Number(params.get("t0"))
  const rawT1 =
    typeof injected?.t1 === "number" ? injected.t1 : Number(params.get("t1"))
  const validRange =
    Number.isFinite(rawT0) && Number.isFinite(rawT1) && rawT1 > rawT0
  return {
    tab,
    t0: validRange ? rawT0 : null,
    t1: validRange ? rawT1 : null,
  }
}

/** Unified Manual mode top bar: toggle between 歷史查詢 (FDSN/WaveServer) and 匯入檔案 (MiniSEED/SAC/TXT). */
function ManualSourceBar() {
  const { t } = useLocale()
  const engine = useEngine()
  const mseed = useSessionSelector((state) => state.mseed)
  const [initial] = useState(readInitialManualParams)
  const [sourceTab, setSourceTab] = useState<"history" | "file">(initial.tab)

  useEffect(() => {
    if (mseed !== null) {
      setSourceTab("file")
    }
  }, [mseed])

  return (
    <div className="flex min-w-0 items-center gap-2">
      <div
        role="tablist"
        className="flex shrink-0 items-center rounded-[3px] border bg-raised/60 p-px"
      >
        <button
          type="button"
          role="tab"
          aria-selected={sourceTab === "history"}
          data-ui="control"
          data-manual-source="history"
          className={cn(
            "inline-flex h-5 items-center gap-1 rounded-[2px] px-2 text-[11px] font-medium transition-colors",
            sourceTab === "history"
              ? "bg-panel text-foreground shadow-xs"
              : "text-muted-foreground hover:text-foreground"
          )}
          onClick={() => setSourceTab("history")}
        >
          <HistoryIcon className="size-3" />
          <span>{t("mode.history")}</span>
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={sourceTab === "file"}
          data-ui="control"
          data-manual-source="file"
          className={cn(
            "inline-flex h-5 items-center gap-1 rounded-[2px] px-2 text-[11px] font-medium transition-colors",
            sourceTab === "file"
              ? "bg-panel text-foreground shadow-xs"
              : "text-muted-foreground hover:text-foreground"
          )}
          onClick={() => setSourceTab("file")}
        >
          <FolderOpenIcon className="size-3" />
          <span>{t("mode.file")}</span>
        </button>
      </div>
      {sourceTab === "history" ? (
        <HistoryQueryBar initialT0={initial.t0} initialT1={initial.t1} />
      ) : (
        <div className="flex min-w-0 items-center gap-1.5">
          <Button
            data-ui="control"
            data-import-mseed
            size="xs"
            variant={mseed ? "outline" : "default"}
            className="shrink-0 gap-1"
            title={t("file.import_tip")}
            onClick={() => {
              void engine.pickMseedFiles(false).catch(() => undefined)
            }}
          >
            <FileUpIcon className="size-3" />
            {t("file.import")}
          </Button>
          {mseed ? (
            <>
              <Button
                data-ui="control"
                data-append-mseed
                size="xs"
                variant="ghost"
                className="shrink-0 gap-1"
                title={t("file.append_tip")}
                onClick={() => {
                  void engine.pickMseedFiles(true).catch(() => undefined)
                }}
              >
                <FilePlus2Icon className="size-3" />
                {t("file.append")}
              </Button>
              <span
                data-ui="label"
                data-mseed-summary
                className="min-w-0 truncate font-mono text-[11px] text-muted-foreground"
                title={mseed.files.join(", ")}
              >
                {fill(t("file.loaded_summary"), {
                  files: String(mseed.files.length),
                  channels: String(mseed.channels.length),
                })}
              </span>
            </>
          ) : null}
        </div>
      )}
    </div>
  )
}

/** History-mode query bar: source + start time + duration -> fetch 3-C waveforms from FDSN / WaveServer. */
function HistoryQueryBar({
  initialT0,
  initialT1,
}: {
  initialT0: number | null
  initialT1: number | null
}) {
  const { t } = useLocale()
  const { zone, offsetSeconds } = useTimeZone()
  const engine = useEngine()
  const now = useEngineNow()
  const history = useSessionSelector((state) => state.history)
  const historySources = historySourcesOf(readSources())
  const [sourceId, setSourceId] = useState<string>(
    () => historySources[0]?.id ?? ""
  )
  const selectedSource =
    historySources.find((s) => s.id === sourceId) ?? historySources[0]
  const [spanS, setSpanS] = useState<number>(() => {
    if (initialT0 !== null && initialT1 !== null) {
      const diff = Math.round(initialT1 - initialT0)
      const nearest = HISTORY_SPANS.find((s) => s.secs >= diff)
      return nearest ? nearest.secs : HISTORY_SPANS[HISTORY_SPANS.length - 1].secs
    }
    return 600
  })
  const [startValue, setStartValue] = useState<string>(() =>
    epochToDateTimeLocal(
      initialT0 !== null ? initialT0 : Math.floor(now()) - 690,
      offsetSeconds
    )
  )
  const loading = history?.state === "loading"
  const autoFetched = useRef(false)

  // If opened from Auto mode with a specific [t0, t1] window, fetch it automatically once.
  useEffect(() => {
    if (autoFetched.current || initialT0 === null || initialT1 === null) {
      return
    }
    autoFetched.current = true
    void engine
      .fetchHistory(initialT0, initialT1, {
        fdsnUrl: selectedSource?.endpoint,
        protocol: selectedSource?.protocol,
        filter: selectedSource?.filter || undefined,
      })
      .catch(() => undefined)
  }, [
    engine,
    initialT0,
    initialT1,
    selectedSource?.endpoint,
    selectedSource?.filter,
    selectedSource?.protocol,
  ])

  useEffect(() => {
    if (history?.t0 !== null && history?.t0 !== undefined) {
      setStartValue(epochToDateTimeLocal(history.t0, offsetSeconds))
      if (history.t1 !== null && history.t1 > history.t0) {
        const diff = Math.round(history.t1 - history.t0)
        if (HISTORY_SPANS.some((s) => s.secs === diff)) {
          setSpanS(diff)
        }
      }
    }
  }, [history?.t0, history?.t1, offsetSeconds])

  const clock = Math.floor(now())
  const parsedStart = dateTimeLocalToEpoch(startValue, offsetSeconds)
  const invalidStart = parsedStart === null || parsedStart >= clock
  const maxStart = epochToDateTimeLocal(clock, offsetSeconds)
  const tzLabel = zone === "utc" ? "UTC" : "UTC+8"

  function submit() {
    const nowS = Math.floor(now())
    const parsed = dateTimeLocalToEpoch(startValue, offsetSeconds)
    if (parsed === null || !Number.isFinite(parsed) || parsed >= nowS) {
      return
    }
    const t0 = parsed
    const t1 = Math.min(nowS, t0 + spanS)
    if (t1 <= t0) {
      return
    }
    void engine
      .fetchHistory(t0, t1, {
        fdsnUrl: selectedSource?.endpoint,
        protocol: selectedSource?.protocol,
        filter: selectedSource?.filter || undefined,
      })
      .catch(() => undefined)
  }

  return (
    <div className="flex min-w-0 items-center gap-1.5">
      {historySources.length > 1 ? (
        <select
          data-ui="control"
          data-history-source
          aria-label={t("settings.cat_sources")}
          value={selectedSource?.id ?? ""}
          onChange={(ev) => setSourceId(ev.target.value)}
          className="h-[26px] max-w-44 rounded-[3px] border border-input bg-panel px-2 text-[12px] text-foreground outline-none focus-visible:border-accent"
        >
          {historySources.map((src) => (
            <option key={src.id} value={src.id}>
              {src.name}
            </option>
          ))}
        </select>
      ) : null}
      <input
        type="datetime-local"
        step={1}
        data-ui="control"
        data-history-start
        aria-label={t("history.start_time")}
        aria-invalid={invalidStart}
        title={`${t("history.start_time")} (${tzLabel})`}
        value={startValue}
        max={maxStart}
        className={cn(
          "h-[26px] rounded-[3px] border bg-background px-1.5 font-mono text-[11px] text-foreground outline-none focus-visible:border-accent",
          invalidStart ? "border-danger" : "border-input"
        )}
        onChange={(ev) => setStartValue(ev.target.value)}
        onKeyDown={(ev) => {
          if (ev.key === "Enter") {
            ev.preventDefault()
            submit()
          }
        }}
      />
      <select
        data-ui="control"
        data-history-span
        aria-label={t("history.duration")}
        value={spanS}
        onChange={(ev) => setSpanS(Number(ev.target.value))}
        className="h-[26px] rounded-[3px] border border-input bg-panel px-2 text-[12px] text-foreground outline-none focus-visible:border-accent"
      >
        {HISTORY_SPANS.map((opt) => (
          <option key={opt.secs} value={opt.secs}>
            {t(opt.key)}
          </option>
        ))}
      </select>
      <Button
        data-ui="control"
        data-history-fetch
        size="sm"
        variant={history?.state === "ready" ? "outline" : "default"}
        disabled={loading || invalidStart}
        className="h-[26px] shrink-0 gap-1.5 px-2.5 text-[12px] font-medium"
        onClick={submit}
      >
        {loading ? (
          <Spinner className="size-3.5" />
        ) : (
          <DownloadIcon className="size-3.5" />
        )}
        {loading ? t("history.loading_short") : t("history.fetch")}
      </Button>
      {history?.state === "ready" ? (
        <span
          data-ui="label"
          data-history-summary
          className="min-w-0 truncate font-mono text-[11px] text-muted-foreground"
        >
          {fill(t("history.loaded_summary"), {
            channels: String(history.channels.length),
          })}
        </span>
      ) : history?.state === "error" && history.error ? (
        <span
          data-ui="label"
          data-history-error
          className="min-w-0 truncate text-[11px] text-danger"
          title={history.error}
        >
          {history.error}
        </span>
      ) : null}
    </div>
  )
}
