import { expect, it } from "vitest"

import { GrowFloats, grownCapacity } from "./grow.ts"

it("keeps the capacity while it fits, else grows to the next power of two", () => {
  expect(grownCapacity(0, 0)).toBe(0)
  expect(grownCapacity(2048, 2048)).toBe(2048)
  expect(grownCapacity(2048, 1)).toBe(2048)
  expect(grownCapacity(0, 1)).toBe(16)
  expect(grownCapacity(0, 2000)).toBe(2048)
  expect(grownCapacity(2048, 2049)).toBe(4096)
  // A capacity it did not pick grows to a power of two as well.
  expect(grownCapacity(7, 9)).toBe(16)
  expect(grownCapacity(999, 1001)).toBe(1024)
  // One more item than it picked doubles it.
  for (const capacity of [16, 1024, 4096, 1 << 20]) {
    expect(grownCapacity(capacity, capacity + 1)).toBe(2 * capacity)
  }
})

it("hands out views of one store that only grows", () => {
  const scratch = new GrowFloats()
  expect(scratch.take(0).length).toBe(0)
  const first = scratch.take(10)
  expect(first.length).toBe(10)
  first.set([1, 2, 3])
  // The same length is the same view, a shorter one shares the store.
  expect(scratch.take(10)).toBe(first)
  const shorter = scratch.take(4)
  expect(shorter.buffer).toBe(first.buffer)
  expect(Array.from(shorter.subarray(0, 3))).toEqual([1, 2, 3])
  expect(scratch.take(16).buffer).toBe(first.buffer)
  // Growing allocates once, to a power of two.
  const grown = scratch.take(17)
  expect(grown.buffer).not.toBe(first.buffer)
  expect(grown.buffer.byteLength).toBe(32 * 4)
  for (const length of [20, 32, 3, 31]) {
    expect(scratch.take(length).buffer).toBe(grown.buffer)
  }
})
