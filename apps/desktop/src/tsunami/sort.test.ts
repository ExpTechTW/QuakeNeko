import { expect, it } from "vitest"

import type { CoastZone } from "@/engine/tsunami.ts"
import { FIRST_ORDER, nextOrder, sortZones } from "./sort.ts"

function zone(
  id: string,
  name: string,
  name_en: string,
  height_m: number,
  arrival_s: number | null
): CoastZone {
  return {
    id,
    name,
    name_en,
    country: "JP",
    height_m,
    class: "jp_1_to_3",
    mean_m: height_m / 2,
    max_m: height_m * 1.5,
    max_lat: 0,
    max_lon: 0,
    arrival_s,
    points: 1,
  }
}

const ZONES = [
  zone("a", "岩手県", "Iwate", 1.2, 1800),
  zone("b", "宮城県", "Miyagi", 3.4, null),
  zone("c", "福島県", "Fukushima", 0.4, 2400),
]
const ids = (zones: CoastZone[]) => zones.map((z) => z.id).join("")

it("the highest comes first", () => {
  expect(ids(sortZones(ZONES, FIRST_ORDER, "zh-TW"))).toBe("bac")
})

it("a zone the wave did not reach is last either way", () => {
  const order = { column: "arrival_s", descending: false } as const
  expect(ids(sortZones(ZONES, order, "en"))).toBe("acb")
  expect(ids(sortZones(ZONES, { ...order, descending: true }, "en"))).toBe(
    "cab"
  )
})

it("names sort as they are shown", () => {
  const order = { column: "name", descending: false } as const
  expect(ids(sortZones(ZONES, order, "en"))).toBe("cab")
  expect(ZONES[0]!.id).toBe("a")
})

it("a click turns the column's order round, a new column starts its own way", () => {
  expect(nextOrder(FIRST_ORDER, "height_m").descending).toBe(false)
  expect(nextOrder(FIRST_ORDER, "max_m")).toEqual({
    column: "max_m",
    descending: true,
  })
  expect(nextOrder(FIRST_ORDER, "arrival_s").descending).toBe(false)
  expect(nextOrder(FIRST_ORDER, "name").descending).toBe(false)
})
