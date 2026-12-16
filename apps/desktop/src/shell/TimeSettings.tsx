import { useEffect, useRef, useState } from "react"

import type { TimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { Segmented, SegmentedItem } from "@/components/ui/segmented.tsx"
import { Input } from "@/components/ui/input.tsx"
import { signed } from "@/event/format.ts"
import { fill } from "@/i18n/index.ts"
import type { ConfigActions } from "@/state/config.ts"
import { useLocale } from "@/state/provider.tsx"
import { Label } from "./ModalShell.tsx"

const ZONES: TimeZone[] = ["utc", "taipei"]

/** Settings → Time. `SettingsModal` reads the values. */
export function TimeSettingsSection({
  zone,
  setZone,
  ntpConfigured,
  ntpServer,
  ntpSynced,
  ntpOffsetS,
  config,
}: {
  zone: TimeZone
  setZone: (zone: TimeZone) => void
  ntpConfigured: string | null
  ntpServer: string
  ntpSynced: boolean
  ntpOffsetS: number
  config: ConfigActions
}) {
  const { t } = useLocale()
  return (
    <>
      <Label>{t("settings.timezone")}</Label>
      <Segmented<TimeZone>
        aria-label={t("settings.timezone")}
        data-timezone={zone}
        value={zone}
        className="mt-1 flex flex-wrap gap-1"
      >
        {ZONES.map((item) => (
          <SegmentedItem
            key={item}
            value={item}
            data-ui="control"
            onClick={() => setZone(item)}
          >
            {t(
              item === "utc"
                ? "settings.timezone_utc"
                : "settings.timezone_taipei"
            )}
          </SegmentedItem>
        ))}
      </Segmented>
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
