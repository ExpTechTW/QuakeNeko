import { expect, it } from "vitest"

import { appendLogEntries, type LogEntry } from "./LogWindow.tsx"

function entry(seq: number, message = `m${seq}`): LogEntry {
  return { seq, time: "12:00:00.000", level: "info", target: "qn", message }
}

/** The window's old way: one `setEntries` per streamed entry. */
function oneByOne(
  start: LogEntry[],
  incoming: LogEntry[],
  max: number
): LogEntry[] {
  let entries = start
  for (const item of incoming) {
    if (entries.length > 0 && entries[entries.length - 1]?.seq === item.seq) {
      continue
    }
    const next = [...entries, item]
    entries = next.length > max ? next.slice(next.length - max) : next
  }
  return entries
}

it("appends a batch as appending its entries one by one would", () => {
  const start = [entry(1), entry(2)]
  const batch = [entry(3), entry(3), entry(4), entry(2), entry(5), entry(5)]
  expect(appendLogEntries(start, batch, 100)).toEqual(
    oneByOne(start, batch, 100)
  )
  expect(appendLogEntries(start, batch, 100).map((item) => item.seq)).toEqual([
    1, 2, 3, 4, 2, 5,
  ])
})

it("skips an entry repeating the last one, also across batches", () => {
  const start = [entry(1), entry(2)]
  expect(appendLogEntries(start, [entry(2)], 100)).toBe(start)
  expect(appendLogEntries(start, [], 100)).toBe(start)
  expect(
    appendLogEntries(start, [entry(2), entry(3)], 100).map((item) => item.seq)
  ).toEqual([1, 2, 3])
})

it("keeps only the newest entries past the cap", () => {
  const start = Array.from({ length: 5 }, (_, i) => entry(i))
  const batch = Array.from({ length: 4 }, (_, i) => entry(10 + i))
  const got = appendLogEntries(start, batch, 6)
  expect(got).toEqual(oneByOne(start, batch, 6))
  expect(got.map((item) => item.seq)).toEqual([3, 4, 10, 11, 12, 13])
  const many = Array.from({ length: 20 }, (_, i) => entry(100 + i))
  expect(appendLogEntries(start, many, 6)).toEqual(oneByOne(start, many, 6))
})
