import type { EventCommand, EventView, MessageView } from "@/engine/client.ts"
import { useActions } from "@/state/provider.tsx"
import { cn } from "cn"
import { Beachball } from "./Beachball.tsx"
import { MessageLine, PanelSection, StaleBanner } from "./controls.tsx"
import { fixed, preferredMagnitude } from "./format.ts"
import {
  magnitudeSummary,
  staleBanners,
  type Section,
  type Translate,
} from "./panel.ts"

/** 3 規模: magnitude results (type, value, ±, stations) and CMT beachball. */
export function MagnitudeSection({
  event,
  t,
  open,
  message,
}: {
  event: EventView
  t: Translate
  open: boolean
  message: MessageView | null
  send: (section: Section, cmd: EventCommand) => void
}) {
  const actions = useActions()
  const stale = staleBanners(event).magnitudes
  const preferred = preferredMagnitude(event.magnitudes)

  return (
    <PanelSection
      id="magnitude"
      index={3}
      title={t("inspector.step_magnitude")}
      open={open}
      summary={open ? null : magnitudeSummary(event.magnitudes)}
      onToggle={() => actions.setEventPanel({ open: { magnitude: !open } })}
    >
      <MessageLine message={message} t={t} />
      {stale ? (
        <StaleBanner data="magnitudes" text={t("event.magnitudes_stale")} />
      ) : null}
      {event.magnitudes.length > 0 ? (
        <table
          data-magnitudes
          className={cn(
            "w-full table-fixed border-collapse font-mono tabular-nums",
            stale && "opacity-60"
          )}
        >
          <colgroup>
            <col />
            <col className="w-[56px]" />
            <col className="w-[56px]" />
            <col className="w-[56px]" />
          </colgroup>
          <thead>
            <tr className="h-5 font-sans text-[11px] text-muted-foreground">
              <th className="truncate text-left font-normal">
                {t("event.col_type")}
              </th>
              <th className="truncate text-right font-normal">
                {t("event.col_value")}
              </th>
              <th className="truncate text-right font-normal">±</th>
              <th className="truncate text-right font-normal">
                {t("event.col_stations")}
              </th>
            </tr>
          </thead>
          <tbody>
            {event.magnitudes.map((magnitude, index) => (
              <tr
                key={`${magnitude.mag_type}-${index}`}
                data-magnitude={magnitude.mag_type}
                className={cn(
                  "h-5",
                  preferred?.mag_type === magnitude.mag_type &&
                    preferred.value === magnitude.value &&
                    "font-semibold"
                )}
              >
                <td className="truncate">{magnitude.mag_type}</td>
                <td className="truncate text-right">
                  {fixed(magnitude.value, 2)}
                </td>
                <td className="truncate text-right">
                  {fixed(magnitude.uncertainty, 2)}
                </td>
                <td className="truncate text-right">{magnitude.n_used}</td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      {event.cmt ? (
        <div
          data-cmt-card
          className={cn(
            "mt-2 flex items-center gap-2.5 rounded-[3px] border bg-raised/50 p-2",
            stale && "opacity-60"
          )}
        >
          <Beachball
            mt={event.cmt.mt}
            plane1={event.cmt.plane1}
            plane2={event.cmt.plane2}
            size={54}
            className="shrink-0"
          />
          <div className="min-w-0 flex-1 font-mono text-[11px] leading-tight tabular-nums">
            <div className="flex items-center justify-between gap-1">
              <span className="font-semibold text-foreground">
                Mw* {fixed(event.cmt.mw, 2)}
              </span>
              <span className="rounded-[2px] border px-1 text-[10px] text-muted-foreground">
                {t("event.cmt_quality")} {event.cmt.quality}
              </span>
            </div>
            <div className="mt-0.5 text-[10px] text-muted-foreground">
              VR {event.cmt.vr !== null ? `${Math.round(event.cmt.vr * 100)}%` : "—"} · DC{" "}
              {Math.round(event.cmt.dc * 100)}% · {event.cmt.depth_km.toFixed(0)} km
            </div>
            <div className="mt-1 text-[10px] text-foreground/90">
              NP1 {Math.round(event.cmt.plane1.strike)}° /{" "}
              {Math.round(event.cmt.plane1.dip)}° /{" "}
              {Math.round(event.cmt.plane1.rake)}°
            </div>
            <div className="text-[10px] text-foreground/90">
              NP2 {Math.round(event.cmt.plane2.strike)}° /{" "}
              {Math.round(event.cmt.plane2.dip)}° /{" "}
              {Math.round(event.cmt.plane2.rake)}°
            </div>
            <div className="mt-0.5 text-[10px] text-muted-foreground">
              {event.cmt.n_sta} {t("event.col_stations")} · {event.cmt.band_lo}–
              {event.cmt.band_hi} Hz
            </div>
          </div>
        </div>
      ) : null}
    </PanelSection>
  )
}
