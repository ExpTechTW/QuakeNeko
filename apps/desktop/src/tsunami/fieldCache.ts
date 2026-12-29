import {
  decodeField,
  type FieldPicture,
  type TsunamiField,
} from "@/engine/tsunami.ts"
import type { TsunamiClient } from "@/engine/tsunamiClient.ts"

/** Bytes kept of the pictures that were read, the newest used last. */
const BUDGET_BYTES = 256 * 1024 * 1024

/**
 * The pictures of finished runs, read once each. The oldest go when they take
 * too much room; a run's pictures go with its tab.
 */
export class FieldCache {
  private readonly client: TsunamiClient
  private readonly budget: number
  private readonly kept = new Map<string, Promise<FieldPicture>>()
  private readonly sizes = new Map<string, number>()

  constructor(client: TsunamiClient, budget = BUDGET_BYTES) {
    this.client = client
    this.budget = budget
  }

  get(
    id: number,
    field: TsunamiField,
    grid: number,
    frame?: number
  ): Promise<FieldPicture> {
    const key = `${id}/${field}/${grid}/${frame ?? ""}`
    const found = this.kept.get(key)
    if (found !== undefined) {
      this.kept.delete(key)
      this.kept.set(key, found)
      return found
    }
    const picture = this.client.field(id, field, grid, frame).then((bytes) => {
      if (this.kept.has(key)) {
        this.sizes.set(key, bytes.byteLength)
        this.trim(key)
      }
      return decodeField(bytes)
    })
    this.kept.set(key, picture)
    picture.catch(() => this.drop(key))
    return picture
  }

  /** Forgets the pictures of run `id`. */
  forget(id: number): void {
    for (const key of this.kept.keys()) {
      if (key.startsWith(`${id}/`)) {
        this.drop(key)
      }
    }
  }

  private drop(key: string): void {
    this.kept.delete(key)
    this.sizes.delete(key)
  }

  private trim(newest: string): void {
    let used = 0
    for (const size of this.sizes.values()) {
      used += size
    }
    for (const key of this.kept.keys()) {
      if (used <= this.budget) {
        return
      }
      const size = this.sizes.get(key)
      if (key !== newest && size !== undefined) {
        used -= size
        this.drop(key)
      }
    }
  }
}
