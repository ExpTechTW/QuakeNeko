import { expect, it } from "vitest"

import type { TsunamiClient } from "@/engine/tsunamiClient.ts"
import { FieldCache } from "./fieldCache.ts"

/** The bytes of a picture of one row. */
function bytes(width: number): ArrayBuffer {
  const buffer = new ArrayBuffer(64 + width * 4)
  const head = new DataView(buffer)
  ;[0, 1, 0, 1, width, 1, Number.NaN, 0].forEach((v, i) =>
    head.setFloat64(i * 8, v, true)
  )
  return buffer
}

function counted(answer: () => Promise<ArrayBuffer>) {
  const asked: string[] = []
  const client = {
    field: (id: number, field: string, grid: number, frame?: number) => {
      asked.push(`${id}/${field}/${grid}/${frame ?? ""}`)
      return answer()
    },
  } as unknown as TsunamiClient
  return { asked, client }
}

it("reads each picture once", async () => {
  const { asked, client } = counted(() => Promise.resolve(bytes(4)))
  const cache = new FieldCache(client)
  await Promise.all([
    cache.get(1, "surface", 0, 3),
    cache.get(1, "surface", 0, 3),
  ])
  await cache.get(1, "surface", 0, 4)
  expect(asked).toEqual(["1/surface/0/3", "1/surface/0/4"])
})

it("gives up the one that was not used longest when the room is full", async () => {
  const { asked, client } = counted(() => Promise.resolve(bytes(4)))
  const cache = new FieldCache(client, 2 * 80)
  await cache.get(1, "surface", 0, 0)
  await cache.get(1, "surface", 0, 1)
  await cache.get(1, "surface", 0, 0)
  await cache.get(1, "surface", 0, 2)
  asked.length = 0
  await cache.get(1, "surface", 0, 0)
  await cache.get(1, "surface", 0, 2)
  expect(asked).toEqual([])
  await cache.get(1, "surface", 0, 1)
  expect(asked).toEqual(["1/surface/0/1"])
})

it("asks again after a failure, and after a run is forgotten", async () => {
  let fail = true
  const { asked, client } = counted(() =>
    fail ? Promise.reject(new Error("gone")) : Promise.resolve(bytes(2))
  )
  const cache = new FieldCache(client)
  await expect(cache.get(1, "depth", 0)).rejects.toThrow("gone")
  fail = false
  await cache.get(1, "depth", 0)
  await cache.get(12, "depth", 0)
  expect(asked).toHaveLength(3)
  cache.forget(1)
  await cache.get(12, "depth", 0)
  expect(asked).toHaveLength(3)
  await cache.get(1, "depth", 0)
  expect(asked).toHaveLength(4)
})
