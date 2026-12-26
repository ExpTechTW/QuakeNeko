import { useEffect, useMemo, useRef, useState } from "react"

import { useTimeZone, type TimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { Segmented, SegmentedItem } from "@/components/ui/segmented.tsx"
import { Input } from "@/components/ui/input.tsx"
import { signed } from "@/event/format.ts"
import { fill } from "@/i18n/index.ts"
import { configActions, useConfig } from "@/state/config.ts"
import { useEngine, useLocale, useSessionSelector } from "@/state/provider.tsx"
import { Label } from "./ModalShell.tsx"

const ZONES: TimeZone[] = ["utc", "taipei"]

/** Settings → Time. */
export function TimeSettingsSection() {
  const { t } = useLocale()
  const { zone, setZone } = useTimeZone()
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
        <NtpServer />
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
function NtpServer() {
  const { t } = useLocale()
  const engine = useEngine()
  const config = useMemo(() => configActions(engine), [engine])
  const stored = useConfig((view) => view.time.ntp_server) ?? ""
  const {
    server: inUse,
    synced,
    offset_s: offsetS,
  } = useSessionSelector((state) => state.ntp)
  const [host, setHost] = useState(stored)
  const [invalid, setInvalid] = useState(false)
  const followed = useRef(stored)
  useEffect(() => {
    const before = followed.current
    followed.current = stored
    setHost((current) => (current === before ? stored : current))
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
            // The engine stores it (null: the built-in server) and points the
            // one clock at it, from any window (docs/STATE.md, "The clock").
            config
              .set("time", { ntp_server: trimmed === "" ? null : trimmed })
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
        <p data-ui="label" data-ntp-error className="text-ui-sm text-danger">
          {t("settings.ntp_invalid")}
        </p>
      ) : null}
      {inUse ? (
        <p
          data-ui="label"
          data-ntp-in-use
          className="truncate font-mono text-ui-sm text-muted-foreground"
        >
          {fill(t("settings.ntp_in_use"), { server: inUse })}
        </p>
      ) : null}
      <p
        data-ui="label"
        data-ntp-status
        className="text-ui-sm text-muted-foreground"
      >
        {status}
      </p>
    </div>
  )
}
