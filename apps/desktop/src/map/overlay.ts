import type { CatalogItem, Station } from "@/engine/client.ts"

export interface PointCollection {
  type: "FeatureCollection"
  features: {
    type: "Feature"
    geometry: { type: "Point"; coordinates: [number, number] }
    properties: { code: string }
  }[]
}

const EMPTY: PointCollection = { type: "FeatureCollection", features: [] }

function finite(value: number | null | undefined): value is number {
  return typeof value === "number" && Number.isFinite(value)
}

/** One circle per station that has coordinates. The code is `NET.STA`. */
export function stationCollection(stations: Station[]): PointCollection {
  return {
    type: "FeatureCollection",
    features: stations.flatMap((station) => {
      if (!finite(station.lat) || !finite(station.lon)) {
        return []
      }
      return [
        {
          type: "Feature" as const,
          geometry: {
            type: "Point" as const,
            coordinates: [station.lon, station.lat],
          },
          properties: { code: `${station.id.net}.${station.id.sta}` },
        },
      ]
    }),
  }
}

/**
 * Circle radius in CSS pixels. `4 + 3·(M − 3)`, clamped to 4..18.
 * A missing magnitude is the minimum.
 */
export function catalogRadius(magnitude: number | null): number {
  if (magnitude === null || !Number.isFinite(magnitude)) {
    return 4
  }
  return Math.min(18, Math.max(4, 4 + 3 * (magnitude - 3)))
}

export interface CatalogCollection {
  type: "FeatureCollection"
  features: {
    type: "Feature"
    geometry: { type: "Point"; coordinates: [number, number] }
    properties: {
      id: string
      magnitude: number | null
      time: number
      place: string
      radius: number
    }
  }[]
}

/** One circle per catalogue earthquake that has a finite position. */
export function catalogCollection(items: CatalogItem[]): CatalogCollection {
  return {
    type: "FeatureCollection",
    features: items.flatMap((item) => {
      if (!finite(item.lat) || !finite(item.lon)) {
        return []
      }
      const magnitude = finite(item.magnitude) ? item.magnitude : null
      return [
        {
          type: "Feature" as const,
          geometry: {
            type: "Point" as const,
            coordinates: [item.lon, item.lat] as [number, number],
          },
          properties: {
            id: item.id,
            magnitude,
            time: item.time,
            place: item.place,
            radius: catalogRadius(magnitude),
          },
        },
      ]
    }),
  }
}

/** The epicentre, or nothing when it has not been located. */
export function originCollection(
  origin: { lat: number | null; lon: number | null } | null
): PointCollection {
  if (!origin || !finite(origin.lat) || !finite(origin.lon)) {
    return EMPTY
  }
  return {
    type: "FeatureCollection",
    features: [
      {
        type: "Feature",
        geometry: { type: "Point", coordinates: [origin.lon, origin.lat] },
        properties: { code: "" },
      },
    ],
  }
}
