import type {
  FieldPicture,
  TsunamiArea,
  TsunamiFault,
} from "@/engine/tsunami.ts"

/** Places, rectangles and pictures of a simulation on a Web Mercator map. */

type LonLat = [number, number]

const RAD = Math.PI / 180
const KM_PER_DEGREE = 6371 * RAD

/** Web Mercator's y of a latitude: 0 at the equator, growing northwards. */
export function mercatorY(lat: number): number {
  return Math.log(Math.tan(Math.PI / 4 + (lat * RAD) / 2))
}

/** `area` moved by whole turns so that its middle lies in −180…180. */
export function onMap<T extends TsunamiArea>(area: T): T {
  const turn = 360 * Math.floor(((area.west + area.east) / 2 + 180) / 360)
  return turn === 0
    ? area
    : { ...area, west: area.west - turn, east: area.east - turn }
}

/** A picture's corners as MapLibre takes them: clockwise from the north-west. */
export function imageCorners(
  area: TsunamiArea
): [LonLat, LonLat, LonLat, LonLat] {
  const { west, east, south, north } = onMap(area)
  return [
    [west, north],
    [east, north],
    [east, south],
    [west, south],
  ]
}

/** The longitude equal to `lon` that is nearest to `middle`. */
export function lonNear(lon: number, middle: number): number {
  return lon + 360 * Math.round((middle - lon) / 360)
}

/** The value of `picture` at a place; null outside it or where it has none. */
export function valueAt(
  picture: FieldPicture,
  lon: number,
  lat: number
): number | null {
  const { west, east, south, north, width, height, data } = picture
  const x = (lonNear(lon, (west + east) / 2) - west) / (east - west)
  const top = mercatorY(north)
  const y = (top - mercatorY(lat)) / (top - mercatorY(south))
  if (!(x >= 0 && x < 1 && y >= 0 && y < 1)) {
    return null
  }
  const value = data[Math.floor(y * height) * width + Math.floor(x * width)]
  return value !== undefined && Number.isFinite(value) ? value : null
}

/** The value of the finest picture that has one; the outer grid comes first. */
export function finestValue(
  pictures: readonly FieldPicture[],
  lon: number,
  lat: number
): number | null {
  for (let i = pictures.length - 1; i >= 0; i -= 1) {
    const value = valueAt(pictures[i]!, lon, lat)
    if (value !== null) {
      return value
    }
  }
  return null
}

function closed(ring: LonLat[]): LonLat[] {
  return [...ring, ring[0]!]
}

export function areaRing(area: TsunamiArea): LonLat[] {
  return closed(imageCorners(area))
}

/**
 * The rectangle of a fault seen from above: its corners from the start of the
 * upper edge along the strike, then back along the lower edge. The first two
 * are the upper edge.
 */
export function faultRing(fault: TsunamiFault): LonLat[] {
  const strike = fault.strike * RAD
  const across = fault.width_km * Math.cos(fault.dip * RAD)
  // Kilometres north and east for a way along the strike and down the dip.
  const at = (along: number, down: number): LonLat => {
    const north = along * Math.cos(strike) - down * Math.sin(strike)
    const east = along * Math.sin(strike) + down * Math.cos(strike)
    return [
      fault.lon + east / (KM_PER_DEGREE * Math.cos(fault.lat * RAD)),
      fault.lat + north / KM_PER_DEGREE,
    ]
  }
  const start = fault.reference === "top_corner" ? 0 : -fault.length_km / 2
  const top = fault.reference === "centre" ? -across / 2 : 0
  const end = start + fault.length_km
  const bottom = top + across
  return closed([
    at(start, top),
    at(end, top),
    at(end, bottom),
    at(start, bottom),
  ])
}

/**
 * The moment tensor of slip on a plane, for the beachball: north, east, down
 * (`[nn, ee, dd, ne, nd, ed]`), of unit moment. Aki & Richards (2002), 4.89.
 */
export function doubleCouple(
  strike: number,
  dip: number,
  rake: number
): [number, number, number, number, number, number] {
  const [ss, cs] = [Math.sin(strike * RAD), Math.cos(strike * RAD)]
  const [s2s, c2s] = [Math.sin(2 * strike * RAD), Math.cos(2 * strike * RAD)]
  const [sd, cd] = [Math.sin(dip * RAD), Math.cos(dip * RAD)]
  const [s2d, c2d] = [Math.sin(2 * dip * RAD), Math.cos(2 * dip * RAD)]
  const [sr, cr] = [Math.sin(rake * RAD), Math.cos(rake * RAD)]
  return [
    -(sd * cr * s2s + s2d * sr * ss * ss),
    sd * cr * s2s - s2d * sr * cs * cs,
    s2d * sr,
    sd * cr * c2s + 0.5 * s2d * sr * s2s,
    -(cd * cr * cs + c2d * sr * ss),
    -(cd * cr * ss - c2d * sr * cs),
  ]
}

/** The other nodal plane of a mechanism: strike, dip and rake in degrees. */
export function auxiliaryPlane(
  strike: number,
  dip: number,
  rake: number
): { strike: number; dip: number; rake: number } {
  const [ss, cs] = [Math.sin(strike * RAD), Math.cos(strike * RAD)]
  const [sd, cd] = [Math.sin(dip * RAD), Math.cos(dip * RAD)]
  const [sr, cr] = [Math.sin(rake * RAD), Math.cos(rake * RAD)]
  // The slip is the normal of the other plane, and the normal its slip.
  let slip = [cr * cs + cd * sr * ss, cr * ss - cd * sr * cs, -sr * sd]
  let normal = [-sd * ss, sd * cs, -cd]
  if (slip[2]! > 0) {
    slip = slip.map((v) => -v)
    normal = normal.map((v) => -v)
  }
  const [n, e, d] = slip as [number, number, number]
  const otherDip = Math.acos(Math.min(1, Math.max(-1, -d)))
  const otherStrike = Math.atan2(-n, e)
  const horizontal =
    normal[0]! * Math.cos(otherStrike) + normal[1]! * Math.sin(otherStrike)
  const up = -normal[2]! / Math.max(Math.sin(otherDip), 1e-9)
  return {
    strike: (((otherStrike / RAD) % 360) + 360) % 360,
    dip: otherDip / RAD,
    rake: Math.atan2(up, horizontal) / RAD,
  }
}

/** The faults and as much sea again on every side. */
export function sourceArea(
  faults: readonly TsunamiFault[]
): TsunamiArea | null {
  const first = faults[0]
  if (first === undefined) {
    return null
  }
  const corners = faults.flatMap((fault) =>
    faultRing({ ...fault, lon: lonNear(fault.lon, first.lon) })
  )
  const lons = corners.map(([lon]) => lon)
  const lats = corners.map(([, lat]) => lat)
  const [west, east] = [Math.min(...lons), Math.max(...lons)]
  const [south, north] = [Math.min(...lats), Math.max(...lats)]
  const pad = Math.max(0.3, east - west, north - south)
  return {
    west: west - pad,
    east: east + pad,
    south: Math.max(-85, south - pad),
    north: Math.min(85, north + pad),
  }
}
