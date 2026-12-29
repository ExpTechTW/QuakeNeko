import type { TsunamiCaution, TsunamiFault, TsunamiSource } from "./tsunami.ts"
import { givenBy, type Parameters } from "./tsunamiMockParameters.ts"

/**
 * How the mock settles the earthquake: the engine's names in its order, with
 * simple rules in place of the plate geometry and the relations.
 */
export function mockSource(
  source: TsunamiSource,
  p: Parameters,
  cautions: TsunamiCaution[]
): {
  lat: number
  lon: number
  depth: number
  mw: number
  faults: TsunamiFault[]
  horizontal: boolean
  kajiura: boolean
} {
  p.push(
    "event",
    "name",
    source.name === null
      ? { type: "none" }
      : { type: "text", value: source.name.value },
    givenBy(source.name) ?? "missing",
    source.name === null ? "not_given" : ""
  )
  p.push(
    "event",
    "time",
    source.time === null
      ? { type: "none" }
      : { type: "time", value: source.time.value },
    givenBy(source.time) ?? "missing",
    source.time === null ? "not_given" : ""
  )
  const lat = p.take("event", "lat", source.lat, 0, "missing", "", "°", 3)
  const lon = p.take("event", "lon", source.lon, 0, "missing", "", "°", 3)
  const depth = p.take(
    "event",
    "depth_km",
    source.depth_km,
    20,
    "assumed",
    "shallow",
    "km",
    1
  )
  const mw = p.take("event", "mw", source.mw, 0, "missing", "", "", 2)
  const m0 = 10 ** (1.5 * mw + 9.1)
  p.push(
    "event",
    "m0",
    { type: "number", value: m0 },
    "derived",
    "mw_to_m0",
    "N·m",
    2
  )
  if (source.depth_km === null) {
    cautions.push({ key: "depth_assumed", values: [depth] })
  }

  const many = source.faults.length > 0
  const { other_plane: other } = source
  // Two planes and no choice: the one that dips less.
  const second = other !== null && other[1] < (source.dip?.value ?? 90)
  const event =
    source.strike === null ? "assumed" : { event: source.strike.from }
  const angles = (["strike", "dip", "rake"] as const).map((key, i) => {
    const given = second
      ? { value: other[i]!, from: source.strike?.from ?? "cmt" }
      : source[key]
    return { key, given }
  })
  p.push(
    "fault",
    "setting",
    { type: "word", value: many ? "unknown" : "crustal" },
    "derived",
    "slab_compare"
  )
  p.push(
    "fault",
    "plane",
    {
      type: "word",
      value: source.strike === null ? "assumed" : second ? "other" : "given",
    },
    "derived",
    other === null
      ? source.strike === null
        ? "plane_assumed"
        : "plane_given"
      : "plane_low_dip"
  )
  const [strike, dip, rake] = angles.map(({ key, given }, i) =>
    p.take(
      "fault",
      key,
      given,
      [30, 45, 90][i]!,
      "assumed",
      ["no_hint", "jma_database", "jma_database"][i]!,
      "°",
      0
    )
  ) as [number, number, number]
  if (source.strike === null) {
    cautions.push({ key: "mechanism_assumed", values: [dip, rake] })
    cautions.push({ key: "strike_assumed", values: [strike] })
  } else if (other !== null) {
    const shown = second
      ? [source.strike.value, source.dip!.value, source.rake!.value]
      : other
    ;(["other_strike", "other_dip", "other_rake"] as const).forEach((key, i) =>
      p.push("fault", key, { type: "number", value: shown[i]! }, event, "", "°")
    )
  }
  const reference = p.take(
    "fault",
    "reference",
    source.reference,
    "centre",
    "assumed",
    "hypocentre_centre"
  )
  const water = 2.35
  p.push(
    "fault",
    "water_depth_km",
    { type: "number", value: water },
    "derived",
    "global_depths",
    "km",
    2
  )
  p.push(
    "fault",
    "depth_datum",
    { type: "word", value: "sea_level" },
    "default",
    "sea_level_datum"
  )
  p.take(
    "fault",
    "scaling",
    source.scaling,
    "yen_ma",
    "derived",
    "scaling_collision"
  )
  const rigidity = p.take(
    "fault",
    "rigidity_gpa",
    source.rigidity_gpa,
    30,
    "default",
    "rigidity_crust",
    "GPa",
    0
  )
  const length = p.take(
    "fault",
    "length_km",
    source.length_km,
    10 ** (0.55 * mw - 2.2),
    "derived",
    "relation",
    "km",
    1
  )
  const width = p.take(
    "fault",
    "width_km",
    source.width_km,
    10 ** (0.4 * mw - 1.5),
    "derived",
    "relation",
    "km",
    1
  )
  p.push(
    "fault",
    "area_km2",
    { type: "number", value: length * width },
    "derived",
    "product",
    "km²"
  )
  const slip = p.take(
    "fault",
    "slip_m",
    source.slip_m,
    m0 / (rigidity * 1e9 * length * width * 1e6),
    "derived",
    "moment_closure",
    "m",
    2
  )
  const closes = rigidity * 1e9 * length * width * 1e6 * slip
  const faultMw = (Math.log10(closes) - 9.1) / 1.5
  p.push(
    "fault",
    "fault_mw",
    { type: "number", value: faultMw },
    "derived",
    "moment_closure",
    "",
    2
  )
  if (Math.abs(faultMw - mw) > 0.05) {
    cautions.push({ key: "moment_mismatch", values: [mw, faultMw] })
  }
  const centre = Math.max(0, depth - water)
  const half = (width / 2) * Math.sin((dip * Math.PI) / 180)
  for (const [key, value] of [
    ["centre_depth_km", centre],
    ["top_depth_km", Math.max(0, centre - half)],
    ["bottom_depth_km", centre + half],
  ] as const) {
    p.push(
      "fault",
      key,
      { type: "number", value },
      "derived",
      "fault_geometry",
      "km",
      1
    )
  }
  p.push(
    "fault",
    "fault_count",
    { type: "number", value: many ? source.faults.length : 1 },
    many ? "entered" : "default",
    many ? "" : "uniform"
  )
  p.push(
    "fault",
    "slip_distribution",
    { type: "word", value: many ? "given_faults" : "uniform" },
    many ? "entered" : "assumed",
    many ? "" : "uniform"
  )
  const rise = p.take(
    "fault",
    "rise_s",
    source.rise_s,
    0,
    "default",
    "at_once",
    "s",
    1
  )
  p.push(
    "fault",
    "rupture_velocity",
    { type: "none" },
    "missing",
    "not_modelled",
    "km/s"
  )
  if (!many) {
    cautions.push({ key: "position_assumed", values: [Math.round(length / 2)] })
    cautions.push({ key: "uniform_slip", values: [mw] })
  }
  p.push(
    "sea_floor",
    "elastic_model",
    { type: "word", value: "okada" },
    "default",
    "of_model"
  )
  const horizontal = p.take(
    "sea_floor",
    "horizontal",
    source.horizontal,
    true,
    "default",
    "usual"
  )
  const kajiura = p.take(
    "sea_floor",
    "kajiura",
    source.kajiura,
    true,
    "default",
    "usual"
  )
  const fault: TsunamiFault = {
    lon,
    lat,
    depth_km: depth,
    reference: reference,
    strike,
    dip,
    rake,
    length_km: length,
    width_km: width,
    slip_m: slip,
    start_s: 0,
    rise_s: rise,
  }
  return {
    lat,
    lon,
    depth,
    mw,
    faults: many ? source.faults : [fault],
    horizontal,
    kajiura,
  }
}
