import type { Station } from "@/engine/client.ts"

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
