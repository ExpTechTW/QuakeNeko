import {
  ArrowUpCircleIcon,
  ScrollTextIcon,
  SettingsIcon,
  SlidersHorizontalIcon,
} from "lucide-react"

import { NekoLogo } from "@/components/NekoLogo.tsx"
import { Button } from "@/components/ui/button.tsx"
import { fill } from "@/i18n/index.ts"
import { monitorActive } from "@/monitor/format.ts"
import { formatBinding, useKeybindings } from "@/state/keybindings.ts"
import { isMac } from "@/state/keys.ts"
import {
  useActions,
  useAppMode,
  useEngine,
  useLocale,
  useSessionSelector,
  useWorkspace,
} from "@/state/provider.tsx"
import { unreadCount } from "@/state/readout.ts"
import { useAppUpdater, versionLabel } from "@/state/updater.ts"
import { cn } from "cn"
import { ManualSourceBar } from "./ManualSourceBar.tsx"
import { MonitorControl } from "./MonitorControl.tsx"
import { SourceControl } from "./SourceControl.tsx"
import { TimePickerField } from "./TimePickerField.tsx"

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
