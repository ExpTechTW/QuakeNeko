import type { EventView } from "@/engine/client.ts"
import { cn } from "cn"
import { Beachball } from "./Beachball.tsx"
import { StaleBanner } from "./controls.tsx"
import { fixed, preferredMagnitude } from "./format.ts"
import { staleBanners, type Translate } from "./panel.ts"

/**
 * Magnitudes table (ML, Mw, Md, mb…) + CMT focal mechanism beachball card,
 * rendered inside the Overview sub-tab when computed.
 */
export function MagnitudeCard({
  event,
  t,
}: {
  event: EventView
  t: Translate
}) {
  const stale = staleBanners(event).magnitudes
  const preferred = preferredMagnitude(event.magnitudes)
  const hasContent = event.magnitudes.length > 0 || event.cmt !== null

  if (!hasContent && !stale) {
    return null
  }

  return (
    <section className="flex flex-col gap-2 rounded-[5px] border bg-panel p-2.5">
      <h3 className="text-[11px] font-medium text-muted-foreground">
        {t("inspector.step_magnitude")}
      </h3>
      {stale ? (
        <StaleBanner data="magnitudes" text={t("event.magnitudes_stale")} />
      ) : null}
      {event.magnitudes.length > 0 ? (
        <table
          data-magnitudes
          className={cn(
            "w-full table-fixed border-collapse font-mono text-[11px] tabular-nums",
            stale && "opacity-60"
          )}
        >
          <colgroup>
            <col />
            <col className="w-[54px]" />
            <col className="w-[54px]" />
            <col className="w-[46px]" />
          </colgroup>
          <thead>
            <tr className="h-5 border-b font-sans text-[10px] text-muted-foreground">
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
            {event.magnitudes.map((magnitude, index) => {
              const isPreferred =
                preferred?.mag_type === magnitude.mag_type &&
                preferred.value === magnitude.value
              return (
                <tr
                  key={`${magnitude.mag_type}-${index}`}
                  data-magnitude={magnitude.mag_type}
                  className={cn(
                    "h-6 border-b border-border/30 last:border-b-0",
                    isPreferred && "font-semibold text-foreground"
                  )}
                >
                  <td className="truncate">{magnitude.mag_type}</td>
                  <td className="truncate text-right">
                    {fixed(magnitude.value, 2)}
                  </td>
                  <td className="truncate text-right text-muted-foreground">
                    {fixed(magnitude.uncertainty, 2)}
                  </td>
                  <td className="truncate text-right text-muted-foreground">
                    {magnitude.n_used}
                  </td>
                </tr>
              )
            })}
          </tbody>
        </table>
      ) : null}
      {event.cmt ? (
        <div
          data-cmt-card
          className={cn(
            "flex items-center gap-2.5 rounded-[4px] border bg-raised/50 p-2",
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
              VR{" "}
              {event.cmt.vr !== null
                ? `${Math.round(event.cmt.vr * 100)}%`
                : "—"}{" "}
              · DC {Math.round(event.cmt.dc * 100)}% ·{" "}
              {event.cmt.depth_km.toFixed(0)} km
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
    </section>
  )
}
