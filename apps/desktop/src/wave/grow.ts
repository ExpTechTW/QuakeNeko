/**
 * Grow-only storage for the frame hot path. Frames arrive several times a
 * second with sizes that wobble by a column or two; a store sized by
 * {@link grownCapacity} is reallocated only when a frame needs more room, and
 * then to the next power of two, so the wobble never reallocates again.
 */

/** Room for `needed` items in a store holding `capacity`: the same when it fits, else the next power of two. */
export function grownCapacity(capacity: number, needed: number): number {
  if (needed <= capacity) {
    return capacity
  }
  let next = 16
  while (next < needed) {
    next *= 2
  }
  return next
}

/**
 * A reused `Float32Array` that only grows. `take(n)` hands out its first `n`
 * floats; a later `take` overwrites them, so the owner must be the only reader
 * and must not keep a view past its next `take`.
 */
export class GrowFloats {
  private store: Float32Array<ArrayBuffer> = new Float32Array(0)
  private view: Float32Array<ArrayBuffer> = this.store

  /** The first `length` floats. Their contents are kept only while the store did not grow. */
  take(length: number): Float32Array<ArrayBuffer> {
    if (length > this.store.length) {
      this.store = new Float32Array(grownCapacity(this.store.length, length))
    }
    if (this.view.buffer !== this.store.buffer || this.view.length !== length) {
      this.view = this.store.subarray(0, length)
    }
    return this.view
  }
}
