import { expect, it } from "vitest"

import { historyQueryBase } from "./historyWindow.ts"

const T = 1_797_598_500 // 2026-12-18 12:55:00 UTC

it("follows the imported files' whole span, rounded outward", () => {
  expect(historyQueryBase({ t0: T - 0.4, t1: T + 777.2 }, null)).toStrictEqual({
    start: T - 1,
    span: 779,
  })
})

it("prefers the imported files over the last fetch", () => {
  expect(
    historyQueryBase({ t0: T, t1: T + 600 }, { t0: T - 3600, t1: T - 3300 })
  ).toStrictEqual({ start: T, span: 600 })
})

it("keeps a span of at least one second", () => {
  expect(historyQueryBase({ t0: T, t1: T + 0.2 }, null)).toStrictEqual({
    start: T,
    span: 1,
  })
})

it("falls back to the last fetch when the files hold no window", () => {
  for (const files of [
    null,
    { t0: T, t1: T },
    { t0: Number.NaN, t1: T + 60 },
    { t0: T + 60, t1: T },
  ]) {
    expect(historyQueryBase(files, { t0: T, t1: T + 1800 })).toStrictEqual({
      start: T,
      span: 1800,
    })
  }
})

it("takes a fetch's span only when it is a listed one", () => {
  expect(historyQueryBase(null, { t0: T + 0.7, t1: T + 412 })).toStrictEqual({
    start: T,
    span: undefined,
  })
  expect(historyQueryBase(null, { t0: T, t1: null })).toStrictEqual({
    start: T,
    span: undefined,
  })
})

it("holds nothing without files or a fetch", () => {
  expect(historyQueryBase(null, null)).toStrictEqual({
    start: undefined,
    span: undefined,
  })
  expect(historyQueryBase(null, { t0: null, t1: null })).toStrictEqual({
    start: undefined,
    span: undefined,
  })
})
