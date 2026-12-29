/**
 * The tsunami simulation as the engine sends it: the serde form of
 * `crates/qn-tsunami` (`setup`, `outcome`, `model`) and the views of
 * `qn-engine`. Metres, seconds and degrees unless a name says otherwise.
 */

export const TSUNAMI_MODELS = [
  "tunami_n2",
  "tunami_f1",
  "jagurs",
  "comcot",
  "most",
  "geo_claw",
  "hy_sea",
  "easy_wave",
] as const
export type TsunamiModelId = (typeof TSUNAMI_MODELS)[number]

export type TsunamiEquations =
  "linear_shallow_water" | "nonlinear_shallow_water" | "boussinesq"

export interface TsunamiModel {
  id: TsunamiModelId
  /** As its authors write it. */
  name: string
  institute: string
  /** ISO 3166-1 alpha-2. */
  countries: string[]
  equations: TsunamiEquations
  /** Whether land can be flooded; where not, the coast is a wall. */
  inundation: boolean
  friction: boolean
  coriolis: boolean
  /** The publication this project's code follows. */
  reference: string
  url: string
}

export const FAULT_REFERENCES = ["centre", "top_centre", "top_corner"] as const
export type FaultReference = (typeof FAULT_REFERENCES)[number]

export const TSUNAMI_DETAILS = ["fast", "standard", "fine"] as const
export type TsunamiDetail = (typeof TSUNAMI_DETAILS)[number]

export const OPEN_EDGES = ["radiation", "sponge"] as const
export type OpenEdge = (typeof OPEN_EDGES)[number]

/** Who gave a value of a request. */
export type TsunamiGiver =
  | "user"
  | "hypocentre"
  | "magnitude"
  | "cmt"
  | "w_phase"
  /** The event's depth, held by the locator and not solved. */
  | "held_depth"

export interface Entry<T> {
  value: T
  from: TsunamiGiver
}
/** Null is "not filled in". */
export type Given<T> = Entry<T> | null

/** One rectangle with uniform slip. */
export interface TsunamiFault {
  lon: number
  lat: number
  depth_km: number
  reference: FaultReference
  strike: number
  dip: number
  rake: number
  length_km: number
  width_km: number
  slip_m: number
  start_s: number
  rise_s: number
}

/** `east` may pass 180. */
export interface TsunamiArea {
  west: number
  east: number
  south: number
  north: number
}

export interface GaugePoint {
  name: string
  lat: number
  lon: number
}

export interface TsunamiSource {
  name: Given<string>
  time: Given<number>
  lat: Given<number>
  lon: Given<number>
  depth_km: Given<number>
  mw: Given<number>
  /** The scale `mw` was given in, when it came from an event: `Mw`, `ML`. */
  mag_type: string | null
  strike: Given<number>
  dip: Given<number>
  rake: Given<number>
  /** The other nodal plane, when the mechanism came from a moment tensor. */
  other_plane: [number, number, number] | null
  length_km: Given<number>
  width_km: Given<number>
  slip_m: Given<number>
  reference: Given<FaultReference>
  scaling: Given<string>
  rigidity_gpa: Given<number>
  rise_s: Given<number>
  horizontal: Given<boolean>
  kajiura: Given<boolean>
  /** Not empty: used in place of everything from `mw` to `rise_s`. */
  faults: TsunamiFault[]
}

export interface TsunamiRunSettings {
  model: Given<TsunamiModelId>
  detail: Given<TsunamiDetail>
  area: Given<TsunamiArea>
  coast: Given<TsunamiArea>
  hours: Given<number>
  step_s: Given<number>
  courant: Given<number>
  manning: Given<number>
  coriolis: Given<boolean>
  min_depth_m: Given<number>
  edge: Given<OpenEdge>
  sea_level_m: Given<number>
  arrival_m: Given<number>
  gauges: GaugePoint[]
}

export interface TsunamiRequest {
  source: TsunamiSource
  run: TsunamiRunSettings
}

export type Provenance =
  | "entered"
  | { event: TsunamiGiver }
  | "derived"
  | "default"
  | "assumed"
  | "missing"
  | "unused"

export const PARAMETER_GROUPS = [
  "event",
  "fault",
  "sea_floor",
  "model",
  "grid",
  "output",
] as const
export type ParameterGroup = (typeof PARAMETER_GROUPS)[number]

export type ParameterValue =
  | { type: "number"; value: number }
  | { type: "text"; value: string }
  /** A key the page translates. */
  | { type: "word"; value: string }
  | { type: "flag"; value: boolean }
  | { type: "time"; value: number }
  | { type: "area"; value: TsunamiArea }
  | { type: "none" }

/** One value of a run, filled in or not, and where it came from. */
export interface TsunamiParameter {
  group: ParameterGroup
  key: string
  value: ParameterValue
  unit: string
  decimals: number
  provenance: Provenance
  /** Why the value is what it is; empty where there is nothing to say. */
  method: string
}

export interface TsunamiCaution {
  key: string
  values: number[]
}

export interface TsunamiGridPlan {
  area: TsunamiArea
  cells_per_degree: number
  nx: number
  ny: number
  parent: number | null
}

/** A request with every value settled. */
export interface TsunamiSetup {
  model: TsunamiModelId
  name: string | null
  time: number | null
  lat: number
  lon: number
  depth_km: number | null
  mw: number
  faults: TsunamiFault[]
  horizontal: boolean
  kajiura: boolean
  grids: TsunamiGridPlan[]
  duration_s: number
  step_s: number | null
  courant: number
  manning: number
  coriolis: boolean
  min_depth_m: number
  edge: OpenEdge
  sea_level_m: number
  arrival_m: number
  gauges: GaugePoint[]
  parameters: TsunamiParameter[]
  cautions: TsunamiCaution[]
}

export interface TsunamiError {
  key: string
  /** The value it is about, by its name in the request. */
  what: string | null
  /** Plain English, for the log and a detail line. */
  message: string
}

/** What blank fields will be, and what the run will cost. */
export interface TsunamiResolution {
  setup: TsunamiSetup | null
  error: TsunamiError | null
  recommended: TsunamiModelId | null
  recommended_reason: string
  cells: number
  steps: number | null
  /** Null until this model has run once since the app started. */
  estimate_s: number | null
  /** Depths the run has to fetch first; null while that is not known. */
  download_bytes: number | null
}

/** The kinds of earthquake the relations for a fault's size were made from. */
export const SCALING_SETTINGS = [
  "interface",
  "intraslab",
  "reverse",
  "crustal",
  "collision",
] as const

export interface TsunamiScaling {
  id: string
  /** The authors and the year: two relations of one paper have one name. */
  name: string
  reference: string
  setting: (typeof SCALING_SETTINGS)[number]
}

export interface TsunamiCatalog {
  models: TsunamiModel[]
  scalings: TsunamiScaling[]
}

export const TSUNAMI_STAGES = [
  "bathymetry",
  "source",
  "solve",
  "results",
] as const
export type TsunamiStage = (typeof TSUNAMI_STAGES)[number]

export const TSUNAMI_STATES = [
  "queued",
  "running",
  "done",
  "cancelled",
  "failed",
] as const
export type TsunamiState = (typeof TSUNAMI_STATES)[number]

export interface TsunamiRunView {
  id: number
  state: TsunamiState
  error: TsunamiError | null
  name: string | null
  model: TsunamiModelId
  /** Null while it waits and once it is over. */
  stage: TsunamiStage | null
  done: number
  /** 0: not known. */
  total: number
  simulated_s: number
  elapsed_s: number
  eta_s: number | null
  /** What ends in `eta_s`. */
  eta_of: "stage" | "run"
  /** Moments of the wave field so far. */
  frame: number
}

/** Plate geometry, tide stations and coast, fetched once. */
export interface TsunamiDataView {
  state: "idle" | "loading" | "ready" | "failed"
  done: number
  total: number
  /** With `ready`: usable, but this part is not there. */
  error: string | null
}

export interface TsunamiGauge {
  /** Empty for a point the user added. */
  id: string
  /** In the language of its country, where the network gives it. */
  name: string
  /** Empty when `name` is English or no English name is known. */
  name_en: string
  lat: number
  lon: number
  cell_lat: number
  cell_lon: number
  distance_km: number
  depth_m: number
  cell_km: number
  step_s: number
  /**
   * Water level every `step_s` from the origin, relative to the ground that the
   * earthquake moved, as an instrument on it reads it.
   */
  eta: (number | null)[]
  arrival_s: number | null
  max_m: number
  max_time_s: number
  min_m: number
}

export interface CoastZone {
  id: string
  /** In the language of the country. */
  name: string
  name_en: string
  country: string
  /** The height that stands for the zone: mean and two deviations. */
  height_m: number
  /** Key of the class of `height_m`, on the scale of the country. */
  class: string
  mean_m: number
  max_m: number
  max_lat: number
  max_lon: number
  arrival_s: number | null
  points: number
}

export interface CoastPoint {
  lat: number
  lon: number
  height_m: number
  arrival_s: number | null
  /** Width of the cell it was read from. */
  cell_km: number
}

/** Where the depths of a grid came from. */
export interface DepthSource {
  name: string
  cells_per_degree: number
  /** More than `cells_per_degree`: coarser data had to do. */
  wanted_cells_per_degree: number
  /** Why the finer data is not there. */
  problem: string | null
}

export interface TsunamiDiagnostics {
  steps: number
  step_s: number
  courant: number
  displaced_m3: number
  energy_j: number
  cells: number
  elapsed_s: number
}

export interface TsunamiGridView extends TsunamiArea {
  nx: number
  ny: number
  cells_per_degree: number
  source: DepthSource
}

export interface TsunamiOutcome {
  id: number
  setup: TsunamiSetup
  diagnostics: TsunamiDiagnostics
  grids: TsunamiGridView[]
  /** Seconds after the origin of every kept moment. */
  frames: number[]
  gauges: TsunamiGauge[]
  zones: CoastZone[]
  coast: CoastPoint[]
  limits: {
    max_eta: number
    min_eta: number
    max_speed: number
    uplift_min: number
    uplift_max: number
  }
}

export const TSUNAMI_FIELDS = [
  "surface",
  "max_eta",
  "min_eta",
  "arrival_s",
  "max_speed",
  "uplift",
  "initial",
  "depth",
] as const
export type TsunamiField = (typeof TSUNAMI_FIELDS)[number]

/** What the window is opened with. */
export type TsunamiPrefill = { kind: "open" } | { kind: "auto"; id: string }

/** A field as a picture: rows from north to south, even in Web Mercator y. */
export interface FieldPicture extends TsunamiArea {
  width: number
  height: number
  /** Of a moment of the wave field; null otherwise. */
  time_s: number | null
  /** NaN: no value. */
  data: Float32Array
}

const FIELD_HEADER_BYTES = 64

/** Reads the bytes of `tsunami_field`. Throws when they do not fit together. */
export function decodeField(bytes: ArrayBuffer): FieldPicture {
  if (bytes.byteLength < FIELD_HEADER_BYTES) {
    throw new Error("tsunami field: no header")
  }
  const head = new DataView(bytes, 0, FIELD_HEADER_BYTES)
  const at = (i: number) => head.getFloat64(i * 8, true)
  const width = at(4)
  const height = at(5)
  if (
    !Number.isInteger(width) ||
    !Number.isInteger(height) ||
    width < 1 ||
    height < 1 ||
    bytes.byteLength !== FIELD_HEADER_BYTES + width * height * 4
  ) {
    throw new Error(`tsunami field: ${width} x ${height} does not fit`)
  }
  const time = at(6)
  return {
    west: at(0),
    east: at(1),
    south: at(2),
    north: at(3),
    width,
    height,
    time_s: Number.isNaN(time) ? null : time,
    data: new Float32Array(bytes, FIELD_HEADER_BYTES),
  }
}
