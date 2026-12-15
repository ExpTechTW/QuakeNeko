import { useCallback, useEffect, useMemo, useRef, useState } from "react"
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
  ListIcon,
  MapIcon,
  RadioIcon,
  RefreshCwIcon,
  ScrollTextIcon,
  SettingsIcon,
  SlidersHorizontalIcon,
} from "lucide-react"

import { NekoLogo } from "@/components/NekoLogo.tsx"
import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type {
  GlobalStationEntry,
  HistoryFetchTarget,
  HistoryReportView,
  HistorySourceCatalog,
  Station,
} from "@/engine/client.ts"
import { reportToEngine } from "@/engine/report.ts"
import {
  historyFallbacksOf,
  historySourcesOf,
  protocolLabel,
  readSources,
  type DataSourceConfig,
  type HistorySourceOption,
} from "@/engine/sources.ts"
import { fill } from "@/i18n/index.ts"
import {
  historyReportRows,
  historyReportSummary,
  historyReportTitle,
} from "@/shell/historyReport.ts"
import { historyProgressDisplay } from "@/shell/job.ts"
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
  dateTimePartsToEpoch,
  epochToDateTimeParts,
} from "@/state/timeparse.ts"
import { useAppUpdater, versionLabel } from "@/state/updater.ts"
import { cn } from "cn"
import { HistoryStationMap } from "./HistoryStationMap.tsx"
import { HISTORY_SPANS, HistoryTimePicker } from "./HistoryTimePicker.tsx"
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
      protocol:
        cfg.protocol === "seedlink" &&
        !cfg.use_seedlink &&
        cfg.use_fdsn &&
        cfg.fdsn.trim() !== ""
          ? ("fdsn" as const)
          : cfg.protocol,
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
          <Menu.Popup
            className={cn(
              MENU_POPUP,
              "min-w-72 max-w-[24rem] overflow-hidden"
            )}
          >
            {menuRows.length > 0 ? (
              <div className="flex flex-col gap-1.5 px-2 py-1">
                {menuRows.map((row) => {
                  const active = isRowActive(row.live)
                  const rowPhase = row.live?.phase ?? "disconnected"
                  const subStations =
                    row.live?.streams && row.live.streams.length > 0
                      ? new Set(
                          row.live.streams.map((s) => {
                            const [net = "", sta = ""] = s.split(".")
                            return `${net}.${sta}`
                          })
                        ).size
                      : 0
                  const statusLabel =
                    active && row.live
                      ? row.live.channels > 0
                        ? subStations > 0
                          ? fill(t("sources.subscribed_summary"), {
                              stations: String(subStations),
                              channels: String(row.live.channels),
                            })
                          : fill(t("sources.channel_count"), {
                              n: String(row.live.channels),
                            })
                        : rowPhase === "connecting"
                          ? t("source.connecting")
                          : rowPhase === "reconnecting"
                            ? t("source.reconnecting")
                            : rowPhase === "connected"
                              ? t("source.connected")
                              : rowPhase === "error"
                                ? t("monitor.state_error")
                                : rowPhase
                      : t("source.disconnected")
                  const rowDetail =
                    active && row.live && row.live.channels === 0
                      ? row.live.detail.trim()
                      : ""
                  return (
                    <div
                      key={row.id}
                      data-topbar-source={row.id}
                      className="flex min-w-0 flex-col gap-0.5"
                    >
                      <div className="flex min-w-0 items-center gap-1.5 text-[11px]">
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
                            "min-w-0 truncate font-medium",
                            !active && "text-muted-foreground"
                          )}
                        >
                          {row.name}
                        </span>
                        <span className="shrink-0 rounded-[2px] border px-1 font-mono text-[9px] text-muted-foreground">
                          {protocolLabel(row.protocol)}
                        </span>
                        <span
                          className={cn(
                            "ml-auto shrink-0 font-mono text-[10px]",
                            rowPhase === "error"
                              ? "text-danger"
                              : "text-muted-foreground"
                          )}
                        >
                          {statusLabel}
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
                      {rowDetail ? (
                        <p
                          title={rowDetail}
                          className={cn(
                            "line-clamp-2 pl-3 font-mono text-[10px] leading-snug break-all",
                            rowPhase === "error"
                              ? "text-danger/90"
                              : "text-muted-foreground"
                          )}
                        >
                          {rowDetail}
                        </p>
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

  const loaded =
    mseed && Number.isFinite(mseed.t0) && Number.isFinite(mseed.t1) && mseed.t1 > mseed.t0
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
          {mseed ? (
            <>
              <Button
                data-ui="control"
                data-append-mseed
                size="xs"
                variant="outline"
                className="shrink-0 gap-1"
                title={t("file.append_tip")}
                onClick={() => {
                  void engine.pickMseedFiles(true).catch((error: unknown) => {
                    reportToEngine("error", `pickMseedFiles: ${String(error)}`)
                  })
                }}
              >
                <FilePlus2Icon className="size-3" />
                {t("file.append")}
              </Button>
              <Button
                data-ui="control"
                data-import-mseed
                size="xs"
                variant="ghost"
                className="shrink-0 gap-1 text-muted-foreground hover:text-foreground"
                title={t("file.replace_tip")}
                onClick={() => {
                  void engine.pickMseedFiles(false).catch((error: unknown) => {
                    reportToEngine("error", `pickMseedFiles: ${String(error)}`)
                  })
                }}
              >
                <FileUpIcon className="size-3" />
                {t("file.replace")}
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
          ) : (
            <Button
              data-ui="control"
              data-import-mseed
              size="xs"
              variant="default"
              className="shrink-0 gap-1"
              title={t("file.import_tip")}
              onClick={() => {
                void engine.pickMseedFiles(false).catch(() => undefined)
              }}
            >
              <FileUpIcon className="size-3" />
              {t("file.import")}
            </Button>
          )}
        </div>
      )}
    </div>
  )
}

const HISTORY_SELECTION_KEY = "qn.history.selection.v1"

function readHistorySelection(): string[] | null {
  try {
    const raw = localStorage.getItem(HISTORY_SELECTION_KEY)
    if (!raw) {
      return null
    }
    const parsed: unknown = JSON.parse(raw)
    return Array.isArray(parsed)
      ? parsed.filter((v): v is string => typeof v === "string")
      : null
  } catch {
    return null
  }
}

function writeHistorySelection(keys: string[]): void {
  try {
    localStorage.setItem(HISTORY_SELECTION_KEY, JSON.stringify(keys))
  } catch {
    // Ignore storage quota / private-mode errors.
  }
}

function stationCodeOf(st: Station): string {
  return `${st.id.net}.${st.id.sta}`
}

function historyStationKey(sourceId: string, st: Station): string {
  return `${sourceId}|${stationCodeOf(st)}`
}

function stationChannelNslcs(st: Station): string[] {
  return st.channels.map(
    (ch) => `${st.id.net}.${st.id.sta}.${ch.loc}.${ch.cha}`
  )
}

function buildHistoryTargets(
  sources: readonly HistorySourceOption[],
  catalogs: ReadonlyMap<string, HistorySourceCatalog>,
  selected: ReadonlySet<string>
): HistoryFetchTarget[] {
  const targets: HistoryFetchTarget[] = []
  const claimedChannels = new Set<string>()
  for (const src of sources) {
    const cat = catalogs.get(src.id)
    const channels: string[] = []
    const inCatalog = new Set<string>()
    if (cat) {
      for (const st of cat.stations) {
        const code = stationCodeOf(st)
        inCatalog.add(code)
        if (!selected.has(historyStationKey(src.id, st))) {
          continue
        }
        for (const nslc of stationChannelNslcs(st)) {
          if (!claimedChannels.has(nslc)) {
            claimedChannels.add(nslc)
            channels.push(nslc)
          }
        }
      }
    }
    // Wildcard global-catalog station picks (`NET.STA.*.*`) are resolved by the
    // backend against FDSN station metadata for the requested `[t0, t1]` span.
    if (src.protocol === "fdsn") {
      const prefix = `${src.id}|`
      for (const key of selected) {
        if (!key.startsWith(prefix)) {
          continue
        }
        const code = key.slice(prefix.length)
        if (inCatalog.has(code) || !code.includes(".")) {
          continue
        }
        const wildcard = `${code}.*.*`
        if (!claimedChannels.has(wildcard)) {
          claimedChannels.add(wildcard)
          channels.push(wildcard)
        }
      }
    }
    if (channels.length > 0) {
      targets.push({
        id: src.id,
        name: src.name,
        protocol: src.protocol,
        endpoint: src.endpoint,
        filter: src.filter,
        channels,
      })
    }
  }
  return targets
}

/**
 * History-mode query bar (3-step time-first workflow):
 * 1. Pick start time & duration (`HistoryTimePicker`)
 * 2. Pick stations verified to have data in `[t0, t1]` (Map or List)
 * 3. Click Fetch
 */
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
  const [historySources, setHistorySources] = useState<HistorySourceOption[]>(
    () => historySourcesOf(readSources())
  )
  const [availableCatalogs, setAvailableCatalogs] = useState<
    Map<string, HistorySourceCatalog>
  >(() => new Map())
  const [listProbing, setListProbing] = useState(false)
  const [probeRefreshToken, setProbeRefreshToken] = useState(0)
  const [pickerOpen, setPickerOpen] = useState(false)
  const [pickerMode, setPickerMode] = useState<"list" | "map">(() => {
    try {
      return localStorage.getItem("qn.history.pickerMode.v2") === "list"
        ? "list"
        : "map"
    } catch {
      return "map"
    }
  })
  const [search, setSearch] = useState("")
  const [searchJumpTargets, setSearchJumpTargets] = useState<
    GlobalStationEntry[]
  >([])
  const [selectedKeys, setSelectedKeys] = useState<Set<string>>(
    () => new Set(readHistorySelection() ?? [])
  )
  const [spanS, setSpanS] = useState<number>(() => {
    if (initialT0 !== null && initialT1 !== null) {
      const diff = Math.round(initialT1 - initialT0)
      const nearest = HISTORY_SPANS.find((s) => s.secs >= diff)
      return nearest
        ? nearest.secs
        : HISTORY_SPANS[HISTORY_SPANS.length - 1].secs
    }
    return 600
  })
  const [startEpoch, setStartEpoch] = useState<number>(() =>
    initialT0 !== null
      ? Math.floor(initialT0)
      : Math.floor((now() - 900) / 10) * 10
  )
  const loading = history?.state === "loading"
  const autoFetched = useRef(false)

  const clock = Math.floor(now())
  const validStart = Number.isFinite(startEpoch) && startEpoch < clock
  const queryTimeRange = validStart
    ? {
        t0: startEpoch,
        t1: Math.min(clock, startEpoch + spanS),
      }
    : null
  const tzLabel = zone === "utc" ? "UTC" : "UTC+8"

  // Clear previously probed availability whenever the time window changes.
  useEffect(() => {
    setAvailableCatalogs((prev) => (prev.size === 0 ? prev : new Map()))
  }, [startEpoch, spanS])

  // Allow catalog rows in manual mode to populate the time window and open station selection.
  useEffect(() => {
    const onPickTime = (ev: Event) => {
      const detail = (ev as CustomEvent<{ t0?: number; t1?: number }>).detail
      if (
        !detail ||
        typeof detail.t0 !== "number" ||
        typeof detail.t1 !== "number" ||
        !Number.isFinite(detail.t0) ||
        !Number.isFinite(detail.t1) ||
        detail.t1 <= detail.t0
      ) {
        return
      }
      setStartEpoch(Math.floor(detail.t0))
      const diff = Math.round(detail.t1 - detail.t0)
      const nearest = HISTORY_SPANS.find((s) => s.secs >= diff)
      setSpanS(
        nearest ? nearest.secs : HISTORY_SPANS[HISTORY_SPANS.length - 1].secs
      )
      setPickerOpen(true)
    }
    window.addEventListener("qn:history-pick-time", onPickTime)
    return () => window.removeEventListener("qn:history-pick-time", onPickTime)
  }, [])

  // Global station search powers the map's "fly to station" jump chip.
  useEffect(() => {
    const trimmed = search.trim()
    if (!pickerOpen || trimmed.length < 2) {
      setSearchJumpTargets([])
      return
    }
    let cancelled = false
    const timer = window.setTimeout(() => {
      void engine
        .searchGlobalStations(trimmed, 12)
        .then((list) => {
          if (!cancelled) {
            setSearchJumpTargets(list)
          }
        })
        .catch(() => {
          if (!cancelled) {
            setSearchJumpTargets([])
          }
        })
    }, 120)
    return () => {
      cancelled = true
      window.clearTimeout(timer)
    }
  }, [engine, pickerOpen, search])

  const mergeProbedResults = useCallback((results: HistorySourceCatalog[]) => {
    setAvailableCatalogs((prev) => {
      // Nothing found keeps the same map, so an empty answer renders nothing.
      if (results.every((item) => item.stations.length === 0)) {
        return prev
      }
      const next = new Map(prev)
      for (const item of results) {
        if (item.stations.length === 0) {
          continue
        }
        const existing = next.get(item.id)
        const byCode = new Map<string, Station>()
        for (const st of existing?.stations ?? []) {
          byCode.set(stationCodeOf(st), st)
        }
        for (const st of item.stations) {
          byCode.set(stationCodeOf(st), st)
        }
        const list = [...byCode.values()].sort((a, b) =>
          stationCodeOf(a).localeCompare(stationCodeOf(b))
        )
        next.set(item.id, {
          id: item.id,
          stations: list,
          error: null,
        })
      }
      return next
    })
  }, [])

  // If the user opens the picker directly in List mode with no probed results
  // yet for this time window, probe the default Taiwan + Ryukyu region once.
  // The window is read here, not from `queryTimeRange` (a new object every
  // render): an empty answer re-renders, and must not probe again.
  useEffect(() => {
    if (
      !pickerOpen ||
      pickerMode !== "list" ||
      !validStart ||
      availableCatalogs.size > 0 ||
      historySources.length === 0
    ) {
      return
    }
    let cancelled = false
    setListProbing(true)
    void engine
      .probeHistoryRegion({
        sources: historySources,
        minLat: 19.0,
        maxLat: 27.5,
        minLon: 118.0,
        maxLon: 126.2,
        t0: startEpoch,
        t1: Math.min(Math.floor(now()), startEpoch + spanS),
      })
      .then((results) => {
        if (!cancelled) {
          mergeProbedResults(results)
        }
      })
      .catch(() => undefined)
      .finally(() => {
        if (!cancelled) {
          setListProbing(false)
        }
      })
    return () => {
      cancelled = true
    }
  }, [
    availableCatalogs.size,
    engine,
    historySources,
    mergeProbedResults,
    now,
    pickerMode,
    pickerOpen,
    probeRefreshToken,
    spanS,
    startEpoch,
    validStart,
  ])

  // Auto-fetch once when opened from Auto/Helicorder mode with a specific [t0, t1] window,
  // but ONLY if at least one station is selected; otherwise open the station picker first.
  useEffect(() => {
    if (autoFetched.current || initialT0 === null || initialT1 === null) {
      return
    }
    autoFetched.current = true
    const chosenTargets = buildHistoryTargets(
      historySources,
      availableCatalogs,
      selectedKeys
    )
    if (selectedKeys.size > 0 && chosenTargets.length > 0) {
      void engine
        .fetchHistory(initialT0, initialT1, {
          targets: chosenTargets,
          fallbacks: historyFallbacksOf(readSources()),
        })
        .catch(() => {})
    } else {
      setPickerOpen(true)
    }
  }, [
    availableCatalogs,
    engine,
    historySources,
    initialT0,
    initialT1,
    selectedKeys,
  ])

  useEffect(() => {
    if (history?.t0 !== null && history?.t0 !== undefined) {
      setStartEpoch(Math.floor(history.t0))
      if (history.t1 !== null && history.t1 > history.t0) {
        const diff = Math.round(history.t1 - history.t0)
        if (HISTORY_SPANS.some((s) => s.secs === diff)) {
          setSpanS(diff)
        }
      }
    }
  }, [history?.t0, history?.t1])

  function updateSelection(next: Set<string>) {
    setSelectedKeys(next)
    writeHistorySelection([...next])
  }

  function toggleStation(key: string) {
    const next = new Set(selectedKeys)
    if (next.has(key)) {
      next.delete(key)
    } else {
      next.add(key)
    }
    updateSelection(next)
  }

  function batchSelectKeys(keys: string[]) {
    if (keys.length === 0) {
      return
    }
    const next = new Set(selectedKeys)
    for (const k of keys) {
      next.add(k)
    }
    updateSelection(next)
  }

  function toggleSourceAll(sourceId: string, stations: Station[]) {
    const keys = stations.map((st) => historyStationKey(sourceId, st))
    const allChosen = keys.length > 0 && keys.every((k) => selectedKeys.has(k))
    const next = new Set(selectedKeys)
    for (const k of keys) {
      if (allChosen) {
        next.delete(k)
      } else {
        next.add(k)
      }
    }
    updateSelection(next)
  }

  function selectAllAvailable() {
    const next = new Set(selectedKeys)
    for (const src of historySources) {
      const cat = availableCatalogs.get(src.id)
      if (!cat) {
        continue
      }
      for (const st of cat.stations) {
        next.add(historyStationKey(src.id, st))
      }
    }
    updateSelection(next)
  }

  function clearAllStations() {
    updateSelection(new Set())
  }

  function switchPickerMode(next: "list" | "map") {
    setPickerMode(next)
    try {
      localStorage.setItem("qn.history.pickerMode.v2", next)
    } catch {
      // Ignore storage errors.
    }
  }

  const targets = buildHistoryTargets(
    historySources,
    availableCatalogs,
    selectedKeys
  )
  const selectedStationCount = selectedKeys.size
  const selectedSourceCount = targets.length

  function submit() {
    const nowS = Math.floor(now())
    if (!Number.isFinite(startEpoch) || startEpoch >= nowS) {
      return
    }
    const t0 = startEpoch
    const t1 = Math.min(nowS, t0 + spanS)
    if (t1 <= t0) {
      return
    }
    const chosenTargets = buildHistoryTargets(
      historySources,
      availableCatalogs,
      selectedKeys
    )
    if (selectedKeys.size === 0 || chosenTargets.length === 0) {
      setPickerOpen(true)
      return
    }
    void engine
      .fetchHistory(t0, t1, {
        targets: chosenTargets,
        fallbacks: historyFallbacksOf(readSources()),
      })
      .catch(() => undefined)
  }

  const query = search.trim().toLowerCase()

  return (
    <div className="flex min-w-0 items-center gap-1.5">
      <HistoryTimePicker
        startEpoch={startEpoch}
        spanS={spanS}
        nowS={clock}
        offsetSeconds={offsetSeconds}
        tzLabel={tzLabel}
        onChangeStart={setStartEpoch}
        onChangeSpan={setSpanS}
      />
      <Popover.Root
        open={pickerOpen}
        onOpenChange={(open) => {
          setPickerOpen(open)
          if (open) {
            const latest = historySourcesOf(readSources())
            if (
              latest.length !== historySources.length ||
              latest.some((s, i) => s.id !== historySources[i]?.id)
            ) {
              setHistorySources(latest)
            }
          }
        }}
      >
        <Popover.Trigger
          data-ui="control"
          data-history-stations-trigger
          className={cn(
            "inline-flex h-[26px] shrink-0 cursor-pointer items-center gap-1.5 rounded-[3px] border bg-panel px-2 text-[12px] transition-colors outline-none hover:bg-raised focus-visible:border-accent",
            selectedStationCount > 0
              ? "border-input text-foreground"
              : "border-accent/60 text-accent"
          )}
        >
          {listProbing ? (
            <Spinner className="size-3 text-muted-foreground" />
          ) : (
            <RadioIcon className="size-3 text-muted-foreground" />
          )}
          <span className="font-mono text-[11px]">
            {selectedStationCount > 0
              ? fill(t("history.stations_btn"), {
                  n: String(selectedStationCount),
                })
              : t("history.stations_none")}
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
              data-history-stations-popover
              data-picker-mode={pickerMode}
              className={cn(
                "flex max-h-[82vh] flex-col rounded-[4px] border bg-panel p-2.5 text-foreground shadow-lg outline-none transition-[width] duration-150",
                pickerMode === "map" ? "w-[min(44rem,92vw)]" : "w-[26rem]"
              )}
            >
              <div className="flex items-center gap-1.5">
                <div
                  role="group"
                  aria-label={t("history.picker_mode")}
                  className="inline-flex h-7 shrink-0 items-center rounded-[3px] border border-input bg-background p-0.5"
                >
                  <button
                    type="button"
                    data-ui="control"
                    data-history-picker-mode="map"
                    aria-pressed={pickerMode === "map"}
                    onClick={() => switchPickerMode("map")}
                    className={cn(
                      "inline-flex h-full cursor-pointer items-center gap-1 rounded-[2px] px-2 text-[11px] transition-colors",
                      pickerMode === "map"
                        ? "bg-accent/20 font-medium text-accent shadow-xs"
                        : "text-muted-foreground hover:text-foreground"
                    )}
                  >
                    <MapIcon className="size-3" />
                    <span>{t("history.picker_map")}</span>
                  </button>
                  <button
                    type="button"
                    data-ui="control"
                    data-history-picker-mode="list"
                    aria-pressed={pickerMode === "list"}
                    onClick={() => switchPickerMode("list")}
                    className={cn(
                      "inline-flex h-full cursor-pointer items-center gap-1 rounded-[2px] px-2 text-[11px] transition-colors",
                      pickerMode === "list"
                        ? "bg-raised font-medium text-foreground shadow-xs"
                        : "text-muted-foreground hover:text-foreground"
                    )}
                  >
                    <ListIcon className="size-3" />
                    <span>{t("history.picker_list")}</span>
                  </button>
                </div>
                <input
                  type="text"
                  data-ui="control"
                  data-history-stations-search
                  value={search}
                  placeholder={t("history.stations_search")}
                  onChange={(ev) => setSearch(ev.target.value)}
                  className="h-7 min-w-0 flex-1 rounded-[3px] border border-input bg-background px-2 text-[11px] text-foreground outline-none focus-visible:border-accent"
                />
                <Button
                  data-ui="control"
                  size="icon-xs"
                  variant="outline"
                  disabled={listProbing}
                  title={t("history.stations_refresh")}
                  onClick={() => {
                    const latest = historySourcesOf(readSources())
                    setHistorySources(latest)
                    setAvailableCatalogs(new Map())
                    setProbeRefreshToken((n) => n + 1)
                  }}
                >
                  {listProbing ? (
                    <Spinner className="size-3" />
                  ) : (
                    <RefreshCwIcon className="size-3" />
                  )}
                </Button>
                {pickerMode === "list" ? (
                  <Button
                    data-ui="control"
                    size="xs"
                    variant="ghost"
                    className="h-7 px-1.5 text-[11px]"
                    onClick={selectAllAvailable}
                  >
                    {t("history.stations_select_all")}
                  </Button>
                ) : null}
                <Button
                  data-ui="control"
                  size="xs"
                  variant="ghost"
                  className="h-7 px-1.5 text-[11px] text-muted-foreground"
                  onClick={clearAllStations}
                >
                  {t("history.stations_clear")}
                </Button>
              </div>

              {pickerMode === "map" ? (
                <HistoryStationMap
                  historySources={historySources}
                  availableCatalogs={availableCatalogs}
                  timeRange={queryTimeRange}
                  selectedKeys={selectedKeys}
                  search={search}
                  searchJumpTargets={searchJumpTargets}
                  probeRefreshToken={probeRefreshToken}
                  onToggleStation={toggleStation}
                  onBatchSelect={batchSelectKeys}
                  onProbedRegion={mergeProbedResults}
                />
              ) : (
                <div className="mt-2 flex min-h-0 flex-1 flex-col gap-2.5 overflow-y-auto pr-0.5">
                  {listProbing && availableCatalogs.size === 0 ? (
                    <div className="flex items-center gap-1.5 px-1 py-2 text-[11px] text-muted-foreground">
                      <Spinner className="size-3" />
                      <span>{t("history.map_scanning")}</span>
                    </div>
                  ) : (
                    historySources.map((src) => {
                      const cat = availableCatalogs.get(src.id)
                      const allStations = cat?.stations ?? []
                      const filtered =
                        query === ""
                          ? allStations
                          : allStations.filter((st) => {
                              const hay = `${src.name} ${st.id.net}.${st.id.sta} ${st.name} ${st.channels.map((c) => c.cha).join(" ")}`.toLowerCase()
                              return hay.includes(query)
                            })
                      const chosenInSource = allStations.filter((st) =>
                        selectedKeys.has(historyStationKey(src.id, st))
                      ).length
                      const allInSourceChosen =
                        allStations.length > 0 &&
                        chosenInSource === allStations.length

                      return (
                        <div
                          key={src.id}
                          data-history-source-group={src.id}
                          className="flex flex-col gap-1"
                        >
                          <div className="flex items-center justify-between gap-2 border-b border-border/60 pb-1">
                            <div className="flex min-w-0 items-center gap-1.5">
                              <span className="truncate text-[11px] font-medium text-foreground">
                                {src.name}
                              </span>
                              <span className="shrink-0 font-mono text-[10px] text-muted-foreground">
                                {chosenInSource}/{allStations.length}
                              </span>
                            </div>
                            {allStations.length > 0 ? (
                              <button
                                type="button"
                                data-ui="control"
                                className="shrink-0 cursor-pointer text-[10px] text-accent hover:underline"
                                onClick={() =>
                                  toggleSourceAll(src.id, allStations)
                                }
                              >
                                {allInSourceChosen
                                  ? t("history.stations_clear")
                                  : t("history.stations_select_all")}
                              </button>
                            ) : null}
                          </div>

                          {filtered.length === 0 ? (
                            <p className="px-1 text-[10px] text-dim">
                              {t("history.stations_empty")}
                            </p>
                          ) : (
                            <div className="grid grid-cols-2 gap-1">
                              {filtered.map((st) => {
                                const key = historyStationKey(src.id, st)
                                const checked = selectedKeys.has(key)
                                return (
                                  <label
                                    key={key}
                                    data-history-station-item={key}
                                    className={cn(
                                      "flex cursor-pointer items-center gap-1.5 rounded-[3px] border px-1.5 py-1 text-[11px] transition-colors",
                                      checked
                                        ? "border-accent/50 bg-accent/10 text-foreground"
                                        : "border-border/50 bg-raised/30 text-muted-foreground hover:bg-raised/60 hover:text-foreground"
                                    )}
                                  >
                                    <input
                                      type="checkbox"
                                      data-ui="control"
                                      checked={checked}
                                      onChange={() => toggleStation(key)}
                                      className="size-3 shrink-0 accent-[var(--accent)]"
                                    />
                                    <span className="min-w-0 flex-1 truncate">
                                      <span className="font-mono font-medium text-foreground">
                                        {stationCodeOf(st)}
                                      </span>
                                      {st.name ? (
                                        <span className="ml-1 text-[10px] text-muted-foreground">
                                          {st.name}
                                        </span>
                                      ) : null}
                                    </span>
                                    <span className="shrink-0 font-mono text-[9px] text-dim">
                                      {st.channels.length}
                                    </span>
                                  </label>
                                )
                              })}
                            </div>
                          )}
                        </div>
                      )
                    })
                  )}
                </div>
              )}

              <div className="mt-2 flex items-center justify-between gap-2 border-t pt-2">
                <span className="text-[10px] text-muted-foreground">
                  {fill(t("history.stations_selected_summary"), {
                    stations: String(selectedStationCount),
                    sources: String(selectedSourceCount),
                  })}
                </span>
                <Button
                  data-ui="control"
                  size="xs"
                  variant="default"
                  onClick={() => setPickerOpen(false)}
                >
                  {t("action.close")}
                </Button>
              </div>
            </Popover.Popup>
          </Popover.Positioner>
        </Popover.Portal>
      </Popover.Root>
      <Button
        data-ui="control"
        data-history-fetch
        size="sm"
        variant={history?.state === "ready" ? "outline" : "default"}
        disabled={
          loading || !validStart || selectedStationCount === 0 || targets.length === 0
        }
        title={
          selectedStationCount === 0 || targets.length === 0
            ? t("history.stations_none")
            : undefined
        }
        className="h-[26px] shrink-0 gap-1.5 px-2.5 text-[12px] font-medium"
        onClick={submit}
      >
        {loading ? (
          <Spinner className="size-3.5" />
        ) : (
          <DownloadIcon className="size-3.5" />
        )}
        {loading
          ? (() => {
              const info = historyProgressDisplay(history?.progress, t)
              return info.percent !== null
                ? `${t("history.loading_short")} ${info.percent}%`
                : t("history.loading_short")
            })()
          : t("history.fetch")}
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
      {history?.state === "ready" || history?.state === "error" ? (
        <HistoryReportChip report={history.report ?? null} />
      ) : null}
    </div>
  )
}

/**
 * `· 15 站無資料` / `· 12 站改由其他來源取得` after the history summary. Opens
 * a list of station → source → reason for every station its chosen source
 * left empty. Hidden when every station loaded from its own source.
 */
function HistoryReportChip({ report }: { report: HistoryReportView | null }) {
  const { t } = useLocale()
  const summary = historyReportSummary(report, t)
  if (!report || !summary) {
    return null
  }
  const rows = historyReportRows(report, t)
  return (
    <Popover.Root>
      <Popover.Trigger
        data-ui="control"
        data-history-report
        title={t("history.report_tip")}
        className="inline-flex h-[22px] min-w-0 shrink cursor-pointer items-center gap-1 truncate rounded-[3px] px-1 font-mono text-[11px] outline-none hover:bg-raised focus-visible:ring-1 focus-visible:ring-accent"
      >
        {summary.missing ? (
          <span data-history-report-missing className="truncate text-danger">
            · {summary.missing}
          </span>
        ) : null}
        {summary.fallback ? (
          <span
            data-history-report-fallback
            className="truncate text-muted-foreground"
          >
            · {summary.fallback}
          </span>
        ) : null}
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Positioner
          className={MENU_POSITIONER}
          align="start"
          sideOffset={4}
        >
          <Popover.Popup
            data-overlay="popover"
            data-history-report-popover
            className="flex max-h-[70vh] w-[28rem] flex-col rounded-[4px] border bg-panel p-2.5 text-[12px] text-foreground shadow-lg outline-none"
          >
            <div className="mb-1.5 text-[11px] font-medium">
              {historyReportTitle(report, t)}
            </div>
            <ul className="min-h-0 overflow-y-auto">
              {rows.map((row) => (
                <li
                  key={row.station}
                  data-history-report-row={row.station}
                  className="border-t py-1 first:border-t-0"
                >
                  <div className="flex items-baseline gap-2">
                    <span className="w-[5.5rem] shrink-0 font-mono">
                      {row.station}
                    </span>
                    <span
                      className={cn(
                        "min-w-0 truncate",
                        row.missing ? "text-danger" : "text-foreground"
                      )}
                    >
                      {row.verdict}
                    </span>
                  </div>
                  {row.attempts.map((attempt, i) => (
                    <div
                      key={`${attempt.source}-${i}`}
                      className="flex items-baseline gap-2 pl-[6rem] text-[11px] text-muted-foreground"
                      title={attempt.detail || undefined}
                    >
                      <span className="max-w-[50%] shrink-0 truncate">
                        {attempt.source}
                      </span>
                      <span className="shrink-0">·</span>
                      <span className="shrink-0 font-mono">
                        {attempt.reason}
                      </span>
                      {attempt.detail ? (
                        <span className="min-w-0 truncate text-dim">
                          {attempt.detail}
                        </span>
                      ) : null}
                    </div>
                  ))}
                </li>
              ))}
            </ul>
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  )
}
