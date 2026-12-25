import type { Map as MaplibreMap } from "maplibre-gl"

/** One mark of an overlay layer. */
export interface Mark {
  el: HTMLElement
  lng: number
  lat: number
  /** The transform last written, to skip writing the same one. */
  transform: string
}

/**
 * HTML marks in one overlay layer over the map's canvas, rather than a
 * MapLibre `Marker` (its own compositing layer and five listeners) each. One
 * `move` listener places them all: unrounded while the map moves, on whole
 * pixels once it stops, as a `Marker` does.
 */
export abstract class OverlayLayer<T extends Mark> {
  protected marks: T[] = []
  protected readonly layer = document.createElement("div")
  private map: MaplibreMap | null = null
  /** Moves a mark from its point's left edge and top to where it is anchored. */
  private readonly anchor: string
  private readonly offsetX: number
  private readonly onMove = () => this.place(false)
  private readonly onMoveEnd = () => this.place(true)

  constructor(anchor: string, offsetX: number) {
    this.anchor = anchor
    this.offsetX = offsetX
    this.layer.style.position = "absolute"
    this.layer.style.left = "0"
    this.layer.style.top = "0"
    this.layer.style.pointerEvents = "none"
  }

  clear() {
    for (const mark of this.marks) {
      mark.el.remove()
    }
    this.marks = []
    if (this.map) {
      this.map.off("move", this.onMove)
      this.map.off("moveend", this.onMoveEnd)
      this.map = null
    }
    this.layer.remove()
  }

  protected attach(map: MaplibreMap) {
    if (this.map === map) {
      return
    }
    this.clear()
    this.map = map
    map.getCanvasContainer().append(this.layer)
    map.on("move", this.onMove)
    map.on("moveend", this.onMoveEnd)
  }

  /** `(x, y)` is where `mark`'s point is drawn, before rounding. */
  protected placed?(mark: T, x: number, y: number): void

  protected place(round: boolean) {
    const map = this.map
    if (!map) {
      return
    }
    for (const mark of this.marks) {
      const at = map.project([mark.lng, mark.lat])
      this.placed?.(mark, at.x, at.y)
      const x = at.x + this.offsetX
      const transform = `${this.anchor} translate(${round ? Math.round(x) : x}px, ${round ? Math.round(at.y) : at.y}px)`
      if (mark.transform !== transform) {
        mark.transform = transform
        mark.el.style.transform = transform
      }
    }
  }
}
