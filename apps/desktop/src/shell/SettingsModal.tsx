import { useEffect, useMemo, useState } from "react"
import {
  ActivityIcon,
  ArchiveRestoreIcon,
  ClockIcon,
  DatabaseIcon,
  InfoIcon,
  KeyboardIcon,
  PaletteIcon,
  ServerIcon,
  SlidersHorizontalIcon,
  WebhookIcon,
} from "lucide-react"

import { useTheme } from "@/components/theme-provider.tsx"
import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Tabs, TabsList, TabsPanel, TabsTab } from "@/components/ui/tabs.tsx"
import { configActions, useConfig, useGeneral } from "@/state/config.ts"
import { usePrefsActions } from "@/state/prefs.ts"
import { useAppUpdater } from "@/state/updater.ts"
import {
  savedEventsOf,
  useActions,
  useEngine,
  useLocale,
  useSessionSelector,
  useWorkspace,
} from "@/state/provider.tsx"
import type { SettingsTab } from "@/state/workspace.ts"
import { getHardwareAcceleration } from "@/monitor/alert.ts"
import { cn } from "cn"
import { AboutSettingsSection } from "./AboutSettings.tsx"
import { BackupSettingsSection } from "./BackupSettings.tsx"
import { DiscordSettingsSection } from "./DiscordSettings.tsx"
import { DisplaySettingsSection } from "./DisplaySettings.tsx"
import { GeneralSettingsSection } from "./GeneralSettings.tsx"
import { ModalShell } from "./ModalShell.tsx"
import { MonitorSettingsSection } from "./MonitorSettings.tsx"
import { ResponsesSettingsSection } from "./ResponsesSettings.tsx"
import { ShortcutsSection } from "./ShortcutsSettings.tsx"
import { SourcesSettingsSection } from "./SourcesSettings.tsx"
import { TimeSettingsSection } from "./TimeSettings.tsx"

const SETTINGS_TABS: {
  id: SettingsTab
  label: string
  icon: typeof SlidersHorizontalIcon
}[] = [
  { id: "general", label: "settings.cat_general", icon: SlidersHorizontalIcon },
  { id: "sources", label: "settings.cat_sources", icon: ServerIcon },
  { id: "responses", label: "settings.responses_tab", icon: DatabaseIcon },
  { id: "display", label: "settings.cat_display", icon: PaletteIcon },
  { id: "monitor", label: "settings.cat_monitor", icon: ActivityIcon },
  { id: "discord", label: "settings.cat_discord", icon: WebhookIcon },
  { id: "time", label: "settings.cat_time", icon: ClockIcon },
  { id: "shortcuts", label: "top.shortcuts", icon: KeyboardIcon },
  { id: "backup", label: "settings.cat_backup", icon: ArchiveRestoreIcon },
  { id: "about", label: "settings.cat_about", icon: InfoIcon },
]

/**
 * Tabs of lists and tables, which use the pane's full width. The others are
 * forms: their fields stop at a readable width instead of stretching across
 * the panel.
 */
const WIDE_TABS: ReadonlySet<SettingsTab> = new Set([
  "sources",
  "responses",
  "shortcuts",
  "backup",
])

export function SettingsModal({
  initialTab = "general",
}: {
  initialTab?: SettingsTab
}) {
  const { t } = useLocale()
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
  return (
    <ModalShell
      kind="settings"
      title={t("action.settings")}
      size="xl"
      className="flex flex-col"
    >
      <Tabs
        value={tab}
        onValueChange={(next: SettingsTab) => setTab(next)}
        orientation="vertical"
        className="flex min-h-0 flex-1 gap-3"
      >
        <TabsList
          aria-label={t("action.settings")}
          data-settings-nav
          className="flex w-44 shrink-0 flex-col gap-0.5 border-r pr-2"
        >
          {SETTINGS_TABS.map((item) => {
            const Icon = item.icon
            return (
              <TabsTab
                key={item.id}
                look="nav"
                value={item.id}
                data-ui="control"
                data-settings-tab={item.id}
              >
                <Icon className="size-3.5 shrink-0" />
                <span className="truncate">{t(item.label)}</span>
              </TabsTab>
            )
          })}
        </TabsList>
        <TabsPanel
          value={tab}
          data-settings-pane={tab}
          className="min-h-0 min-w-0 flex-1 overflow-y-auto pr-1"
        >
          <div
            data-settings-body
            className={cn("min-w-0", !WIDE_TABS.has(tab) && "max-w-[640px]")}
          >
            {tab === "general" ? (
              <GeneralSettingsSection
                theme={theme}
                setTheme={setTheme}
                general={general}
                prefs={prefs}
                gpuRestartRequired={gpuRestartRequired}
                saved={saved}
                engine={engine}
                logFolder={logFolder}
              />
            ) : tab === "sources" ? (
              <SourcesSettingsSection />
            ) : tab === "responses" ? (
              <ResponsesSettingsSection engine={engine} t={t} />
            ) : tab === "display" ? (
              <DisplaySettingsSection
                startupSpanS={startupSpanS}
                spectroPalette={spectroPalette}
                prefs={prefs}
                waveWindow={waveWindow}
                actions={actions}
              />
            ) : tab === "monitor" ? (
              <MonitorSettingsSection embedded />
            ) : tab === "discord" ? (
              <DiscordSettingsSection />
            ) : tab === "time" ? (
              <TimeSettingsSection
                zone={zone}
                setZone={setZone}
                ntpConfigured={ntpConfigured}
                ntpServer={ntpServer}
                ntpSynced={ntpSynced}
                ntpOffsetS={ntpOffsetS}
                config={config}
              />
            ) : tab === "shortcuts" ? (
              <ShortcutsSection />
            ) : tab === "backup" ? (
              <BackupSettingsSection />
            ) : (
              <AboutSettingsSection
                updater={updater}
                version={version}
                engine={engine}
              />
            )}
          </div>
        </TabsPanel>
      </Tabs>
    </ModalShell>
  )
}
