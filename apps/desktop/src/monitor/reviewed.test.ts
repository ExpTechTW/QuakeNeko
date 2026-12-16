import { describe, expect, it } from "vitest"

import type { SavedSource } from "@/engine/client.ts"
import { reviewedAutoIds, savedEpicentre } from "./reviewed.ts"

const auto = (id: string): { source: SavedSource } => ({
  source: { kind: "auto", id },
})

describe("reviewedAutoIds", () => {
  it("collects the automatic ids the saved events name, once each", () => {
    expect([
      ...reviewedAutoIds([
        auto("qn-a"),
        { source: null },
        auto("qn-b"),
        auto("qn-a"),
      ]),
    ]).toEqual(["qn-a", "qn-b"])
  })

  it("is empty before the list arrives and for files without a source", () => {
    expect(reviewedAutoIds(null).size).toBe(0)
    expect(reviewedAutoIds(undefined).size).toBe(0)
    expect(reviewedAutoIds([]).size).toBe(0)
    expect(reviewedAutoIds([{ source: null }]).size).toBe(0)
    // An item from a sender without the field at all.
    expect(reviewedAutoIds([{} as { source: SavedSource | null }]).size).toBe(0)
  })

  it("ignores a blank id and other kinds", () => {
    expect(reviewedAutoIds([auto(""), auto("  ")]).size).toBe(0)
    const other = {
      source: { kind: "catalog", id: "us1" } as unknown as SavedSource,
    }
    expect(reviewedAutoIds([other]).size).toBe(0)
  })
})

describe("savedEpicentre", () => {
  it("is the listed epicentre", () => {
    expect(savedEpicentre({ lat: 23.85, lon: 121.6 })).toEqual({
      lat: 23.85,
      lon: 121.6,
    })
    expect(savedEpicentre({ lat: 0, lon: 0 })).toEqual({ lat: 0, lon: 0 })
  })

  it("is null without one", () => {
    expect(savedEpicentre({ lat: null, lon: null })).toBeNull()
    expect(savedEpicentre({ lat: 23.85, lon: null })).toBeNull()
    expect(savedEpicentre({ lat: Number.NaN, lon: 121.6 })).toBeNull()
    expect(
      savedEpicentre({} as { lat: number | null; lon: number | null })
    ).toBeNull()
  })
})
