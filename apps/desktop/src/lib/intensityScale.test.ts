import { expect, it } from "vitest"

import {
  BELOW_SCALE_STYLE,
  INTENSITY_STEPS,
  intensityStepIndex,
  intensityStepStyle,
  lpgmClassStyle,
  romanLevelStyle,
} from "./intensityScale.ts"

it("maps the engine's ten step labels in order", () => {
  expect(INTENSITY_STEPS.map(intensityStepIndex)).toEqual([
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9,
  ])
  expect(intensityStepIndex(" 5+ ")).toBe(6)
  expect(intensityStepIndex("5強")).toBeNull()
})

it("uses the TREM palette for the ten steps", () => {
  expect(intensityStepStyle("0")).toEqual({ bg: "#202020", fg: "#ffffff" })
  expect(intensityStepStyle("4")).toEqual({ bg: "#ffc800", fg: "#000000" })
  expect(intensityStepStyle("7")).toEqual({ bg: "#9600c8", fg: "#ffffff" })
  expect(intensityStepStyle("unknown")).toEqual(intensityStepStyle("0"))
  const fills = INTENSITY_STEPS.map((s) => intensityStepStyle(s).bg)
  expect(new Set(fills).size).toBe(10)
})

it("clamps long-period classes and roman levels", () => {
  expect(lpgmClassStyle(1).bg).toBe("#0040ff")
  expect(lpgmClassStyle(4).bg).toBe("#a50021")
  expect(lpgmClassStyle(9)).toEqual(lpgmClassStyle(4))
  expect(lpgmClassStyle(-1)).toEqual(intensityStepStyle("0"))
  expect(lpgmClassStyle(Number.NaN)).toEqual(intensityStepStyle("0"))
  expect(romanLevelStyle(7).bg).toBe("#ffff00")
  expect(romanLevelStyle(0)).toEqual(romanLevelStyle(1))
  expect(romanLevelStyle(20)).toEqual(romanLevelStyle(12))
})

it("keeps the below-scale dot apart from every step", () => {
  const fills = INTENSITY_STEPS.map((s) => intensityStepStyle(s).bg)
  expect(fills).not.toContain(BELOW_SCALE_STYLE.bg)
})
