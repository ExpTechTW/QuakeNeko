import { expect, it } from "vitest"

import {
  isUnread,
  markSeen,
  readSeen,
  SEEN_MAX,
  unreadAutoCount,
} from "./unread.ts"

type Row = {
  id: string
  revision: number
  status: "open" | "final" | "withdrawn"
}

const row = (
  id: string,
  revision = 1,
  status: Row["status"] = "open"
): Row => ({ id, revision, status })

it("marks new and changed events unread, never withdrawn ones", () => {
  const seen = { a: 1, b: 2 }
  expect(isUnread(row("a", 1), seen)).toBe(false)
  expect(isUnread(row("a", 2), seen)).toBe(true)
  expect(isUnread(row("b", 2, "final"), seen)).toBe(false)
  expect(isUnread(row("c"), seen)).toBe(true)
  expect(isUnread(row("c", 1, "withdrawn"), seen)).toBe(false)
  expect(isUnread(row("a", 5, "withdrawn"), seen)).toBe(false)
  expect(
    unreadAutoCount(
      [row("a", 2), row("b", 2), row("c"), row("d", 1, "withdrawn")],
      seen
    )
  ).toBe(2)
  expect(unreadAutoCount([], seen)).toBe(0)
})

it("marks everything viewed and keeps the same object when nothing changed", () => {
  const seen = { a: 1 }
  const next = markSeen(seen, [row("a", 2), row("b")])
  expect(next).toEqual({ a: 2, b: 1 })
  expect(unreadAutoCount([row("a", 2), row("b")], next)).toBe(0)
  expect(markSeen(next, [row("a", 2), row("b")])).toBe(next)
  // A lower revision (a replay list reusing an id) does not go back.
  expect(markSeen(next, [row("a", 1)])).toBe(next)
})

it("keeps other ids, so a replay does not make the live list unread", () => {
  const live = markSeen({}, [row("live-1"), row("live-2")])
  const replay = markSeen(live, [row("replay-1")])
  expect(unreadAutoCount([row("live-1"), row("live-2")], replay)).toBe(0)
})

it("drops ids that are not listed once the map grows too large", () => {
  const big: Record<string, number> = {}
  for (let i = 0; i < SEEN_MAX; i += 1) {
    big[`old-${i}`] = 1
  }
  const next = markSeen(big, [row("new", 3), row("old-1", 2)])
  expect(next).toEqual({ new: 3, "old-1": 2 })
})

it("reads only id → revision pairs back", () => {
  expect(readSeen(null)).toEqual({})
  expect(readSeen([1, 2])).toEqual({})
  expect(readSeen("x")).toEqual({})
  expect(readSeen({ a: 2, b: "3", c: Number.NaN, d: 0 })).toEqual({
    a: 2,
    d: 0,
  })
})
