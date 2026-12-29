import { useMemo, useState } from "react"
import { ArrowDownIcon, ArrowUpIcon } from "lucide-react"

import type { CoastZone } from "@/engine/tsunami.ts"
import type { ThemeName } from "@/lib/tokens.ts"
import { zoneClass } from "@/lib/tsunamiScale.ts"
import { localStamp } from "@/event/format.ts"
import { useLocale } from "@/state/provider.tsx"
import { cn } from "cn"
import { ClassDot } from "./Legend.tsx"
import { heightText } from "./MapReadout.tsx"
import { FIRST_ORDER, nextOrder, sortZones, type ZoneColumn } from "./sort.ts"
import { afterText, countryName, placeName } from "./text.ts"

/** The class has the order of the height, so it sorts by it. */
const COLUMNS: {
  id: ZoneColumn | "class"
  sort: ZoneColumn
  label: string
  right: boolean
}[] = [
  { id: "name", sort: "name", label: "tsunami.col_zone", right: false },
  {
    id: "height_m",
    sort: "height_m",
    label: "tsunami.col_height_m",
    right: true,
  },
  { id: "class", sort: "height_m", label: "tsunami.col_class_m", right: true },
  { id: "max_m", sort: "max_m", label: "tsunami.col_max_m", right: true },
  {
    id: "arrival_s",
    sort: "arrival_s",
    label: "tsunami.col_arrival",
    right: true,
  },
]

/** 沿岸分區: the height at each stretch of coast and when the wave comes. */
export function ZonesTable({
  zones,
  origin,
  offsetSeconds,
  floods,
  theme,
}: {
  zones: readonly CoastZone[]
  /** The origin time, for the clock of the arrivals; null when not known. */
  origin: number | null
  offsetSeconds: number
  /** Whether the model floods land: its heights at the coast are read as they are. */
  floods: boolean
  theme: ThemeName
}) {
  const { t, locale } = useLocale()
  const [order, setOrder] = useState(FIRST_ORDER)
  const sorted = useMemo(
    () => sortZones(zones, order, locale),
    [zones, order, locale]
  )
  if (zones.length === 0) {
    return (
      <p className="p-3 text-ui-sm text-muted-foreground">
        {t("tsunami.zones_none")}
      </p>
    )
  }
  const Arrow = order.descending ? ArrowDownIcon : ArrowUpIcon
  return (
    <div>
      <table data-tsunami-zones className="w-full text-ui-sm">
        <thead className="sticky top-0 z-[1] bg-panel">
          <tr className="border-b">
            {COLUMNS.map(({ id, sort, label, right }) => (
              <th
                key={id}
                scope="col"
                aria-sort={
                  order.column !== id
                    ? "none"
                    : order.descending
                      ? "descending"
                      : "ascending"
                }
                className={cn(
                  "p-0 font-medium",
                  right ? "text-right" : "text-left"
                )}
              >
                <button
                  type="button"
                  tabIndex={0}
                  data-ui="control"
                  data-sort={id}
                  className={cn(
                    "inline-flex h-(--list-row) items-center gap-1 px-3 text-muted-foreground hover:text-foreground",
                    right && "flex-row-reverse"
                  )}
                  onClick={() => setOrder(nextOrder(order, sort))}
                >
                  {t(label)}
                  {order.column === id ? (
                    <Arrow aria-hidden="true" className="size-3" />
                  ) : null}
                </button>
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {sorted.map((zone) => {
            const { cls, label } = zoneClass(zone)
            return (
              <tr
                key={zone.id}
                data-zone={zone.id}
                className="h-(--list-row) border-b hover:bg-raised"
              >
                <td className="px-3">
                  <span className="flex items-center gap-2">
                    <ClassDot cls={cls} theme={theme} />
                    {placeName(zone, locale)}
                    <span className="text-micro text-muted-foreground">
                      {countryName(zone.country, locale)}
                    </span>
                  </span>
                </td>
                <td className="px-3 text-right font-mono">
                  {heightText(zone.height_m)}
                </td>
                <td
                  data-zone-class={zone.class}
                  className="px-3 text-right font-mono whitespace-nowrap"
                >
                  {label}
                </td>
                <td className="px-3 text-right font-mono">
                  {heightText(zone.max_m)}
                </td>
                <td className="px-3 text-right font-mono whitespace-nowrap">
                  {zone.arrival_s === null ? (
                    <span className="font-sans text-muted-foreground">
                      {t("tsunami.not_arrived")}
                    </span>
                  ) : (
                    <>
                      T+{afterText(zone.arrival_s)}
                      {origin === null ? null : (
                        <span className="pl-2 text-muted-foreground">
                          {localStamp(
                            origin + zone.arrival_s,
                            offsetSeconds
                          ).slice(5, 16)}
                        </span>
                      )}
                    </>
                  )}
                </td>
              </tr>
            )
          })}
        </tbody>
      </table>
      <p className="px-3 py-2 text-micro text-muted-foreground">
        {t("tsunami.zones_note")}{" "}
        {t(floods ? "tsunami.coast_read" : "tsunami.coast_green")}
      </p>
    </div>
  )
}
