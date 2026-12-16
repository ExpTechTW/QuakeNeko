import {
  Fragment,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react"
import { Dialog } from "@base-ui/react/dialog"
import {
  ActivityIcon,
  ArchiveRestoreIcon,
  ClockIcon,
  FolderOpenIcon,
  InfoIcon,
  KeyboardIcon,
  PaletteIcon,
  RotateCcwIcon,
  ServerIcon,
  SlidersHorizontalIcon,
} from "lucide-react"

import { NekoLogo } from "@/components/NekoLogo.tsx"
import { useTheme } from "@/components/theme-provider.tsx"
import { useTimeZone, type TimeZone } from "@/components/timezone-provider.tsx"
import { Button, buttonVariants } from "@/components/ui/button.tsx"
import { Input } from "@/components/ui/input.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import { signed } from "@/event/format.ts"
import { fill, LOCALES } from "@/i18n/index.ts"
import {
  activeCombos,
  BINDINGS,
  comboCaps,
  findConflict,
  formatCombo,
  isCustomised,
  keybindingActions,
  recordCombo,
  useKeybindings,
  type BindingId,
} from "@/state/keybindings.ts"
import { configActions, useConfig, useGeneral } from "@/state/config.ts"
import { isMac, keyCap, type ShortcutGroup } from "@/state/keys.ts"
import { usePrefsActions } from "@/state/prefs.ts"
import { useAppUpdater, versionLabel } from "@/state/updater.ts"
import {
  savedEventsOf,
  useActions,
  useEngine,
  useEventActions,
  useLocale,
  useSessionSelector,
  useWorkspace,
} from "@/state/provider.tsx"
import {
  STARTUP_SPAN_PRESETS,
  type ConfirmAction,
  type SettingsTab,
} from "@/state/workspace.ts"
import type { AutoEventItem, EventCommand } from "@/engine/client.ts"
import { dirtyNumbers } from "@/event/list.ts"
import { getHardwareAcceleration, restartApp } from "@/monitor/alert.ts"
import {
  depthText,
  magnitudeBadge,
  originStamp,
  picksText,
  placeText,
} from "@/monitor/format.ts"
import { formatSpan } from "@/wave/span.ts"
import { LiveSpectroDbEditor } from "@/wave/SpectroDbControl.tsx"
import {
  SPECTRO_PALETTES,
  spectroGradient,
  type SpectroPalette,
} from "@/wave/spectro.ts"
import { cn } from "cn"
import { BackupSettingsSection } from "./BackupSettings.tsx"
import { MonitorSettingsSection } from "./MonitorSettings.tsx"
import { ShareReportModal } from "./ShareReportModal.tsx"
import { ResponsesSettingsSection } from "./ResponsesSettings.tsx"
import { SourcesSettingsSection } from "./SourcesSettings.tsx"

const ZONES: TimeZone[] = ["utc", "taipei"]

/** The one open modal, from `workspace.modal`. */
export function Modals() {
  const modal = useWorkspace((state) => state.modal)
  if (!modal) {
    return null
  }
  switch (modal.kind) {
    case "settings":
      return <SettingsModal initialTab={modal.tab} />
    case "shortcuts":
      return <SettingsModal initialTab="shortcuts" />
    case "confirm":
      return <ConfirmDiscard then={modal.then} />
    case "confirm_autopick":
      return (
        <ConfirmAutoPick manualCount={modal.manualCount} cmd={modal.cmd} />
      )
    case "delete_auto":
      return <ConfirmDeleteAuto event={modal.event} />
    case "share_report":
      return <ShareReportModal waitAutoId={modal.waitAutoId} />
  }
}

function ModalShell({
  kind,
  title,
  width = "w-96",
  children,
}: {
  kind: string
  title: string
  width?: string
  children: ReactNode
}) {
  const { t } = useLocale()
  const actions = useActions()
  return (
    <Dialog.Root
      open
      onOpenChange={(open) => {
        if (!open) {
          actions.closeModal()
        }
      }}
    >
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-40 bg-black/40" />
        <Dialog.Popup
          data-overlay="modal"
          data-modal={kind}
          className={cn(
            "fixed top-1/2 left-1/2 z-50 max-h-[calc(100vh-2rem)] max-w-[calc(100vw-2rem)] -translate-x-1/2 -translate-y-1/2 overflow-y-auto rounded-[3px] border bg-panel p-3 text-[12px] text-foreground shadow-[0_8px_24px_rgb(0_0_0/0.35)] outline-none",
            width
          )}
        >
          <div className="mb-3 flex items-center justify-between gap-2">
            <Dialog.Title className="text-[12px] font-medium">
              {title}
            </Dialog.Title>
            <Dialog.Close
              data-ui="control"
              aria-label={t("action.close")}
              className={buttonVariants({ variant: "ghost", size: "xs" })}
            >
              {t("action.close")}
            </Dialog.Close>
          </div>
          {children}
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  )
}

function Label({ children }: { children: ReactNode }) {
  return (
    <p
      data-ui="label"
      className="mt-3 text-[11px] font-medium text-muted-foreground first:mt-0"
    >
      {children}
    </p>
  )
}

const SETTINGS_TABS: {
  id: SettingsTab
  label: string
  icon: typeof SlidersHorizontalIcon
}[] = [
  { id: "general", label: "settings.cat_general", icon: SlidersHorizontalIcon },
  { id: "sources", label: "settings.cat_sources", icon: ServerIcon },
  { id: "display", label: "settings.cat_display", icon: PaletteIcon },
  { id: "monitor", label: "settings.cat_monitor", icon: ActivityIcon },
  { id: "time", label: "settings.cat_time", icon: ClockIcon },
  { id: "shortcuts", label: "top.shortcuts", icon: KeyboardIcon },
  { id: "backup", label: "settings.cat_backup", icon: ArchiveRestoreIcon },
  { id: "about", label: "settings.cat_about", icon: InfoIcon },
]

function SettingsModal({ initialTab = "general" }: { initialTab?: SettingsTab }) {
  const { t, locale, setLocale } = useLocale()
  const { theme, setTheme } = useTheme()
  const { zone, setZone } = useTimeZone()
  const actions = useActions()
  // The engine keeps both for every window (docs/STATE.md P12).
  const spectroPalette = useConfig((view) => view.display.spectro_palette)
  const startupSpanS = useConfig((view) => view.display.startup_span_s)
  const prefs = usePrefsActions()
  // Both are the engine's `general` (docs/STATE.md P17, P18): the shell
  // follows `run_in_background` at once and reads `hardware_acceleration`
  // at the next launch.
  const general = useGeneral()
  const waveWindow = useWorkspace((state) => state.window)
  // The server the user chose (null: the built-in one), from the settings,
  // and the one the shared clock uses, from the stats.
  const ntpConfigured = useConfig((view) => view.time.ntp_server)
  // Primitives: every stats notice carries a new `ntp` object.
  const ntpServer = useSessionSelector((state) => state.ntp.server)
  const ntpSynced = useSessionSelector((state) => state.ntp.synced)
  const ntpOffsetS = useSessionSelector((state) => state.ntp.offset_s)
  const version = useSessionSelector((state) => state.version)
  const saved = useSessionSelector(savedEventsOf)
  const engine = useEngine()
  const config = useMemo(() => configActions(engine), [engine])
  const updater = useAppUpdater()
  const [tab, setTab] = useState<SettingsTab>(initialTab)
  // What the process started with: a stored choice that differs from it
  // applies after a restart. Null outside the desktop shell.
  const [gpuActive, setGpuActive] = useState<boolean | null>(null)
  const gpuRestartRequired =
    gpuActive !== null && general.hardware_acceleration !== gpuActive
  useEffect(() => {
    setTab(initialTab)
  }, [initialTab])
  useEffect(() => {
    let active = true
    void getHardwareAcceleration().then((status) => {
      if (active && status) {
        setGpuActive(status.active)
      }
    })
    return () => {
      active = false
    }
  }, [])
  const [logFolder, setLogFolder] = useState<string | null>(null)
  useEffect(() => {
    let active = true
    void engine
      .logDir()
      .then((dir) => {
        if (active) {
          setLogFolder(dir)
        }
      })
      .catch(() => undefined)
    return () => {
      active = false
    }
  }, [engine])
  const pct =
    updater.progress && updater.progress.total && updater.progress.total > 0
      ? Math.min(
          100,
          Math.round((updater.progress.downloaded / updater.progress.total) * 100)
        )
      : null
  const displayVersion = version ? versionLabel(version) : "—"
  return (
    <ModalShell kind="settings" title={t("action.settings")} width="w-[660px]">
      <div className="flex h-[420px] min-h-0 gap-3">
        <nav
          aria-label={t("action.settings")}
          data-settings-nav
          className="flex w-36 shrink-0 flex-col gap-0.5 border-r pr-2"
        >
          {SETTINGS_TABS.map((item) => {
            const Icon = item.icon
            const active = tab === item.id
            return (
              <button
                key={item.id}
                type="button"
                data-ui="control"
                data-settings-tab={item.id}
                aria-current={active ? "page" : undefined}
                onClick={() => setTab(item.id)}
                className={cn(
                  "flex h-7 items-center gap-2 rounded-[3px] px-2 text-left text-[12px] transition-colors",
                  active
                    ? "bg-secondary font-medium text-foreground"
                    : "text-muted-foreground hover:bg-raised hover:text-foreground"
                )}
              >
                <Icon className="size-3.5 shrink-0" />
                <span className="truncate">{t(item.label)}</span>
              </button>
            )
          })}
        </nav>
        <div
          data-settings-pane={tab}
          className="min-h-0 min-w-0 flex-1 overflow-y-auto pr-1"
        >
          {tab === "general" ? (
            <>
              <Label>{t("settings.theme")}</Label>
              <div className="mt-1 flex gap-1">
                {(["dark", "light", "system"] as const).map((item) => (
                  <Button
                    key={item}
                    data-ui="control"
                    size="xs"
                    variant={theme === item ? "secondary" : "ghost"}
                    aria-pressed={theme === item}
                    onClick={() => setTheme(item)}
                  >
                    {t(`settings.theme_${item}`)}
                  </Button>
                ))}
              </div>
              <Label>{t("settings.language")}</Label>
              <div className="mt-1 flex flex-wrap gap-1">
                {LOCALES.map((item) => (
                  <Button
                    key={item}
                    data-ui="control"
                    size="xs"
                    variant={locale === item ? "secondary" : "ghost"}
                    aria-pressed={locale === item}
                    onClick={() => setLocale(item)}
                  >
                    {t(`lang.${item}`)}
                  </Button>
                ))}
              </div>
              <Label>{t("settings.background_run")}</Label>
              <label className="mt-1 flex cursor-pointer items-center gap-2 text-[12px]">
                <input
                  type="checkbox"
                  data-ui="control"
                  data-setting-background-run
                  checked={general.run_in_background}
                  onChange={(ev) =>
                    void prefs.setGeneral({
                      run_in_background: ev.target.checked,
                    })
                  }
                  className="size-3.5 accent-accent"
                />
                <span>{t("settings.background_run_label")}</span>
              </label>
              <p className="mt-0.5 pl-5 text-[11px] text-muted-foreground">
                {t("settings.background_run_tip")}
              </p>
              <Label>{t("settings.hardware_acceleration")}</Label>
              <label className="mt-1 flex cursor-pointer items-center gap-2 text-[12px]">
                <input
                  type="checkbox"
                  data-ui="control"
                  data-setting-hardware-acceleration
                  checked={general.hardware_acceleration}
                  onChange={(ev) =>
                    void prefs.setGeneral({
                      hardware_acceleration: ev.target.checked,
                    })
                  }
                  className="size-3.5 accent-accent"
                />
                <span>{t("settings.hardware_acceleration_label")}</span>
              </label>
              <p className="mt-0.5 pl-5 text-[11px] text-muted-foreground">
                {t("settings.hardware_acceleration_tip")}
              </p>
              {gpuRestartRequired ? (
                <div className="mt-1.5 ml-5 flex items-center gap-2 rounded-[3px] border border-accent/40 bg-accent/10 px-2 py-1 text-[11px] text-foreground">
                  <span className="min-w-0 flex-1">
                    {t("settings.hardware_acceleration_restart")}
                  </span>
                  <Button
                    data-ui="control"
                    data-gpu-restart
                    size="xs"
                    variant="default"
                    className="shrink-0"
                    onClick={restartApp}
                  >
                    {t("action.restart")}
                  </Button>
                </div>
              ) : null}
              <Label>{t("settings.event_folder")}</Label>
              <p
                data-ui="label"
                data-event-folder
                className="mt-1 rounded-[2px] border bg-raised/50 px-2 py-1 font-mono text-[11px] break-all text-muted-foreground"
              >
                {saved?.dir || "—"}
              </p>
              <div className="mt-3 flex items-center justify-between gap-2">
                <span
                  data-ui="label"
                  className="text-[11px] font-medium text-muted-foreground"
                >
                  {t("settings.log_folder")}
                </span>
                <Button
                  data-ui="control"
                  data-settings-open-log-dir
                  size="xs"
                  variant="ghost"
                  onClick={() => {
                    void engine.openLogDir().catch(() => undefined)
                  }}
                >
                  <FolderOpenIcon className="size-3.5" />
                  <span>{t("log.open_folder")}</span>
                </Button>
              </div>
              <p
                data-ui="label"
                data-log-folder
                className="mt-1 rounded-[2px] border bg-raised/50 px-2 py-1 font-mono text-[11px] break-all text-muted-foreground"
              >
                {logFolder || "—"}
              </p>
              <p className="mt-1 text-[11px] text-muted-foreground">
                {t("settings.log_rotation_hint")}
              </p>
              <ResponsesSettingsSection />
            </>
          ) : tab === "sources" ? (
            <SourcesSettingsSection />
          ) : tab === "display" ? (
            <>
              <Label>{t("settings.startup_span")}</Label>
              <p className="mt-0.5 text-[11px] text-muted-foreground">
                {t("settings.startup_span_tip")}
              </p>
              <div
                role="group"
                aria-label={t("settings.startup_span")}
                data-startup-span={startupSpanS}
                className="mt-1.5 flex flex-wrap gap-1"
              >
                {STARTUP_SPAN_PRESETS.map((secs) => {
                  const selected = Math.abs(startupSpanS - secs) < 1
                  return (
                    <Button
                      key={secs}
                      data-ui="control"
                      data-startup-span-opt={secs}
                      size="xs"
                      variant={selected ? "secondary" : "ghost"}
                      aria-pressed={selected}
                      onClick={() => {
                        void prefs.setDisplay({ startup_span_s: secs })
                        if (waveWindow.kind === "live") {
                          actions.setWindow({ kind: "live", span_s: secs })
                        }
                      }}
                    >
                      {formatSpan(secs, t)}
                    </Button>
                  )
                })}
              </div>
              <div className="mt-4 border-t pt-3">
                <Label>{t("settings.spectro_palette")}</Label>
              <p className="mt-0.5 text-[11px] text-muted-foreground">
                {t("settings.spectro_palette_tip")}
              </p>
              <div
                role="radiogroup"
                aria-label={t("settings.spectro_palette")}
                data-spectro-palettes
                className="mt-2 grid grid-cols-2 gap-1.5"
              >
                {SPECTRO_PALETTES.map((palette: SpectroPalette) => {
                  const selected = spectroPalette === palette
                  return (
                    <button
                      key={palette}
                      type="button"
                      role="radio"
                      aria-checked={selected}
                      data-ui="control"
                      data-spectro-palette={palette}
                      onClick={() =>
                        void prefs.setDisplay({ spectro_palette: palette })
                      }
                      className={cn(
                        "flex flex-col gap-1.5 rounded-[3px] border p-2 text-left transition-colors",
                        selected
                          ? "border-accent bg-secondary/70 text-foreground"
                          : "border-border bg-background/40 text-muted-foreground hover:bg-raised hover:text-foreground"
                      )}
                    >
                      <span className="flex items-center justify-between text-[11px] font-medium">
                        <span>{t(`settings.palette_${palette}`)}</span>
                        {selected ? (
                          <span className="text-[10px] text-accent">✓</span>
                        ) : null}
                      </span>
                      <span
                        aria-hidden
                        className="h-2.5 w-full rounded-[2px] border border-white/15"
                        style={{
                          backgroundImage: spectroGradient(palette, "to right"),
                        }}
                      />
                    </button>
                  )
                })}
              </div>
              </div>
              <div className="mt-4 border-t pt-3">
                <Label>{t("wave.spectro_db")}</Label>
                <p className="mt-0.5 text-[11px] text-muted-foreground">
                  {t("wave.spectro_db_tip")}
                </p>
                <div className="mt-2">
                  <LiveSpectroDbEditor />
                </div>
              </div>
            </>
          ) : tab === "monitor" ? (
            <MonitorSettingsSection embedded />
          ) : tab === "time" ? (
            <>
              <Label>{t("settings.timezone")}</Label>
              <div
                role="group"
                aria-label={t("settings.timezone")}
                data-timezone={zone}
                className="mt-1 flex flex-wrap gap-1"
              >
                {ZONES.map((item) => (
                  <Button
                    key={item}
                    data-ui="control"
                    size="xs"
                    variant={zone === item ? "secondary" : "ghost"}
                    aria-pressed={zone === item}
                    onClick={() => setZone(item)}
                  >
                    {t(
                      item === "utc"
                        ? "settings.timezone_utc"
                        : "settings.timezone_taipei"
                    )}
                  </Button>
                ))}
              </div>
              <div className="mt-3">
                <NtpServer
                  configured={ntpConfigured}
                  inUse={ntpServer}
                  synced={ntpSynced}
                  offsetS={ntpOffsetS}
                  onSet={async (host) => {
                    // The engine stores it and points the one clock at it,
                    // from any window (docs/STATE.md P11).
                    await config.set("time", { ntp_server: host })
                  }}
                />
              </div>
            </>
          ) : tab === "shortcuts" ? (
            <ShortcutsSection />
          ) : tab === "backup" ? (
            <BackupSettingsSection />
          ) : (
            <div className="flex flex-col gap-3">
              <div className="flex items-center gap-3 rounded-[3px] border bg-raised/50 p-3">
                <NekoLogo className="size-10 shrink-0 text-foreground" />
                <div className="min-w-0">
                  <p className="text-[13px] font-semibold">
                    QuakeNeko • {displayVersion}
                  </p>
                  <p className="mt-0.5 font-mono text-[11px] text-muted-foreground">
                    {t("about.version")} {displayVersion}
                  </p>
                </div>
              </div>
              {updater.supported ? (
                <div className="flex flex-col gap-1.5">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <Button
                      data-ui="control"
                      data-check-update
                      size="xs"
                      variant="outline"
                      disabled={
                        updater.status === "checking" ||
                        updater.status === "downloading"
                      }
                      onClick={() => {
                        void updater.checkNow()
                      }}
                    >
                      {updater.status === "checking"
                        ? t("update.checking")
                        : updater.status === "downloading"
                          ? pct !== null
                            ? fill(t("update.downloading_pct"), {
                                pct: String(pct),
                              })
                            : t("update.downloading")
                          : t("update.check")}
                    </Button>
                    {updater.stagedVersion ? (
                      <Button
                        data-ui="control"
                        data-settings-restart-update
                        size="xs"
                        variant="default"
                        onClick={updater.restartToUpdate}
                      >
                        {fill(t("update.restart_button"), {
                          version: versionLabel(updater.stagedVersion),
                        })}
                      </Button>
                    ) : null}
                  </div>
                  {updater.status === "up_to_date" ? (
                    <p className="text-[11px] text-muted-foreground">
                      {t("update.up_to_date")}
                    </p>
                  ) : updater.stagedVersion ? (
                    <p className="text-[11px] text-muted-foreground">
                      {fill(t("update.staged_note"), {
                        version: versionLabel(updater.stagedVersion),
                      })}
                    </p>
                  ) : updater.status === "error" && updater.error ? (
                    <p className="text-[11px] text-danger">
                      {fill(t("update.failed"), { detail: updater.error })}
                    </p>
                  ) : null}
                </div>
              ) : null}
              <div className="border-t pt-3">
                <Button
                  data-ui="control"
                  data-quit
                  size="xs"
                  variant="outline"
                  onClick={() => {
                    void engine.quit().catch(() => undefined)
                  }}
                >
                  {t("action.quit")}
                </Button>
              </div>
            </div>
          )}
        </div>
      </div>
    </ModalShell>
  )
}

/**
 * The NTP server: the field holds the configured host (`time.ntp_server`;
 * empty is the built-in server) and follows it while it is not being
 * edited; below it, the server the shared clock uses and its sync state
 * (`stats.ntp`).
 */
function NtpServer({
  configured,
  inUse,
  synced,
  offsetS,
  onSet,
}: {
  configured: string | null
  inUse: string
  synced: boolean
  offsetS: number
  /** `null` goes back to the built-in server. */
  onSet: (host: string | null) => Promise<void>
}) {
  const { t } = useLocale()
  const stored = configured ?? ""
  const [host, setHost] = useState(stored)
  const [invalid, setInvalid] = useState(false)
  const followed = useRef(stored)
  useEffect(() => {
    setHost((current) => (current === followed.current ? stored : current))
    followed.current = stored
  }, [stored])
  const trimmed = host.trim()
  const unchanged = trimmed === stored
  const status = synced
    ? fill(t("settings.ntp_synced"), {
        ms: signed(Math.round(offsetS * 1000), 0),
      })
    : t("settings.ntp_unsynced")
  return (
    <div className="flex min-w-0 flex-col gap-1">
      <Label>{t("settings.ntp")}</Label>
      <div className="flex min-w-0 items-center gap-1">
        <Input
          data-ui="control"
          data-ntp-host
          aria-label={t("settings.ntp")}
          className="min-w-0 flex-1"
          placeholder={t("settings.ntp_builtin")}
          value={host}
          onChange={(change) => {
            setInvalid(false)
            setHost(change.target.value)
          }}
        />
        <Button
          data-ui="control"
          size="xs"
          className="shrink-0"
          disabled={unchanged}
          onClick={() => {
            setInvalid(false)
            void onSet(trimmed === "" ? null : trimmed)
              .then(() => {
                followed.current = trimmed
                setHost(trimmed)
              })
              .catch(() => setInvalid(true))
          }}
        >
          {t("settings.ntp_set")}
        </Button>
      </div>
      {invalid ? (
        <p data-ui="label" data-ntp-error className="text-[11px] text-danger">
          {t("settings.ntp_invalid")}
        </p>
      ) : null}
      {inUse ? (
        <p
          data-ui="label"
          data-ntp-in-use
          className="truncate font-mono text-[11px] text-muted-foreground"
        >
          {fill(t("settings.ntp_in_use"), { server: inUse })}
        </p>
      ) : null}
      <p
        data-ui="label"
        data-ntp-status
        className="text-[11px] text-muted-foreground"
      >
        {status}
      </p>
    </div>
  )
}

const GROUPS: { id: ShortcutGroup; label: string }[] = [
  { id: "global", label: "keys.group_global" },
  { id: "wave", label: "keys.group_wave" },
  { id: "helicorder", label: "keys.group_helicorder" },
]

function Cap({ children }: { children: ReactNode }) {
  return (
    <kbd className="inline-flex h-[18px] min-w-[18px] items-center justify-center rounded-[3px] border bg-background px-1 font-mono text-[11px] leading-none">
      {children}
    </kbd>
  )
}

const FIXED_SHORTCUTS: {
  group: ShortcutGroup
  keys: string[][]
  label: string
}[] = [
  { group: "global", keys: [["Esc"]], label: "keys.escape" },
  { group: "wave", keys: [["0"], ["4"]], label: "keys.weight" },
]

/** Interactive shortcut editor embedded in Settings: click to record, single/all reset. */
function ShortcutsSection() {
  const { t } = useLocale()
  const mac = isMac()
  const overrides = useKeybindings()
  const engine = useEngine()
  const keybindings = useMemo(() => keybindingActions(engine), [engine])
  const [recordingId, setRecordingId] = useState<BindingId | null>(null)
  const [conflict, setConflict] = useState<string | null>(null)
  const customCount = Object.keys(overrides).length

  useEffect(() => {
    if (!recordingId) {
      return undefined
    }
    const onKeyDown = (event: KeyboardEvent) => {
      event.preventDefault()
      event.stopPropagation()
      if (event.key === "Escape") {
        setRecordingId(null)
        setConflict(null)
        return
      }
      const combo = recordCombo(event)
      if (!combo) {
        return
      }
      const hit = findConflict(recordingId, combo, overrides)
      if (hit) {
        setConflict(
          fill(t("keys.conflict"), {
            key: formatCombo(combo, mac),
            action: t(hit.label),
          })
        )
        return
      }
      void keybindings.set(recordingId, combo)
      setRecordingId(null)
      setConflict(null)
    }
    window.addEventListener("keydown", onKeyDown, true)
    return () => window.removeEventListener("keydown", onKeyDown, true)
  }, [keybindings, mac, overrides, recordingId, t])

  return (
    <div data-shortcuts-section className="flex flex-col gap-2.5">
      <div className="flex items-center justify-between gap-2">
        <p className="text-[11px] text-muted-foreground">
          {t("keys.record_hint")}
        </p>
        <Button
          data-ui="control"
          data-reset-all-shortcuts
          size="xs"
          variant="outline"
          disabled={customCount === 0}
          className="shrink-0 gap-1"
          onClick={() => {
            void keybindings.resetAll()
            setRecordingId(null)
            setConflict(null)
          }}
        >
          <RotateCcwIcon className="size-3" />
          <span>{t("keys.reset_all")}</span>
        </Button>
      </div>
      {conflict ? (
        <p
          role="alert"
          data-shortcut-conflict
          className="rounded-[3px] border border-warn/40 bg-warn/10 px-2 py-1 text-[11px] text-warn"
        >
          {conflict}
        </p>
      ) : null}
      <div className="flex flex-col gap-3">
        {GROUPS.map((group) => {
          const items = BINDINGS.filter((item) => item.group === group.id)
          const fixed = FIXED_SHORTCUTS.filter((item) => item.group === group.id)
          return (
            <section key={group.id} data-shortcut-group={group.id}>
              <h3 className="mb-1 border-b pb-1 text-[11px] font-medium text-muted-foreground">
                {t(group.label)}
              </h3>
              <div className="flex flex-col divide-y divide-border/40">
                {items.map((item) => {
                  const recording = recordingId === item.id
                  const custom = isCustomised(item.id, overrides)
                  const combos = activeCombos(item.id, overrides)
                  return (
                    <div
                      key={item.id}
                      data-shortcut={item.id}
                      className="flex min-h-[28px] items-center justify-between gap-2 py-1"
                    >
                      <span className="flex min-w-0 items-center gap-1.5 text-[11px]">
                        <span className="truncate">{t(item.label)}</span>
                        {custom ? (
                          <span
                            className="size-1.5 shrink-0 rounded-full bg-accent"
                            title={t("keys.customised")}
                          />
                        ) : null}
                      </span>
                      <div className="flex shrink-0 items-center gap-1">
                        <button
                          type="button"
                          data-ui="control"
                          data-record-shortcut={item.id}
                          aria-pressed={recording}
                          title={
                            recording
                              ? t("keys.recording_tip")
                              : t("keys.click_to_record")
                          }
                          onClick={() => {
                            setConflict(null)
                            setRecordingId((prev) =>
                              prev === item.id ? null : item.id
                            )
                          }}
                          className={cn(
                            "inline-flex h-[22px] min-w-[72px] items-center justify-center gap-1 rounded-[3px] border px-1.5 transition-colors outline-none",
                            recording
                              ? "border-accent bg-accent/15 text-accent"
                              : custom
                                ? "border-accent/50 bg-raised/80 hover:border-accent"
                                : "border-border/80 bg-raised/40 hover:border-accent/70 hover:bg-raised"
                          )}
                        >
                          {recording ? (
                            <span className="animate-pulse text-[10px] font-medium">
                              {t("keys.recording")}
                            </span>
                          ) : (
                            combos.map((combo, comboIndex) => (
                              <Fragment key={comboIndex}>
                                {comboIndex > 0 ? (
                                  <span className="text-[10px] text-dim">/</span>
                                ) : null}
                                <span className="flex items-center gap-0.5">
                                  {comboCaps(combo).map((cap) => (
                                    <Cap key={cap}>{keyCap(cap, mac)}</Cap>
                                  ))}
                                </span>
                              </Fragment>
                            ))
                          )}
                        </button>
                        <button
                          type="button"
                          data-ui="control"
                          data-reset-shortcut={item.id}
                          disabled={!custom}
                          aria-label={t("keys.reset_one")}
                          title={t("keys.reset_one")}
                          onClick={() => {
                            void keybindings.reset(item.id)
                            setConflict(null)
                            if (recordingId === item.id) {
                              setRecordingId(null)
                            }
                          }}
                          className={cn(
                            "inline-flex size-[22px] items-center justify-center rounded-[3px] text-muted-foreground transition-colors",
                            custom
                              ? "hover:bg-raised hover:text-foreground"
                              : "pointer-events-none opacity-0"
                          )}
                        >
                          <RotateCcwIcon className="size-3" />
                        </button>
                      </div>
                    </div>
                  )
                })}
                {fixed.map((item) => (
                  <div
                    key={item.label}
                    data-shortcut-fixed={item.label}
                    className="flex min-h-[28px] items-center justify-between gap-2 py-1 opacity-70"
                  >
                    <span className="truncate text-[11px]">{t(item.label)}</span>
                    <div className="flex shrink-0 items-center gap-1">
                      <span className="inline-flex h-[22px] items-center gap-1 px-1.5">
                        {item.keys.map((combo, comboIndex) => (
                          <Fragment key={comboIndex}>
                            {comboIndex > 0 ? (
                              <span className="text-[10px] text-dim">
                                {item.label === "keys.weight" ? "–" : "/"}
                              </span>
                            ) : null}
                            <span className="flex items-center gap-0.5">
                              {combo.map((cap) => (
                                <Cap key={cap}>{keyCap(cap, mac)}</Cap>
                              ))}
                            </span>
                          </Fragment>
                        ))}
                      </span>
                      <span className="w-[22px]" aria-hidden />
                    </div>
                  </div>
                ))}
              </div>
            </section>
          )
        })}
      </div>
    </div>
  )
}

/**
 * `事件 #n 有未儲存的變更。` before a remove or clear that would lose them.
 * 儲存後繼續 saves each of those events (selecting it first when it is not
 * current, and going back to the current one after a remove), waits until
 * none is dirty, then runs the action. 捨棄 runs it at once.
 */
function ConfirmDiscard({ then }: { then: ConfirmAction }) {
  const { t } = useLocale()
  const actions = useActions()
  const events = useEventActions()
  const event = useSessionSelector((state) => state.event)
  const [saving, setSaving] = useState(false)
  const ids = then.kind === "remove_event" ? [then.id] : null
  const numbers = dirtyNumbers(event, ids)
  const message = event?.message ?? null
  const unsaved = numbers.length > 0
  const text = fill(
    t(numbers.length > 1 ? "confirm.unsaved_many" : "confirm.unsaved_one"),
    {
      events: numbers
        .map((number) => `#${number}`)
        .join(t("confirm.separator")),
    }
  )
  // The text stays as it was asked, while the saves clear the dirty flags.
  const [shown] = useState(text)

  useEffect(() => {
    if (saving && !unsaved) {
      events.send(then)
      actions.closeModal()
    }
  }, [actions, events, saving, then, unsaved])

  const save = () => {
    if (!event) {
      return
    }
    setSaving(true)
    const current = event.current_id
    const targets = event.events.filter(
      (item) =>
        (ids === null || ids.includes(item.id)) &&
        (item.dirty || (item.id === current && event.dirty))
    )
    const cmds: EventCommand[] = []
    for (const item of targets) {
      if (item.id !== current) {
        cmds.push({ type: "select_event", id: item.id })
      }
      cmds.push({ type: "save_event" })
    }
    const away = targets.some((item) => item.id !== current)
    if (then.kind === "remove_event" && away && then.id !== current) {
      cmds.push({ type: "select_event", id: current })
    }
    void events.sequence(cmds)
  }

  return (
    <ModalShell kind="confirm" title={t("confirm.title")}>
      <p data-confirm-text>{shown}</p>
      {saving && message ? (
        <p
          data-ui="label"
          className="mt-2 text-[11px] break-words text-muted-foreground"
        >
          {fill(t(message.key), message.args)}
        </p>
      ) : null}
      <div className="mt-4 flex items-center justify-end gap-1">
        <Button
          data-ui="control"
          data-confirm="cancel"
          size="xs"
          variant="ghost"
          onClick={() => actions.closeModal()}
        >
          {t("confirm.cancel")}
        </Button>
        <Button
          data-ui="control"
          data-confirm="discard"
          size="xs"
          variant="destructive"
          disabled={saving}
          onClick={() => {
            events.send(then)
            actions.closeModal()
          }}
        >
          {t("confirm.discard")}
        </Button>
        <Button
          data-ui="control"
          data-confirm="save"
          size="xs"
          variant="default"
          disabled={saving}
          onClick={save}
        >
          {saving ? <Spinner /> : null}
          {t("confirm.save_continue")}
        </Button>
      </div>
    </ModalShell>
  )
}

function ConfirmDeleteAuto({ event }: { event: AutoEventItem }) {
  const { t } = useLocale()
  const { offsetSeconds } = useTimeZone()
  const actions = useActions()
  const engine = useEngine()
  const [deleting, setDeleting] = useState(false)

  const confirm = () => {
    setDeleting(true)
    void engine
      .monitor({ type: "monitor_delete", id: event.id })
      .catch(() => undefined)
      .finally(() => {
        actions.closeModal()
      })
  }

  return (
    <ModalShell kind="delete_auto" title={t("monitor.delete_title")}>
      <p data-confirm-text>{t("monitor.delete_body")}</p>
      <div className="mt-2 rounded-[2px] border bg-raised/60 px-2 py-1.5 font-mono text-[11px]">
        <div className="flex items-center gap-2">
          <span className="font-medium text-foreground">
            {magnitudeBadge(event)}
          </span>
          <span className="text-muted-foreground">
            {originStamp(event.origin.time, offsetSeconds)}
          </span>
          <span className="ml-auto text-muted-foreground">
            r{event.revision}
          </span>
        </div>
        <div className="mt-0.5 flex items-center justify-between gap-2 text-muted-foreground">
          <span className="truncate">{placeText(event)}</span>
          <span className="shrink-0">
            {depthText(event.origin.depth_km)} · {picksText(event)}
          </span>
        </div>
      </div>
      <div className="mt-4 flex items-center justify-end gap-1">
        <Button
          data-ui="control"
          data-confirm="cancel"
          size="xs"
          variant="ghost"
          disabled={deleting}
          onClick={() => actions.closeModal()}
        >
          {t("confirm.cancel")}
        </Button>
        <Button
          data-ui="control"
          data-confirm="delete"
          size="xs"
          variant="destructive"
          disabled={deleting}
          onClick={confirm}
        >
          {t("monitor.delete_confirm")}
        </Button>
      </div>
    </ModalShell>
  )
}

function ConfirmAutoPick({
  manualCount,
  cmd,
}: {
  manualCount: number
  cmd: EventCommand
}) {
  const { t } = useLocale()
  const actions = useActions()
  const events = useEventActions()

  const confirm = () => {
    actions.closeModal()
    void events.sequence([{ type: "clear_workspace" }, cmd])
  }

  return (
    <ModalShell kind="confirm_autopick" title={t("confirm.autopick_title")}>
      <p data-confirm-text className="leading-relaxed text-muted-foreground">
        {fill(t("confirm.autopick_body"), { n: String(manualCount) })}
      </p>
      <div className="mt-4 flex items-center justify-end gap-1.5">
        <Button
          data-ui="control"
          data-confirm="cancel"
          size="xs"
          variant="ghost"
          onClick={() => actions.closeModal()}
        >
          {t("confirm.cancel")}
        </Button>
        <Button
          data-ui="control"
          data-confirm="autopick"
          size="xs"
          variant="destructive"
          onClick={confirm}
        >
          {t("confirm.autopick_confirm")}
        </Button>
      </div>
    </ModalShell>
  )
}
