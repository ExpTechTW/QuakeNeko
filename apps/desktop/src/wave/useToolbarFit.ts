import { useCallback, useLayoutEffect, useRef, useState } from "react"

import { useDocumentDensity } from "@/lib/density.ts"

import {
  fitToolbar,
  type ToolbarFit,
  type ToolbarFitInput,
  type ToolbarGroupId,
} from "./toolbarFit.ts"

/**
 * What the line measures: the fixed parts (time, 自動挑選, `⋯`), the groups
 * and the status.
 */
export type ToolbarPart =
  "time" | "more" | "autopick" | "status" | ToolbarGroupId

/**
 * 自動挑選's part carries this attribute while it shows its icon alone: its
 * width then is the icon width (`autopickIcon`), else its whole width.
 */
const ICON_ONLY_ATTR = "data-icon-only"

/**
 * The time group carries this attribute while 自動挑選 shows its icon alone:
 * its span may then be narrower than its usual 64 px, so it is never
 * counted narrower than it was (else the label would come back, the span
 * widen, and the two take turns).
 */
const SQUEEZED_ATTR = "data-squeezed"

/** A width the hook remembers: a part's, or 自動挑選's icon-alone width. */
type Remembered = ToolbarPart | "autopickIcon"

type PartRef = (node: HTMLElement | null) => () => void

export interface ToolbarFitState {
  /**
   * The line, without padding or border: its width is the room the parts
   * share.
   */
  lineRef: (node: HTMLElement | null) => () => void
  /** A part's wrapper: its border box is the part's width on the line. */
  partRef: (part: ToolbarPart) => PartRef
  /** Groups in `⋯`, in priority order. */
  moved: readonly ToolbarGroupId[]
  /** Whether the status label has room. */
  status: boolean
  /** 自動挑選 shows its icon alone (`fitToolbar`'s `primaryIcon`). */
  primaryIcon: boolean
}

/**
 * A part's width with its content whole: its border box, plus what a
 * `data-toolbar-shrink` label inside it lost to truncation. The time group
 * may give way that much when even it and `⋯` do not fit; the fit still
 * counts it whole, so no group takes that room.
 */
function wholeWidth(node: Element, width: number): number {
  let clipped = 0
  for (const label of node.querySelectorAll("[data-toolbar-shrink]")) {
    clipped += Math.max(0, label.scrollWidth - label.clientWidth)
  }
  return width + clipped
}

function sameFit(a: ToolbarFit, b: ToolbarFit): boolean {
  return (
    a.status === b.status &&
    a.primaryIcon === b.primaryIcon &&
    a.moved.length === b.moved.length &&
    a.moved.every((id, i) => b.moved[i] === id)
  )
}

/**
 * Keeps the wave toolbar on one line (`fitToolbar`). `present` lists the
 * groups the window offers now, `hasStatus` whether a status label is up,
 * `hasAutopick` whether 自動挑選 is on the line (review desk, data loaded).
 *
 * A `ResizeObserver` watches the line and every part on it, so the fit is
 * worked out again when the pane resizes or a control's content changes
 * width, and at no other time. A group in `⋯` is not on the line: its last
 * measured width stands in for it. A group never measured counts as zero
 * wide, so it goes on the line and is measured there, before paint: the
 * layout effect below reads the parts whenever the set of groups on the line
 * changes. A density change resizes every part, those in `⋯` too, so then
 * every width is forgotten and measured again: the groups in `⋯` come back
 * on the line for that measure, before paint. 自動挑選 is measured the same
 * way: its whole width while it shows its label, its icon width while it
 * shows its icon alone; a width never measured counts as zero, so it shows
 * its label to be measured.
 */
export function useToolbarFit(
  present: readonly ToolbarGroupId[],
  hasStatus: boolean,
  hasAutopick: boolean
): ToolbarFitState {
  const widths = useRef(new Map<Remembered, number>())
  const nodes = useRef(new Map<ToolbarPart, HTMLElement>())
  const partOf = useRef(new WeakMap<Element, ToolbarPart>())
  const refs = useRef(new Map<ToolbarPart, PartRef>())
  const line = useRef<HTMLElement | null>(null)
  const available = useRef<number | null>(null)
  const observer = useRef<ResizeObserver | null>(null)
  const [fit, setFit] = useState<ToolbarFit>({
    shown: [...present],
    moved: [],
    status: hasStatus,
    primaryIcon: false,
  })
  // The latest inputs, for the observer's callback, which outlives renders.
  const inputs = useRef({ present, hasStatus, hasAutopick })
  inputs.current = { present, hasStatus, hasAutopick }

  const recompute = useCallback(() => {
    if (available.current === null) {
      return
    }
    const known = widths.current
    const groups: ToolbarFitInput["widths"] = {}
    for (const id of inputs.current.present) {
      groups[id] = known.get(id) ?? 0
    }
    const next = fitToolbar({
      available: available.current,
      fixed: (known.get("time") ?? 0) + (known.get("more") ?? 0),
      primary: inputs.current.hasAutopick
        ? {
            whole: known.get("autopick") ?? 0,
            icon: known.get("autopickIcon") ?? 0,
          }
        : undefined,
      widths: groups,
      status: inputs.current.hasStatus ? (known.get("status") ?? 0) : undefined,
    })
    setFit((prev) => (sameFit(prev, next) ? prev : next))
  }, [])

  /** Records a part's width; a part out of the layout keeps its last one. */
  const record = useCallback(
    (part: ToolbarPart, node: Element, width: number) => {
      if (width <= 0) {
        return
      }
      const whole = wholeWidth(node, width)
      if (part === "autopick" && node.hasAttribute(ICON_ONLY_ATTR)) {
        widths.current.set("autopickIcon", whole)
      } else if (part === "time" && node.hasAttribute(SQUEEZED_ATTR)) {
        widths.current.set(
          "time",
          Math.max(widths.current.get("time") ?? 0, whole)
        )
      } else {
        widths.current.set(part, whole)
      }
    },
    []
  )

  useLayoutEffect(() => {
    const ro = new ResizeObserver((entries) => {
      for (const entry of entries) {
        if (entry.target === line.current) {
          available.current = entry.contentRect.width
          continue
        }
        const part = partOf.current.get(entry.target)
        if (part !== undefined) {
          const box = entry.borderBoxSize?.[0]
          record(
            part,
            entry.target,
            box ? box.inlineSize : entry.target.getBoundingClientRect().width
          )
        }
      }
      recompute()
    })
    observer.current = ro
    if (line.current) {
      ro.observe(line.current)
    }
    for (const node of nodes.current.values()) {
      ro.observe(node)
    }
    return () => {
      ro.disconnect()
      observer.current = null
    }
  }, [record, recompute])

  const lineRef = useCallback((node: HTMLElement | null) => {
    line.current = node
    if (node) {
      observer.current?.observe(node)
    }
    return () => {
      if (node) {
        observer.current?.unobserve(node)
      }
      if (line.current === node) {
        line.current = null
      }
    }
  }, [])

  const partRef = useCallback((part: ToolbarPart): PartRef => {
    const cached = refs.current.get(part)
    if (cached) {
      return cached
    }
    const ref: PartRef = (node) => {
      if (node) {
        nodes.current.set(part, node)
        partOf.current.set(node, part)
        observer.current?.observe(node)
      }
      return () => {
        if (node) {
          observer.current?.unobserve(node)
        }
        if (nodes.current.get(part) === node) {
          nodes.current.delete(part)
        }
      }
    }
    refs.current.set(part, ref)
    return ref
  }, [])

  // Measure synchronously when the parts on the line change (the first
  // render, a group offered or withdrawn, a group moved in or out, the
  // status shown or hidden, 自動挑選 shown, hidden, or switching between
  // its label and its icon alone), so the line is right before it is
  // painted.
  // Content changes inside a part come through the observer.
  const presentKey = present.join(" ")
  const movedKey = fit.moved.join(" ")
  const density = useDocumentDensity()
  const shownDensity = useRef(density)
  useLayoutEffect(() => {
    if (shownDensity.current === density) {
      return
    }
    shownDensity.current = density
    widths.current.clear()
    const el = line.current
    if (el) {
      available.current = el.getBoundingClientRect().width
    }
    for (const [part, node] of nodes.current) {
      record(part, node, node.getBoundingClientRect().width)
    }
    recompute()
  }, [density, record, recompute])
  useLayoutEffect(() => {
    const el = line.current
    if (!el) {
      return
    }
    available.current = el.getBoundingClientRect().width
    for (const [part, node] of nodes.current) {
      record(part, node, node.getBoundingClientRect().width)
    }
    recompute()
  }, [
    presentKey,
    movedKey,
    hasStatus,
    fit.status,
    hasAutopick,
    fit.primaryIcon,
    record,
    recompute,
  ])

  return {
    lineRef,
    partRef,
    moved: fit.moved,
    status: fit.status,
    primaryIcon: hasAutopick && fit.primaryIcon,
  }
}
