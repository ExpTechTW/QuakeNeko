import type { CoastZone } from "@/engine/tsunami.ts"
import { placeName } from "./text.ts"

export type ZoneColumn = "name" | "height_m" | "max_m" | "arrival_s"

export interface ZoneOrder {
  column: ZoneColumn
  descending: boolean
}

/** Highest first, as a reader looks for where the water is worst. */
export const FIRST_ORDER: ZoneOrder = {
  column: "height_m",
  descending: true,
}

/** The order after a click on a column's head. */
export function nextOrder(order: ZoneOrder, column: ZoneColumn): ZoneOrder {
  return order.column === column
    ? { column, descending: !order.descending }
    : { column, descending: column === "height_m" || column === "max_m" }
}

/** A stretch the wave did not reach comes last either way. */
export function sortZones(
  zones: readonly CoastZone[],
  { column, descending }: ZoneOrder,
  locale: string
): CoastZone[] {
  const sign = descending ? -1 : 1
  return zones.toSorted((a, b) => {
    if (column === "name") {
      return (
        sign * placeName(a, locale).localeCompare(placeName(b, locale), locale)
      )
    }
    const x = a[column]
    const y = b[column]
    if (x === null || y === null) {
      return x === y ? 0 : x === null ? 1 : -1
    }
    return sign * (x - y)
  })
}
