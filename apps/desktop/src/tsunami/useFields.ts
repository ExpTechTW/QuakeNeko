import { useEffect, useRef, useState } from "react"

import {
  decodeField,
  type FieldPicture,
  type TsunamiOutcome,
  type TsunamiRunView,
} from "@/engine/tsunami.ts"
import type { TsunamiClient } from "@/engine/tsunamiClient.ts"
import {
  arrivalScale,
  heightScale,
  type FieldScale,
} from "@/lib/tsunamiScale.ts"
import type { FieldCache } from "./fieldCache.ts"
import type { FieldScene } from "./mapRasters.ts"
import type { Layer } from "./tabs.ts"

/** The value farthest from zero. */
function peak(pictures: readonly FieldPicture[]): number {
  let most = 0
  for (const { data } of pictures) {
    for (const v of data) {
      const size = Math.abs(v)
      if (size > most) {
        most = size
      }
    }
  }
  return most
}

/** The colours of a layer of a finished run, drawn from `pictures`. */
export function layerScale(
  layer: Layer,
  limits: TsunamiOutcome["limits"],
  pictures: readonly FieldPicture[]
): FieldScale {
  switch (layer) {
    case "max_eta":
      return heightScale("height", limits.max_eta)
    case "surface":
      return heightScale("signed", limits.max_eta)
    case "uplift":
    case "initial":
      return heightScale(
        "signed",
        Math.max(Math.abs(limits.uplift_min), Math.abs(limits.uplift_max))
      )
    case "max_speed":
      return { kind: "speed" }
    case "depth":
      return { kind: "depth" }
    case "arrival_s":
      return arrivalScale(peak(pictures))
  }
}

export interface Shown {
  /** What it is of; another tab or layer has another one. */
  key: string
  scene: FieldScene
  /** The moment it shows, for the wave field: its index and its time. */
  frame: number
  timeS: number | null
}

/**
 * The fields of a finished run for the map. The scene stays until the next one
 * is read, so stepping through the moments does not flicker.
 */
export function useResultScene(
  cache: FieldCache,
  outcome: TsunamiOutcome | null,
  layer: Layer,
  frame: number
): { shown: Shown | null; error: string | null } {
  const [shown, setShown] = useState<Shown | null>(null)
  const [error, setError] = useState<string | null>(null)
  useEffect(() => {
    if (outcome === null) {
      setShown(null)
      return undefined
    }
    let current = true
    const { id, grids } = outcome
    const all = grids.map((_, i) => i)
    const surface = layer === "surface"
    setError(null)
    // The wave field is kept on the outer grid only.
    const pictures = surface
      ? [cache.get(id, "surface", 0, frame)]
      : all.map((grid) => cache.get(id, layer, grid))
    Promise.all([
      Promise.all(pictures),
      Promise.all(all.map((grid) => cache.get(id, "depth", grid))),
    ])
      .then(([fields, depths]) => {
        if (current) {
          setShown({
            key: `${id}/${layer}`,
            scene: {
              pictures: fields,
              scale: layerScale(layer, outcome.limits, fields),
              depths,
            },
            frame,
            timeS: fields[0]?.time_s ?? null,
          })
        }
      })
      .catch((caught: unknown) => {
        if (current) {
          setError(caught instanceof Error ? caught.message : String(caught))
        }
      })
    return () => {
      current = false
    }
  }, [cache, outcome, layer, frame])
  return { shown, error }
}

/**
 * The newest moment of a running simulation, read when the engine counts a new
 * one. One is read at a time: a slow page skips moments and does not queue.
 */
export function useLiveScene(
  client: TsunamiClient,
  run: TsunamiRunView | undefined
): Shown | null {
  const [shown, setShown] = useState<Shown | null>(null)
  const wanted = useRef<Moment | null>(null)
  const reading = useRef(false)
  /** The highest water of the run so far: its scale does not change back. */
  const highest = useRef({ id: -1, height: 0 })
  const id = run?.state === "running" ? run.id : null
  const frame = run?.frame ?? 0
  useEffect(() => {
    if (id === null) {
      wanted.current = null
      setShown(null)
      return
    }
    wanted.current = frame > 0 ? { id, frame } : null
    if (reading.current || frame === 0) {
      return
    }
    reading.current = true
    void readNewest(client, wanted, (read, picture) => {
      const before = highest.current.id === read.id ? highest.current.height : 0
      const height = Math.max(before, peak([picture]))
      highest.current = { id: read.id, height }
      setShown({
        key: `${read.id}/live`,
        scene: {
          pictures: [picture],
          scale: heightScale("signed", height),
          depths: null,
        },
        frame: read.frame,
        timeS: picture.time_s,
      })
    }).finally(() => {
      reading.current = false
    })
  }, [client, id, frame])
  return id !== null && shown?.key === `${id}/live` ? shown : null
}

interface Moment {
  id: number
  frame: number
}

async function readNewest(
  client: TsunamiClient,
  wanted: { current: Moment | null },
  show: (read: Moment, picture: FieldPicture) => void
): Promise<void> {
  let read: Moment | null = null
  while (wanted.current !== null && wanted.current !== read) {
    read = wanted.current
    try {
      const picture = decodeField(await client.field(read.id, "surface", 0))
      if (wanted.current?.id === read.id) {
        show(read, picture)
      }
    } catch {
      // The run ended between the notice and the question.
      return
    }
  }
}
