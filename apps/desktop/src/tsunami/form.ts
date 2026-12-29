import type {
  FaultReference,
  GaugePoint,
  Given,
  OpenEdge,
  TsunamiArea,
  TsunamiDetail,
  TsunamiFault,
  TsunamiGiver,
  TsunamiModelId,
  TsunamiRequest,
} from "@/engine/tsunami.ts"

/**
 * The form of a simulation: texts as the user typed them, each with who gave
 * it. An empty text is "not filled in"; the engine settles it
 * (`tsunami_resolve`) and the field shows what it will be. Values of an event
 * are rounded to what the field shows, and sent as shown; what the user typed
 * keeps every digit.
 */

export interface Cell {
  text: string
  from: TsunamiGiver
}

/** Decimals a value from an event is shown with. */
const SOURCE_NUMBERS = {
  lat: 4,
  lon: 4,
  depth_km: 1,
  mw: 2,
  strike: 1,
  dip: 1,
  rake: 1,
  length_km: 1,
  width_km: 1,
  slip_m: 2,
  rigidity_gpa: 1,
  rise_s: 1,
} as const
const RUN_NUMBERS = {
  hours: 2,
  step_s: 3,
  courant: 2,
  manning: 4,
  min_depth_m: 1,
  sea_level_m: 2,
  arrival_m: 4,
} as const

export type SourceNumber = keyof typeof SOURCE_NUMBERS
export type RunNumber = keyof typeof RUN_NUMBERS
export type NumberKey = SourceNumber | RunNumber

const DECIMALS: Record<NumberKey, number> = {
  ...SOURCE_NUMBERS,
  ...RUN_NUMBERS,
}
const SOURCE_KEYS = Object.keys(SOURCE_NUMBERS) as SourceNumber[]
const RUN_KEYS = Object.keys(RUN_NUMBERS) as RunNumber[]
export const NUMBER_KEYS: readonly NumberKey[] = [...SOURCE_KEYS, ...RUN_KEYS]

/** The values a list or a switch chooses. */
export interface Choices {
  reference: Given<FaultReference>
  scaling: Given<string>
  horizontal: Given<boolean>
  kajiura: Given<boolean>
  model: Given<TsunamiModelId>
  detail: Given<TsunamiDetail>
  coriolis: Given<boolean>
  edge: Given<OpenEdge>
}

export const AREA_SIDES = ["west", "east", "south", "north"] as const
export type AreaSide = (typeof AREA_SIDES)[number]
export type AreaTexts = Record<AreaSide, string>

export interface GaugeRow {
  name: string
  lat: string
  lon: string
}

/** Strike, dip and rake, degrees. */
export type Plane = readonly [number, number, number]

/** The two nodal planes of an event's moment tensor. */
export interface NodalPlanes {
  from: TsunamiGiver
  first: Plane
  second: Plane
}

export interface Draft {
  name: Cell
  time: Given<number>
  /** The scale of an event's magnitude; null once it is typed in. */
  magType: string | null
  numbers: Record<NumberKey, Cell>
  choices: Choices
  planes: NodalPlanes | null
  /** The engine chooses between `planes`; strike, dip and rake are not used. */
  planeAuto: boolean
  area: AreaTexts
  coast: AreaTexts
  /** Not empty: a ready source model, used in place of the single fault. */
  faults: TsunamiFault[]
  gauges: GaugeRow[]
}

const EMPTY_CELL: Cell = { text: "", from: "user" }
const EMPTY_AREA: AreaTexts = { west: "", east: "", south: "", north: "" }

export function emptyDraft(): Draft {
  return {
    name: EMPTY_CELL,
    time: null,
    magType: null,
    numbers: Object.fromEntries(
      NUMBER_KEYS.map((key) => [key, EMPTY_CELL])
    ) as Record<NumberKey, Cell>,
    choices: {
      reference: null,
      scaling: null,
      horizontal: null,
      kajiura: null,
      model: null,
      detail: null,
      coriolis: null,
      edge: null,
    },
    planes: null,
    planeAuto: false,
    area: EMPTY_AREA,
    coast: EMPTY_AREA,
    faults: [],
    gauges: [],
  }
}

/** Whether nothing is filled in. */
export function isEmptyDraft(draft: Draft): boolean {
  return JSON.stringify(draft) === JSON.stringify(emptyDraft())
}

/** The number a text says; null when it says none. A minus may be U+2212. */
export function parseNumber(text: string): number | null {
  const plain = text.trim().replace(/^\u2212/, "-")
  if (!/^[+-]?(\d+\.?\d*|\.\d+)(e[+-]?\d+)?$/i.test(plain)) {
    return null
  }
  const value = Number(plain)
  return Number.isFinite(value) ? value : null
}

function textOf(value: number, from: TsunamiGiver, decimals: number): string {
  return String(from === "user" ? value : Number(value.toFixed(decimals)))
}

function cellOf(given: Given<number>, key: NumberKey): Cell {
  return given === null
    ? EMPTY_CELL
    : {
        text: textOf(given.value, given.from, DECIMALS[key]),
        from: given.from,
      }
}

function areaTexts(given: Given<TsunamiArea>): AreaTexts {
  return given === null
    ? EMPTY_AREA
    : (Object.fromEntries(
        AREA_SIDES.map((side) => [
          side,
          textOf(given.value[side], given.from, 3),
        ])
      ) as AreaTexts)
}

function roundedPlane(plane: Plane): Plane {
  return plane.map((v) => Number(v.toFixed(1))) as unknown as Plane
}

/** The form filled with what a request gives. */
export function draftOf(request: TsunamiRequest): Draft {
  const { source, run } = request
  const { strike, dip, rake, other_plane: other } = source
  const numbers = Object.fromEntries([
    ...SOURCE_KEYS.map((key) => [key, cellOf(source[key], key)]),
    ...RUN_KEYS.map((key) => [key, cellOf(run[key], key)]),
  ]) as Record<NumberKey, Cell>
  let planes: NodalPlanes | null = null
  if (other !== null && strike !== null && dip !== null && rake !== null) {
    planes = {
      from: strike.from,
      first: roundedPlane([strike.value, dip.value, rake.value]),
      second: roundedPlane(other),
    }
    numbers.strike = EMPTY_CELL
    numbers.dip = EMPTY_CELL
    numbers.rake = EMPTY_CELL
  }
  return {
    name:
      source.name === null
        ? EMPTY_CELL
        : { text: source.name.value, from: source.name.from },
    time: source.time,
    magType: source.mag_type,
    numbers,
    choices: {
      reference: source.reference,
      scaling: source.scaling,
      horizontal: source.horizontal,
      kajiura: source.kajiura,
      model: run.model,
      detail: run.detail,
      coriolis: run.coriolis,
      edge: run.edge,
    },
    planes,
    planeAuto: planes !== null,
    area: areaTexts(run.area),
    coast: areaTexts(run.coast),
    faults: source.faults,
    gauges: run.gauges.map((g) => ({
      name: g.name,
      lat: String(g.lat),
      lon: String(g.lon),
    })),
  }
}

/** A field whose text cannot be read, by its name in the request. */
export type InvalidField = NumberKey | "area" | "coast" | "gauges"

/**
 * The request the form asks for. A text that is not a number is left out of
 * it and named in `invalid`: the run cannot start until it is mended.
 */
export function requestOf(draft: Draft): {
  request: TsunamiRequest
  invalid: ReadonlySet<InvalidField>
} {
  const invalid = new Set<InvalidField>()
  const number = (key: NumberKey): Given<number> => {
    const { text, from } = draft.numbers[key]
    if (text.trim() === "") {
      return null
    }
    const value = parseNumber(text)
    if (value === null) {
      invalid.add(key)
      return null
    }
    return { value, from }
  }
  const area = (key: "area" | "coast"): Given<TsunamiArea> => {
    const texts = AREA_SIDES.map((side) => draft[key][side])
    if (texts.every((text) => text.trim() === "")) {
      return null
    }
    const values = texts.map(parseNumber)
    if (values.includes(null)) {
      invalid.add(key)
      return null
    }
    const [west, east, south, north] = values as [
      number,
      number,
      number,
      number,
    ]
    return { value: { west, east, south, north }, from: "user" }
  }
  const gauges = (): GaugePoint[] => {
    const points: GaugePoint[] = []
    for (const row of draft.gauges) {
      const lat = parseNumber(row.lat)
      const lon = parseNumber(row.lon)
      if (lat === null || lon === null) {
        if (`${row.name}${row.lat}${row.lon}`.trim() !== "") {
          invalid.add("gauges")
        }
        continue
      }
      points.push({ name: row.name.trim(), lat, lon })
    }
    return points
  }

  const { planes } = draft
  const auto = draft.planeAuto && planes !== null
  const angle = (key: "strike" | "dip" | "rake", i: 0 | 1 | 2) =>
    auto ? { value: planes.first[i], from: planes.from } : number(key)
  const { model, detail, coriolis, edge, ...sourceChoices } = draft.choices
  const name = draft.name.text.trim()
  const request: TsunamiRequest = {
    source: {
      name: name === "" ? null : { value: name, from: draft.name.from },
      time: draft.time,
      lat: number("lat"),
      lon: number("lon"),
      depth_km: number("depth_km"),
      mw: number("mw"),
      mag_type: draft.magType,
      strike: angle("strike", 0),
      dip: angle("dip", 1),
      rake: angle("rake", 2),
      other_plane: auto ? [...planes.second] : null,
      length_km: number("length_km"),
      width_km: number("width_km"),
      slip_m: number("slip_m"),
      rigidity_gpa: number("rigidity_gpa"),
      rise_s: number("rise_s"),
      ...sourceChoices,
      faults: draft.faults,
    },
    run: {
      model,
      detail,
      area: area("area"),
      coast: area("coast"),
      hours: number("hours"),
      step_s: number("step_s"),
      courant: number("courant"),
      manning: number("manning"),
      coriolis,
      min_depth_m: number("min_depth_m"),
      edge,
      sea_level_m: number("sea_level_m"),
      arrival_m: number("arrival_m"),
      gauges: gauges(),
    },
  }
  return { request, invalid }
}

/** The form with `text` typed into a number field. */
export function withNumber(draft: Draft, key: NumberKey, text: string): Draft {
  return {
    ...draft,
    magType: key === "mw" ? null : draft.magType,
    numbers: { ...draft.numbers, [key]: { text, from: "user" } },
  }
}

const ANGLES = ["strike", "dip", "rake"] as const
export type AngleKey = (typeof ANGLES)[number]

function withPlane(draft: Draft, plane: Plane, from: TsunamiGiver): Draft {
  const numbers = { ...draft.numbers }
  ANGLES.forEach((key, i) => {
    numbers[key] = { text: String(plane[i]), from }
  })
  return { ...draft, planeAuto: false, numbers }
}

/**
 * The form with `text` typed as strike, dip or rake. When the engine was
 * choosing the plane, the other two keep the values of `used`, the plane the
 * fields showed.
 */
export function withAngle(
  draft: Draft,
  key: AngleKey,
  text: string,
  used: Plane | null
): Draft {
  const typed =
    draft.planeAuto && draft.planes !== null
      ? withPlane(draft, used ?? draft.planes.first, draft.planes.from)
      : draft
  return withNumber(typed, key, text)
}

export type PlaneChoice = "auto" | "first" | "second"

/** The form with a nodal plane chosen, or the choice left to the engine. */
export function choosePlane(draft: Draft, choice: PlaneChoice): Draft {
  if (draft.planes === null) {
    return draft
  }
  if (choice === "auto") {
    return {
      ...draft,
      planeAuto: true,
      numbers: {
        ...draft.numbers,
        strike: EMPTY_CELL,
        dip: EMPTY_CELL,
        rake: EMPTY_CELL,
      },
    }
  }
  return withPlane(draft, draft.planes[choice], draft.planes.from)
}

/** Which nodal plane the form uses; null when other angles were typed in. */
export function planeChoice(draft: Draft): PlaneChoice | null {
  if (draft.planes === null) {
    return null
  }
  if (draft.planeAuto) {
    return "auto"
  }
  const typed = ANGLES.map((key) => parseNumber(draft.numbers[key].text))
  const is = (plane: Plane) => plane.every((v, i) => v === typed[i])
  return is(draft.planes.first)
    ? "first"
    : is(draft.planes.second)
      ? "second"
      : null
}
