import { describe, expect, it } from "vitest"

import { formatSignificant } from "./significant"

describe("formatSignificant", () => {
  it("keeps four significant digits in plain notation", () => {
    expect(formatSignificant(512.3456)).toBe("512.3")
    expect(formatSignificant(12.3456)).toBe("12.35")
    expect(formatSignificant(1.23456)).toBe("1.235")
    expect(formatSignificant(0.123456)).toBe("0.1235")
    expect(formatSignificant(0.0034)).toBe("0.003400")
    expect(formatSignificant(9.62e-4)).toBe("0.0009620")
    expect(formatSignificant(9.39e-6)).toBe("0.000009390")
    expect(formatSignificant(-2.71e-5)).toBe("-0.00002710")
  })

  it("shows values of four or more integer digits whole", () => {
    expect(formatSignificant(1000)).toBe("1000")
    expect(formatSignificant(1234.56)).toBe("1235")
    expect(formatSignificant(12345.6)).toBe("12346")
  })

  it("carries a rounding into the next digit", () => {
    expect(formatSignificant(999.96)).toBe("1000")
    expect(formatSignificant(9.99996)).toBe("10.00")
    expect(formatSignificant(0.00099996)).toBe("0.001000")
  })

  it("never uses scientific notation", () => {
    for (const v of [1e-9, 3.3e-7, 4.5e-12, 7.77e-3]) {
      expect(formatSignificant(v)).not.toMatch(/e/i)
    }
  })

  it("prints zero and non-finite values plainly", () => {
    expect(formatSignificant(0)).toBe("0")
    expect(formatSignificant(-0)).toBe("0")
    expect(formatSignificant(Number.NaN)).toBe("—")
    expect(formatSignificant(Number.POSITIVE_INFINITY)).toBe("—")
  })

  it("takes another digit count", () => {
    expect(formatSignificant(0.0034567, 2)).toBe("0.0035")
    expect(formatSignificant(123.456, 3)).toBe("123")
  })
})
