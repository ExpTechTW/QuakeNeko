import type {
  CoastPoint,
  CoastZone,
  TsunamiArea,
  TsunamiField,
  TsunamiGauge,
  TsunamiSetup,
} from "./tsunami.ts"
import PLACES from "./tsunamiMockPlaces.json" with { type: "json" }
import { coastClass } from "@/lib/tsunamiScale.ts"

/**
 * A made-up sea for the mock engine: islands as ellipses, depths that grow away
 * from them and a wave given by formulas. It has the shapes the page must draw
 * and no meaning beyond that.
 */

const RAD = Math.PI / 180
const KM = 6371 * RAD

/** An island: its middle, half its length and width in km, its long axis. */
interface Island {
  id: string
  name: string
  name_en: string
  country: string
  lon: number
  lat: number
  long: number
  wide: number
  axis: number
}

// A function, so that the app's bundle leaves the places out with the mock.
const islands = (): readonly Island[] => PLACES.islands

/** Kilometres east and north of a place, along and across an axis. */
function along(
  lon: number,
  lat: number,
  at: { lon: number; lat: number },
  axis: number
): [number, number] {
  const east = (lon - at.lon) * KM * Math.cos(at.lat * RAD)
  const north = (lat - at.lat) * KM
  const [s, c] = [Math.sin(axis * RAD), Math.cos(axis * RAD)]
  return [east * s + north * c, east * c - north * s]
}

/** Kilometres from the nearest coast, negative on land. */
function offshore(lon: number, lat: number): number {
  // The continent lies west of a slanting line.
  let nearest = (lon - (118.3 + (lat - 24) * 0.55)) * 90
  for (const island of islands()) {
    const [x, y] = along(lon, lat, island, island.axis)
    const ratio = Math.hypot(x / island.long, y / island.wide)
    nearest = Math.min(nearest, (ratio - 1) * island.wide * 1.6)
  }
  return nearest
}

/** Metres, positive down; the land rises a little inland. */
export function depthAt(lon: number, lat: number): number {
  const km = offshore(lon, lat)
  if (km <= 0) {
    return Math.max(-900, km * 12 - 2)
  }
  const shelf = lon < 122.5 + (lat - 25) * 0.7 && lat > 24.8 ? 0.05 : 1
  return 4 + 5200 * (1 - Math.exp(-km / 120)) * shelf
}

/** The wave of a setup: its size, its way and its period. */
export class MockWave {
  private readonly at: { lon: number; lat: number }
  private readonly strike: number
  private readonly half: [number, number]
  readonly height: number

  constructor(setup: TsunamiSetup) {
    const fault = setup.faults[0]!
    this.at = { lon: setup.lon, lat: setup.lat }
    this.strike = fault.strike
    this.half = [fault.length_km / 2, Math.max(10, fault.width_km / 2)]
    this.height = fault.slip_m * 0.45
  }

  /** Seconds the wave takes to a place, slower on a shelf. */
  arrival(lon: number, lat: number): number {
    const [x, y] = along(lon, lat, this.at, this.strike)
    const outside = Math.max(
      0,
      Math.hypot(x, y) - (this.half[0] + this.half[1]) / 2
    )
    const depth = Math.max(4, depthAt(lon, lat))
    return outside / 0.19 + (depth < 400 ? (1 - depth / 400) * 900 : 0)
  }

  /** The crest that passes a place: less far away, more in shallow water. */
  crest(lon: number, lat: number): number {
    const [x, y] = along(lon, lat, this.at, this.strike)
    const far = Math.hypot(x, y)
    const across = far === 0 ? 1 : Math.abs(y) / far
    const depth = Math.max(4, depthAt(lon, lat))
    return (
      (this.height *
        (0.25 + 0.75 * across) *
        Math.min(3, (4000 / depth) ** 0.25)) /
      Math.sqrt(1 + far / (this.half[1] * 2))
    )
  }

  uplift(lon: number, lat: number): number {
    const [x, y] = along(lon, lat, this.at, this.strike)
    const [u, v] = [x / this.half[0], y / this.half[1]]
    return (
      this.height * Math.exp(-(u ** 4)) * 2.3 * -(v - 0.35) * Math.exp(-v * v)
    )
  }

  surface(lon: number, lat: number, seconds: number): number {
    const still = this.uplift(lon, lat) * Math.exp(-seconds / 240)
    const phase = (seconds - this.arrival(lon, lat)) / 1100
    if (phase < 0) {
      return still
    }
    const rise = Math.min(1, phase * 6) * Math.min(1, seconds / 300)
    return (
      still +
      this.crest(lon, lat) *
        rise *
        Math.cos(phase * 2 * Math.PI - 1) *
        Math.exp(-phase / 2.5)
    )
  }

  value(
    field: TsunamiField,
    lon: number,
    lat: number,
    seconds: number,
    duration: number
  ): number {
    const depth = depthAt(lon, lat)
    if (field === "depth") {
      return depth > 0 ? depth : Number.NaN
    }
    if (depth <= 0 && field !== "uplift") {
      return Number.NaN
    }
    const reached = this.arrival(lon, lat) <= duration
    switch (field) {
      case "surface":
        return this.surface(lon, lat, seconds)
      case "max_eta":
        return reached
          ? Math.max(this.crest(lon, lat), this.uplift(lon, lat))
          : 0
      case "min_eta":
        return reached ? -0.7 * this.crest(lon, lat) : 0
      case "arrival_s":
        return reached && this.crest(lon, lat) > 0.01
          ? this.arrival(lon, lat)
          : Number.NaN
      case "max_speed":
        return reached ? this.crest(lon, lat) * Math.sqrt(9.81 / depth) : 0
      default:
        return this.uplift(lon, lat)
    }
  }

  /** The bytes of `tsunami_field`. */
  picture(
    field: TsunamiField,
    area: TsunamiArea,
    width: number,
    seconds: number,
    duration: number
  ): ArrayBuffer {
    const y = (lat: number) => Math.log(Math.tan(Math.PI / 4 + (lat * RAD) / 2))
    const [top, bottom] = [y(area.north), y(area.south)]
    const height = Math.max(
      1,
      Math.round(((top - bottom) / ((area.east - area.west) * RAD)) * width)
    )
    const bytes = new ArrayBuffer(64 + width * height * 4)
    const head = new DataView(bytes)
    const time = field === "surface" ? seconds : Number.NaN
    ;[
      area.west,
      area.east,
      area.south,
      area.north,
      width,
      height,
      time,
      0,
    ].forEach((v, i) => head.setFloat64(i * 8, v, true))
    const data = new Float32Array(bytes, 64)
    for (let r = 0; r < height; r += 1) {
      const lat =
        Math.atan(Math.sinh(top - ((r + 0.5) / height) * (top - bottom))) / RAD
      for (let c = 0; c < width; c += 1) {
        const lon = area.west + ((c + 0.5) / width) * (area.east - area.west)
        data[r * width + c] = this.value(field, lon, lat, seconds, duration)
      }
    }
    return bytes
  }
}

function inside({ west, east, south, north }: TsunamiArea) {
  return ({ lon, lat }: { lon: number; lat: number }) =>
    lon > west && lon < east && lat > south && lat < north
}

function coastOf(
  island: Island,
  count: number
): { lon: number; lat: number }[] {
  const [s, c] = [Math.sin(island.axis * RAD), Math.cos(island.axis * RAD)]
  return Array.from({ length: count }, (_, i) => {
    const angle = (i / count) * 2 * Math.PI
    const x = Math.cos(angle) * island.long
    const y = Math.sin(angle) * island.wide
    return {
      lon: island.lon + (x * s + y * c) / (KM * Math.cos(island.lat * RAD)),
      lat: island.lat + (x * c - y * s) / KM,
    }
  })
}

/** The engine's class of a zone's height, `coast::height_class`. */
function classOf(country: string, height: number): string {
  if (country === "TW") {
    return height >= 3
      ? "tw_over_3"
      : height >= 1
        ? "tw_1_to_3"
        : height >= 0.3
          ? "tw_0_3_to_1"
          : "tw_under_0_3"
  }
  return [
    "jp_under_0_2",
    "jp_0_2_to_1",
    "jp_1_to_3",
    "jp_3_to_5",
    "jp_5_to_10",
    "jp_over_10",
  ][coastClass(height)]!
}

/** The stretches of coast in the outer area and their points. */
export function mockCoast(
  setup: TsunamiSetup,
  wave: MockWave
): { coast: CoastPoint[]; zones: CoastZone[] } {
  const covers = inside(setup.grids[0]!.area)
  const coast: CoastPoint[] = []
  const zones: CoastZone[] = []
  for (const island of islands()) {
    const count = Math.max(8, Math.round(island.long / 3))
    const points = coastOf(island, count).map(({ lon, lat }) => {
      const arrival = wave.arrival(lon, lat)
      const reached = arrival <= setup.duration_s
      return {
        lon,
        lat,
        height_m: reached
          ? wave.crest(lon, lat) * (1.1 + 0.5 * Math.sin(lon * 40 + lat * 60))
          : 0,
        arrival_s: reached ? arrival : null,
        cell_km: 0.9,
      }
    })
    const sides = island.long > 60 ? 4 : 1
    for (let k = 0; k < sides; k += 1) {
      const part = points
        .slice(
          Math.floor((k * count) / sides),
          Math.floor(((k + 1) * count) / sides)
        )
        .filter(covers)
      if (part.length === 0) {
        continue
      }
      coast.push(...part)
      const top = part.reduce((a, b) => (b.height_m > a.height_m ? b : a))
      const times = part.map((p) => p.arrival_s).filter((time) => time !== null)
      const mean = part.reduce((sum, p) => sum + p.height_m, 0) / part.length
      const height = (mean + top.height_m) / 2
      const side = sides === 1 ? { name: "", name_en: "" } : PLACES.sides[k]!
      zones.push({
        id: `${island.id}-${k}`,
        name: `${island.name}${side.name && `\u00a0${side.name}`}`,
        name_en: [island.name_en || island.name, side.name_en]
          .filter((part) => part !== "")
          .join(", "),
        country: island.country,
        height_m: height,
        class: classOf(island.country, height),
        mean_m: mean,
        max_m: top.height_m,
        max_lat: top.lat,
        max_lon: top.lon,
        arrival_s: times.length === 0 ? null : Math.min(...times),
        points: part.length,
      })
    }
  }
  return { coast, zones }
}

export function mockGauges(
  setup: TsunamiSetup,
  wave: MockWave
): TsunamiGauge[] {
  const covers = inside(setup.grids[0]!.area)
  const step = 60
  const count = Math.floor(setup.duration_s / step) + 1
  return [
    ...setup.gauges.map((g) => ({ ...g, id: "", name_en: "" })),
    ...PLACES.stations,
  ]
    .filter(covers)
    .map(({ id, name, name_en, lat, lon }) => {
      const eta = Array.from({ length: count }, (_, i) => {
        const v =
          wave.surface(lon, lat, i * step) *
          (1 + 0.35 * Math.sin((i * step) / 370 + lon))
        return Number(v.toFixed(4))
      })
      const top = eta.reduce((best, v, i) => (v > eta[best]! ? i : best), 0)
      const arrival = wave.arrival(lon, lat)
      return {
        id,
        name,
        name_en,
        lat,
        lon,
        cell_lat: lat,
        cell_lon: lon,
        distance_km: 0.8,
        depth_m: Math.max(4, depthAt(lon, lat)),
        cell_km: 0.9,
        step_s: step,
        eta,
        arrival_s: arrival <= setup.duration_s ? arrival : null,
        max_m: eta[top]!,
        max_time_s: top * step,
        min_m: Math.min(...eta),
      }
    })
}
