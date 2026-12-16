import { NekoLogo } from "@/components/NekoLogo.tsx"
import { Button } from "@/components/ui/button.tsx"
import type { EngineClient } from "@/engine/client.ts"
import { fill } from "@/i18n/index.ts"
import { useLocale } from "@/state/provider.tsx"
import { versionLabel, type useAppUpdater } from "@/state/updater.ts"

/** Settings → About: version, updates and Quit. */
export function AboutSettingsSection({
  updater,
  version,
  engine,
}: {
  updater: ReturnType<typeof useAppUpdater>
  version: string
  engine: EngineClient
}) {
  const { t } = useLocale()
  const pct =
    updater.progress && updater.progress.total && updater.progress.total > 0
      ? Math.min(
          100,
          Math.round(
            (updater.progress.downloaded / updater.progress.total) * 100
          )
        )
      : null
  const displayVersion = version ? versionLabel(version) : "—"
  return (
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
  )
}
