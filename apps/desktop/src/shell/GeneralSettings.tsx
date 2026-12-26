import { FolderOpenIcon } from "lucide-react"

import { useTheme, type Theme } from "@/components/theme-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { Segmented, SegmentedItem } from "@/components/ui/segmented.tsx"
import { SectionLabel } from "@/components/ui/section-label.tsx"
import { LOCALES, type Locale } from "@/i18n/index.ts"
import { useGeneral } from "@/state/config.ts"
import { usePrefsActions } from "@/state/prefs.ts"
import { useEngine, useLocale, useSessionSelector } from "@/state/provider.tsx"
import { restartApp } from "@/monitor/alert.ts"
import { Label } from "./ModalShell.tsx"

/**
 * Settings → General. `SettingsModal` fetches `gpuActive` and `logFolder`
 * once, so they stay while another tab shows.
 */
export function GeneralSettingsSection({
  gpuActive,
  logFolder,
}: {
  /** What the process started with; null outside the desktop shell. */
  gpuActive: boolean | null
  logFolder: string | null
}) {
  const { t, locale, setLocale } = useLocale()
  const { theme, setTheme } = useTheme()
  // The shell follows `run_in_background` at once and reads
  // `hardware_acceleration` at the next launch (docs/STATE.md,
  // "Settings sections").
  const general = useGeneral()
  const prefs = usePrefsActions()
  const engine = useEngine()
  const eventFolder = useSessionSelector((state) => state.savedEvents?.dir)
  return (
    <>
      <Label>{t("settings.theme")}</Label>
      <Segmented<Theme>
        aria-label={t("settings.theme")}
        value={theme}
        className="mt-1 flex gap-1"
      >
        {(["dark", "light", "system"] as const).map((item) => (
          <SegmentedItem
            key={item}
            value={item}
            data-ui="control"
            onClick={() => setTheme(item)}
          >
            {t(`settings.theme_${item}`)}
          </SegmentedItem>
        ))}
      </Segmented>
      <Label>{t("settings.language")}</Label>
      <Segmented<Locale>
        aria-label={t("settings.language")}
        value={locale}
        className="mt-1 flex flex-wrap gap-1"
      >
        {LOCALES.map((item) => (
          <SegmentedItem
            key={item}
            value={item}
            data-ui="control"
            onClick={() => setLocale(item)}
          >
            {t(`lang.${item}`)}
          </SegmentedItem>
        ))}
      </Segmented>
      <Label>{t("settings.background_run")}</Label>
      <label className="mt-1 flex cursor-pointer items-center gap-2 text-ui">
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
      <p className="mt-0.5 pl-5 text-ui-sm text-muted-foreground">
        {t("settings.background_run_tip")}
      </p>
      <Label>{t("settings.hardware_acceleration")}</Label>
      <label className="mt-1 flex cursor-pointer items-center gap-2 text-ui">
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
      <p className="mt-0.5 pl-5 text-ui-sm text-muted-foreground">
        {t("settings.hardware_acceleration_tip")}
      </p>
      {gpuActive !== null && general.hardware_acceleration !== gpuActive ? (
        <div className="mt-1.5 ml-5 flex items-center gap-2 rounded-[3px] border border-accent/40 bg-accent/10 px-2 py-1 text-ui-sm text-foreground">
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
        className="mt-1 rounded-[2px] border bg-raised/50 px-2 py-1 font-mono text-ui-sm break-all text-muted-foreground"
      >
        {eventFolder || "—"}
      </p>
      <div className="mt-3 flex items-center justify-between gap-2">
        <SectionLabel as="span" data-ui="label">
          {t("settings.log_folder")}
        </SectionLabel>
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
        className="mt-1 rounded-[2px] border bg-raised/50 px-2 py-1 font-mono text-ui-sm break-all text-muted-foreground"
      >
        {logFolder || "—"}
      </p>
      <p className="mt-1 text-ui-sm text-muted-foreground">
        {t("settings.log_rotation_hint")}
      </p>
    </>
  )
}
