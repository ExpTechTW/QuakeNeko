import type {
  Given,
  TsunamiArea,
  TsunamiCaution,
  TsunamiGridPlan,
  TsunamiRequest,
  TsunamiResolution,
  TsunamiSetup,
} from "./tsunami.ts"
import { MOCK_CATALOG } from "./tsunamiMockCatalog.ts"
import { givenBy, Parameters, valueOf } from "./tsunamiMockParameters.ts"
import { mockSource } from "./tsunamiMockSource.ts"

/** How the mock settles a request, with simple rules for the grids. */

function failed(key: string, what: string, why: string): TsunamiResolution {
  return {
    setup: null,
    error: { key, what, message: `${what} is not usable: ${why}` },
    recommended: null,
    recommended_reason: "",
    cells: 0,
    steps: null,
    estimate_s: null,
    download_bytes: null,
  }
}

const RANGES: Record<string, readonly [number, number]> = {
  lat: [-85, 85],
  lon: [-180, 360],
  depth_km: [0, 700],
  mw: [4, 10],
  dip: [0, 90],
  hours: [0.1, 48],
}

function areaCells({ area, cells_per_degree: n }: TsunamiGridPlan): number {
  return (
    Math.round((area.east - area.west) * n) *
    Math.round((area.north - area.south) * n)
  )
}

function plan(
  area: TsunamiArea,
  perDegree: number,
  parent: number | null
): TsunamiGridPlan {
  return {
    area,
    cells_per_degree: perDegree,
    nx: Math.round((area.east - area.west) * perDegree),
    ny: Math.round((area.north - area.south) * perDegree),
    parent,
  }
}

const round = (v: number) => Math.round(v * 2) / 2

export function mockResolve(
  { source, run }: TsunamiRequest,
  /** Seconds a cell and step cost, once a run has measured them. */
  cost: number | null
): TsunamiResolution {
  for (const key of ["lat", "lon", "mw"] as const) {
    if (source[key] === null) {
      return failed("missing", key, "missing")
    }
  }
  const numbers = { ...source, ...run } as unknown as Record<
    string,
    Given<number>
  >
  for (const [key, [lo, hi]] of Object.entries(RANGES)) {
    const value = numbers[key]?.value
    if (value !== undefined && (value < lo || value > hi)) {
      return failed("input", key, `${value} is not between ${lo} and ${hi}`)
    }
  }
  const p = new Parameters()
  const cautions: TsunamiCaution[] = []
  const { lat, lon, depth, mw, faults, horizontal, kajiura } = mockSource(
    source,
    p,
    cautions
  )
  p.push("sea_floor", "bathymetry", { type: "none" }, "missing", "after_start")
  const level = p.take(
    "sea_floor",
    "sea_level_m",
    run.sea_level_m,
    0,
    "default",
    "mean_sea_level",
    "m",
    2
  )
  /** A value of the program that no field sets. */
  const fixed = (
    group: "sea_floor" | "model",
    key: string,
    value: number,
    unit: string
  ) => p.push(group, key, { type: "number", value }, "default", "fixed", unit)
  fixed("sea_floor", "min_water_m", 1, "m")
  fixed("sea_floor", "pond_km2", 2000, "km²")

  const japan = lon > 122.8 && lat > 24
  const recommended = japan ? "tunami_n2" : "comcot"
  const id = p.take(
    "model",
    "model",
    run.model,
    recommended,
    "derived",
    japan ? "japan_tunami" : "taiwan_comcot"
  )
  const known = MOCK_CATALOG.models.find((m) => m.id === id)!
  p.push(
    "model",
    "recommended_model",
    { type: "word", value: recommended },
    "derived",
    japan ? "japan_tunami" : "taiwan_comcot"
  )
  const nested = (run.detail?.value ?? "standard") !== "fast"
  p.push(
    "model",
    "equations",
    {
      type: "word",
      value: id === "comcot" && nested ? "linear_outside" : known.equations,
    },
    "derived",
    "of_model"
  )
  p.push(
    "model",
    "inundation",
    { type: "flag", value: known.inundation },
    "derived",
    "of_model"
  )
  if (id === "comcot") {
    fixed("model", "land_limit_m", 50, "m")
  } else {
    p.push("model", "land_limit_m", { type: "none" }, "missing", "not_in_model")
  }
  const coriolis = p.take(
    "model",
    "coriolis",
    run.coriolis,
    true,
    "default",
    "usual"
  )
  let manning = run.manning?.value ?? 0.025
  if (known.friction) {
    manning = p.take(
      "model",
      "manning",
      run.manning,
      0.025,
      "default",
      "usual",
      "s/m^⅓",
      3
    )
  } else {
    p.push(
      "model",
      "manning",
      run.manning === null ? { type: "none" } : valueOf(run.manning.value),
      "unused",
      "not_in_model",
      "s/m^⅓",
      3
    )
    cautions.push({ key: "no_inundation", values: [] })
  }
  let least = run.min_depth_m?.value ?? 10
  if (known.friction) {
    p.push(
      "model",
      "min_depth_m",
      run.min_depth_m === null ? { type: "none" } : valueOf(least),
      "unused",
      "not_in_model",
      "m"
    )
  } else {
    least = p.take(
      "model",
      "min_depth_m",
      run.min_depth_m,
      10,
      "default",
      "usual",
      "m",
      0
    )
  }
  const edge = p.take(
    "model",
    "edge",
    run.edge,
    "radiation",
    "default",
    "usual"
  )
  if (edge === "sponge") {
    const split = id === "most" || id === "geo_claw" || id === "hy_sea"
    fixed("model", "sponge_cells", split ? 30 : 20, "")
  } else {
    p.push(
      "model",
      "sponge_cells",
      { type: "none" },
      "missing",
      "radiation_edge"
    )
  }
  const detail = p.take(
    "grid",
    "detail",
    run.detail,
    "standard",
    "default",
    "usual"
  )
  const reach = 5 + Math.max(0, mw - 6.5) * 5
  const area: TsunamiArea = run.area?.value ?? {
    west: round(lon - reach * 0.9),
    east: round(lon + reach * 1.3),
    south: round(lat - reach * 0.9),
    north: round(lat + reach * 0.9),
  }
  p.push(
    "grid",
    "area",
    { type: "area", value: area },
    givenBy(run.area) ?? "derived",
    run.area === null ? "reach" : ""
  )
  const coast: TsunamiArea = run.coast?.value ?? {
    west: 120.6,
    east: 122.6,
    south: 22.4,
    north: 25.2,
  }
  p.push(
    "grid",
    "coast",
    { type: "area", value: coast },
    givenBy(run.coast) ?? "derived",
    run.coast === null ? "nearest_coast" : ""
  )
  const outer = { fast: 15, standard: 30, fine: 60 }[detail]
  const grids = [plan(area, outer, null)]
  if (detail !== "fast") {
    grids.push(plan(coast, outer * 4, 0))
  }
  for (const grid of grids) {
    p.push(
      "grid",
      "grid_area",
      { type: "area", value: grid.area },
      "derived",
      "cell_budget"
    )
    p.push(
      "grid",
      "grid_cell",
      { type: "number", value: 3600 / grid.cells_per_degree },
      "derived",
      "cell_budget",
      "″"
    )
    p.push(
      "grid",
      "grid_cells",
      { type: "text", value: `${grid.nx} × ${grid.ny}` },
      "derived",
      "cell_budget"
    )
  }
  const cells = grids.reduce((sum, grid) => sum + areaCells(grid), 0)
  p.push("grid", "cells", { type: "number", value: cells }, "derived", "total")
  const hours = p.take(
    "grid",
    "hours",
    run.hours,
    6,
    "derived",
    "crossing_time",
    "h",
    1
  )
  const courant = p.take(
    "grid",
    "courant",
    run.courant,
    0.7,
    "default",
    "scheme",
    "",
    2
  )
  const step = p.take(
    "grid",
    "step_s",
    run.step_s,
    (courant * 111000) / outer / 280,
    "derived",
    "step_from_depth",
    "s",
    2
  )
  const arrival = p.take(
    "output",
    "arrival_m",
    run.arrival_m,
    0.01,
    "default",
    "usual",
    "m",
    3
  )
  p.push(
    "output",
    "gauges",
    { type: "number", value: run.gauges.length },
    run.gauges.length > 0 ? "entered" : "missing",
    run.gauges.length > 0 ? "" : "not_given"
  )
  cautions.push({
    key: "coast_resolution",
    values: [Math.round(111000 / grids[grids.length - 1]!.cells_per_degree)],
  })

  const setup: TsunamiSetup = {
    model: id,
    name: source.name?.value ?? null,
    time: source.time?.value ?? null,
    lat,
    lon,
    depth_km: depth,
    mw,
    faults,
    horizontal,
    kajiura,
    grids,
    duration_s: hours * 3600,
    step_s: run.step_s?.value ?? null,
    courant,
    manning,
    coriolis,
    min_depth_m: least,
    edge,
    sea_level_m: level,
    arrival_m: arrival,
    gauges: run.gauges,
    parameters: p.list,
    cautions,
  }
  const steps = Math.ceil((hours * 3600) / step)
  return {
    setup,
    error: null,
    recommended,
    recommended_reason: japan ? "japan_tunami" : "taiwan_comcot",
    cells,
    steps,
    estimate_s: cost === null ? null : cells * steps * cost,
    download_bytes: cost === null ? 42_600_000 : 0,
  }
}
