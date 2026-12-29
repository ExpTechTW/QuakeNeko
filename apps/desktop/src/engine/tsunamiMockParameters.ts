import type {
  Given,
  ParameterGroup,
  ParameterValue,
  Provenance,
  TsunamiParameter,
} from "./tsunami.ts"

/** The parameter list of a mock setup, as the engine builds its own. */

export function givenBy(given: Given<unknown>): Provenance | null {
  return given === null
    ? null
    : given.from === "user"
      ? "entered"
      : { event: given.from }
}

export function valueOf(
  value: number | string | boolean | null
): ParameterValue {
  switch (typeof value) {
    case "number":
      return { type: "number", value }
    case "string":
      return { type: "word", value }
    case "boolean":
      return { type: "flag", value }
    default:
      return { type: "none" }
  }
}

/** Gathers the parameters: `take` settles one and returns its value. */
export class Parameters {
  readonly list: TsunamiParameter[] = []

  push(
    group: ParameterGroup,
    key: string,
    value: ParameterValue,
    provenance: Provenance,
    method = "",
    unit = "",
    decimals = 0
  ) {
    this.list.push({ group, key, value, unit, decimals, provenance, method })
  }

  take<T extends number | string | boolean>(
    group: ParameterGroup,
    key: string,
    given: Given<T>,
    blank: T,
    provenance: Provenance,
    method: string,
    unit = "",
    decimals = 0
  ): T {
    const from = givenBy(given)
    const value = given?.value ?? blank
    this.push(
      group,
      key,
      valueOf(value),
      from ?? provenance,
      from === null ? method : "",
      unit,
      decimals
    )
    return value
  }
}
