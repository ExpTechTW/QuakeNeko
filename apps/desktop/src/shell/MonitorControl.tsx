import type { ReactNode } from "react"
import { Popover } from "@base-ui/react/popover"
import { ChevronDownIcon } from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import {
  clockText,
  countText,
  monitorActive,
  monitorStateKey,
  monitorTone,
  msText,
  secondsText,
  stationsText,
  windowText,
  type MonitorTone,
} from "@/monitor/format.ts"
import { useEngine, useLocale, useSessionSelector } from "@/state/provider.tsx"
import { cn } from "cn"
import { MENU_POPUP, MENU_POSITIONER } from "./menu.ts"

export const TONE_CLASS: Record<MonitorTone, string> = {
  ok: "bg-ok",
  off: "bg-dim",
  warn: "bg-warn",
  danger: "bg-danger",
}

/**
 * The top bar's monitor control (docs/DESIGN.md, "Auto monitor", UI): LED,
 * `自動監測 · 運作中`, and a popover with Start/Stop and the engine's
 * measured values. Before the engine reports, the state reads `—`.
 */
export function MonitorControl() {
  const { t } = useLocale()
  // The trigger shows the state and whether a replay runs; the report's
  // other values (a replay's moving clock among them) live in the popover.
  const state = useSessionSelector((session) => session.monitor?.state ?? null)
  const replaying = useSessionSelector(
    (session) => (session.monitor?.replay ?? null) !== null
  )
  const tone = monitorTone(state)
  const stateKey = monitorStateKey(state)
  const word = stateKey ? t(stateKey) : "—"
  return (
    <Popover.Root>
      <Popover.Trigger
        data-ui="control"
        data-monitor-control
        data-state={state ?? "unknown"}
        title={t("monitor.control_tip")}
        className="flex h-[22px] min-w-0 shrink-0 items-center gap-1.5 rounded-[3px] px-1.5 hover:bg-raised"
      >
        <span
          data-led="monitor"
          data-tone={tone}
          className={cn("size-1.5 shrink-0 rounded-full", TONE_CLASS[tone])}
        />
        <span className="whitespace-nowrap">{t("monitor.label")}</span>
        <span aria-hidden className="text-dim">
          ·
        </span>
        <span
          data-monitor-state
          className={cn(
            "whitespace-nowrap",
            state === "error" ? "text-danger" : "text-muted-foreground"
          )}
        >
          {word}
        </span>
        {replaying ? (
          <span
            data-monitor-replaying
            className="whitespace-nowrap text-accent"
          >
            {t("monitor.replay")}
          </span>
        ) : null}
        <ChevronDownIcon className="size-3 shrink-0 text-muted-foreground" />
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Positioner
          className={MENU_POSITIONER}
          align="start"
          sideOffset={4}
        >
          <Popover.Popup
            data-monitor-popover
            className={cn(MENU_POPUP, "w-64 p-2")}
          >
            <MonitorDetails />
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  )
}

function Row({
  id,
  label,
  children,
}: {
  id: string
  label: string
  children: ReactNode
}) {
  return (
    <>
      <dt className="text-muted-foreground">{label}</dt>
      <dd data-monitor-value={id} className="text-right font-mono">
        {children}
      </dd>
    </>
  )
}

function MonitorDetails() {
  const { t } = useLocale()
  const monitor = useSessionSelector((state) => state.monitor)
  const engine = useEngine()
  const { offsetSeconds } = useTimeZone()
  const state = monitor?.state ?? null
  const active = monitorActive(state)
  const stateKey = monitorStateKey(state)
  const replay = monitor?.replay ?? null
  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-center gap-2">
        <span
          className={cn(
            "size-1.5 shrink-0 rounded-full",
            TONE_CLASS[monitorTone(state)]
          )}
        />
        <span
          data-monitor-popover-state
          className={cn(
            "min-w-0 flex-1 truncate",
            state === "error" && "text-danger"
          )}
        >
          {t("monitor.label")} · {stateKey ? t(stateKey) : "—"}
        </span>
        <Button
          data-monitor-toggle={active ? "stop" : "start"}
          size="xs"
          variant={active ? "outline" : "default"}
          onClick={() => {
            void engine
              .monitor({ type: active ? "monitor_stop" : "monitor_start" })
              .catch(() => undefined)
          }}
        >
          {active ? t("monitor.stop") : t("monitor.start")}
        </Button>
      </div>
      {monitor === null ? (
        <p
          data-monitor-unreported
          className="text-[11px] text-muted-foreground"
        >
          {t("monitor.not_reported")}
        </p>
      ) : null}
      {monitor?.error ? (
        <p
          data-monitor-error
          role="alert"
          className="text-[11px] break-words text-danger"
        >
          {monitor.error}
        </p>
      ) : null}
      {replay ? (
        <div
          data-monitor-replay
          className="flex flex-col gap-0.5 rounded-[3px] border border-accent/40 px-1.5 py-1 text-[11px]"
        >
          <span className="flex items-center justify-between gap-2">
            <span className="text-accent">{t("monitor.replay")}</span>
            <span data-monitor-replay-now className="font-mono">
              {clockText(replay.now, offsetSeconds)}
            </span>
          </span>
          <span className="flex items-center justify-between gap-2">
            <span className="text-muted-foreground">
              {t("monitor.replay_window")}
            </span>
            <span data-monitor-replay-window className="font-mono">
              {windowText(replay.t0, replay.t1, offsetSeconds)}
            </span>
          </span>
        </div>
      ) : null}
      <dl className="grid grid-cols-[1fr_auto] gap-x-3 gap-y-0.5 border-t pt-2">
        <Row id="stations" label={t("monitor.stations")}>
          {monitor
            ? stationsText(monitor.stations_live, monitor.stations_total)
            : "—"}
        </Row>
        <Row id="last_cycle" label={t("monitor.last_cycle")}>
          {clockText(monitor?.last_cycle_at ?? null, offsetSeconds)}
        </Row>
        <Row id="cycle_ms" label={t("monitor.cycle_ms")}>
          {msText(monitor?.cycle_ms ?? null)}
        </Row>
        <Row id="lag" label={t("monitor.lag")}>
          {secondsText(monitor?.lag_s ?? null)}
        </Row>
        <Row id="picks_10m" label={t("monitor.picks_10m")}>
          {countText(monitor?.picks_10m ?? null)}
        </Row>
        <Row id="events_today" label={t("monitor.events_today")}>
          {countText(monitor?.events_today ?? null)}
        </Row>
      </dl>
    </div>
  )
}
