import { FolderOpenIcon } from "lucide-react"

import type { Theme } from "@/components/theme-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { Segmented, SegmentedItem } from "@/components/ui/segmented.tsx"
import { SectionLabel } from "@/components/ui/section-label.tsx"
import type { EngineClient, GeneralSettings } from "@/engine/client.ts"
import { LOCALES, type Locale } from "@/i18n/index.ts"
import type { SavedEventsView } from "@/state/page.ts"
import type { PrefsActions } from "@/state/prefs.ts"
import { useLocale } from "@/state/provider.tsx"
import { restartApp } from "@/monitor/alert.ts"
import { Label } from "./ModalShell.tsx"
import { ResponsesSettingsSection } from "./ResponsesSettings.tsx"

/** Settings → General. `SettingsModal` owns the state and the effects. */
export function GeneralSettingsSection({
  theme,
  setTheme,
  general,
  prefs,
  gpuRestartRequired,
  saved,
  engine,
  logFolder,
}: {
  theme: Theme
  setTheme: (theme: Theme) => void
  general: GeneralSettings
  prefs: PrefsActions
  gpuRestartRequired: boolean
  saved: SavedEventsView | null
  engine: EngineClient
  logFolder: string | null
}) {
  const { t, locale, setLocale } = useLocale()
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
        className="mt-1 rounded-[2px] border bg-raised/50 px-2 py-1 font-mono text-[11px] break-all text-muted-foreground"
      >
        {logFolder || "—"}
      </p>
      <p className="mt-1 text-[11px] text-muted-foreground">
        {t("settings.log_rotation_hint")}
      </p>
      <ResponsesSettingsSection />
    </>
  )
}
