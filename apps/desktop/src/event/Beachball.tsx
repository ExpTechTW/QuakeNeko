import { useId, useMemo } from "react"

import type { FocalPlaneView } from "@/engine/client.ts"
import { cn } from "cn"

const GRID_N = 48
const CURVE_STEPS = 48

/**
 * Evaluates far-field P-wave radiation `gᵀ M g` on the lower hemisphere
 * (North-East-Down frame) for Schmidt equal-area disk coordinates `(x, y)`
 * where `x` points East, `y` points North (`x² + y² ≤ 1`).
 */
function radiationAtDisk(mt: readonly number[], x: number, y: number): number {
  const r2 = x * x + y * y
  if (r2 > 1) {
    return 0
  }
  // Equal-area (Schmidt) lower-hemisphere projection:
  // r = √2 · sin(i / 2) => sin(i) = r · √(2 − r²), cos(i) = 1 − r² (downward).
  const gDown = 1 - r2
  const scale = Math.sqrt(Math.max(0, 2 - r2))
  const gEast = x * scale
  const gNorth = y * scale
  const [mnn, mee, mdd, mne, mnd, med] = mt
  return (
    mnn! * gNorth * gNorth +
    mee! * gEast * gEast +
    mdd! * gDown * gDown +
    2 * (mne! * gNorth * gEast + mnd! * gNorth * gDown + med! * gEast * gDown)
  )
}

/** Projects a lower-hemisphere nodal plane (strike, dip) onto Schmidt equal-area SVG coords. */
function nodalPlanePath(plane: FocalPlaneView): string {
  const strike = (plane.strike * Math.PI) / 180
  const dip = (plane.dip * Math.PI) / 180
  const sf = Math.sin(strike)
  const cf = Math.cos(strike)
  const sd = Math.sin(dip)
  const cd = Math.cos(dip)
  // Two orthogonal unit vectors lying inside the fault plane:
  // u along strike (horizontal), v down-dip (pointing into lower hemisphere).
  const ux = sf
  const uy = cf
  const uz = 0
  const vx = cf * cd
  const vy = -sf * cd
  const vz = sd

  const parts: string[] = []
  for (let i = 0; i <= CURVE_STEPS; i += 1) {
    const phi = (i / CURVE_STEPS) * Math.PI
    const c = Math.cos(phi)
    const s = Math.sin(phi)
    const gEast = c * ux + s * vx
    const gNorth = c * uy + s * vy
    const gDown = Math.max(0, c * uz + s * vz)
    const denom = Math.sqrt(1 + gDown)
    const x = gEast / denom
    const y = -gNorth / denom // SVG +Y is down (South)
    parts.push(`${i === 0 ? "M" : "L"}${x.toFixed(3)} ${y.toFixed(3)}`)
  }
  return parts.join(" ")
}

/** Run-length encoded SVG path of compressional (`gᵀ M g > 0`) regions on the unit disk. */
function compressionalPath(mt: readonly number[]): string {
  const step = 2 / GRID_N
  const segs: string[] = []
  for (let row = 0; row < GRID_N; row += 1) {
    // SVG y runs from -1 (top = North) to +1 (bottom = South); geographic North is -svgY.
    const svgY = -1 + (row + 0.5) * step
    const north = -svgY
    let runStart = -1
    for (let col = 0; col <= GRID_N; col += 1) {
      let inside = false
      if (col < GRID_N) {
        const east = -1 + (col + 0.5) * step
        if (east * east + north * north <= 1.04) {
          inside = radiationAtDisk(mt, east, north) > 0
        }
      }
      if (inside && runStart < 0) {
        runStart = col
      } else if (!inside && runStart >= 0) {
        const x0 = -1 + runStart * step
        const w = (col - runStart) * step
        const y0 = -1 + row * step
        segs.push(
          `M${x0.toFixed(3)} ${y0.toFixed(3)}h${w.toFixed(3)}v${(step + 0.004).toFixed(3)}h${(-w).toFixed(3)}Z`
        )
        runStart = -1
      }
    }
  }
  return segs.join("")
}

/** A principal axis: trend clockwise from north and plunge below the horizontal, degrees. */
export interface PrincipalAxis {
  trend: number
  plunge: number
  /** Unit vector (north, east, down), pointing into the lower hemisphere. */
  ned: [number, number, number]
}

/**
 * Jacobi eigen-decomposition of the symmetric 3 × 3 moment tensor
 * `[nn, ee, dd, ne, nd, ed]` (as the engine's `jacobi_eigen`): eigenvalues
 * and their unit eigenvectors as columns, unsorted.
 */
function eigen(mt: readonly number[]): {
  values: number[]
  vectors: number[][]
} {
  const [nn = 0, ee = 0, dd = 0, ne = 0, nd = 0, ed = 0] = mt
  const a = [
    [nn, ne, nd],
    [ne, ee, ed],
    [nd, ed, dd],
  ]
  const v = [
    [1, 0, 0],
    [0, 1, 0],
    [0, 0, 1],
  ]
  for (let sweep = 0; sweep < 50; sweep += 1) {
    const off = a[0]![1]! ** 2 + a[0]![2]! ** 2 + a[1]![2]! ** 2
    if (off < 1e-30) {
      break
    }
    for (const [p, q] of [
      [0, 1],
      [0, 2],
      [1, 2],
    ] as const) {
      const apq = a[p]![q]!
      if (Math.abs(apq) < 1e-300) {
        continue
      }
      const theta = (a[q]![q]! - a[p]![p]!) / (2 * apq)
      const t =
        Math.sign(theta || 1) / (Math.abs(theta) + Math.sqrt(theta * theta + 1))
      const c = 1 / Math.sqrt(t * t + 1)
      const s = t * c
      for (let k = 0; k < 3; k += 1) {
        const akp = a[k]![p]!
        const akq = a[k]![q]!
        a[k]![p] = c * akp - s * akq
        a[k]![q] = s * akp + c * akq
      }
      for (let k = 0; k < 3; k += 1) {
        const apk = a[p]![k]!
        const aqk = a[q]![k]!
        a[p]![k] = c * apk - s * aqk
        a[q]![k] = s * apk + c * aqk
      }
      for (let k = 0; k < 3; k += 1) {
        const vkp = v[k]![p]!
        const vkq = v[k]![q]!
        v[k]![p] = c * vkp - s * vkq
        v[k]![q] = s * vkp + c * vkq
      }
    }
  }
  return { values: [a[0]![0]!, a[1]![1]!, a[2]![2]!], vectors: v }
}

function axisOf(vectors: number[][], column: number): PrincipalAxis {
  let n = vectors[0]![column]!
  let e = vectors[1]![column]!
  let d = vectors[2]![column]!
  const norm = Math.hypot(n, e, d) || 1
  n /= norm
  e /= norm
  d /= norm
  // Into the lower hemisphere; a horizontal axis takes the trend in [0, 180).
  if (Math.abs(d) < 1e-9) {
    d = 0
    const az = Math.atan2(e, n)
    if (az < -1e-12 || az >= Math.PI - 1e-12) {
      n = -n
      e = -e
    }
  } else if (d < 0) {
    n = -n
    e = -e
    d = -d
  }
  const deg = 180 / Math.PI
  const trend = (((Math.atan2(e, n) * deg) % 360) + 360) % 360
  const plunge = Math.asin(Math.min(1, Math.max(-1, d))) * deg
  return { trend, plunge, ned: [n, e, d] }
}

/**
 * The P (pressure, least eigenvalue) and T (tension, greatest) axes of a
 * moment tensor `[nn, ee, dd, ne, nd, ed]`; null for a zero or non-finite
 * tensor.
 */
export function principalAxes(
  mt: readonly number[]
): { p: PrincipalAxis; t: PrincipalAxis } | null {
  if (mt.length < 6 || mt.some((x) => !Number.isFinite(x))) {
    return null
  }
  if (mt.every((x) => x === 0)) {
    return null
  }
  const { values, vectors } = eigen(mt)
  let lo = 0
  let hi = 0
  for (let i = 1; i < 3; i += 1) {
    if (values[i]! < values[lo]!) {
      lo = i
    }
    if (values[i]! > values[hi]!) {
      hi = i
    }
  }
  if (lo === hi) {
    return null
  }
  return { p: axisOf(vectors, lo), t: axisOf(vectors, hi) }
}

/**
 * Where an axis lands on the Schmidt equal-area disk in the SVG's frame
 * (x east, y south, radius 1 at the horizon), as `nodalPlanePath` projects.
 */
export function axisOnDisk(axis: PrincipalAxis): { x: number; y: number } {
  const [n, e, d] = axis.ned
  const denom = Math.sqrt(1 + Math.max(0, d))
  return { x: e / denom, y: -n / denom }
}

/** The viewBox half-width of the beachball, unit-disk radius 1 plus the outline. */
const VIEW = 1.08

/** Lower-hemisphere equal-area focal mechanism beachball rendered from a deviatoric MT, with its P and T axes. */
export function Beachball({
  mt,
  plane1,
  plane2,
  size = 54,
  className,
  label,
}: {
  mt: readonly number[]
  plane1: FocalPlaneView
  plane2: FocalPlaneView
  size?: number
  className?: string
  /** The accessible name, `eventpanel.beachball_label` with plane 1. */
  label: string
}) {
  const clipId = useId()
  const { fillPath, p1Path, p2Path, axes } = useMemo(
    () => ({
      fillPath: compressionalPath(mt),
      p1Path: nodalPlanePath(plane1),
      p2Path: nodalPlanePath(plane2),
      axes: principalAxes(mt),
    }),
    [mt, plane1, plane2]
  )
  const marks = axes
    ? (["P", "T"] as const).map((name) => {
        const axis = name === "P" ? axes.p : axes.t
        return { name, axis, at: axisOnDisk(axis) }
      })
    : []

  return (
    <span
      className={cn("relative inline-block", className)}
      style={{ width: size, height: size }}
    >
      <svg
        width={size}
        height={size}
        viewBox={`${-VIEW} ${-VIEW} ${2 * VIEW} ${2 * VIEW}`}
        role="img"
        aria-label={label}
        data-cmt-beachball
        className="block"
      >
        <defs>
          <clipPath id={clipId}>
            <circle cx="0" cy="0" r="1" />
          </clipPath>
        </defs>
        <circle
          cx="0"
          cy="0"
          r="1"
          className="fill-background stroke-border"
          strokeWidth="0.06"
        />
        <g clipPath={`url(#${clipId})`}>
          <path d={fillPath} className="fill-accent/85" />
          <path
            d={p1Path}
            fill="none"
            className="stroke-foreground/80"
            strokeWidth="0.045"
          />
          <path
            d={p2Path}
            fill="none"
            className="stroke-foreground/80"
            strokeWidth="0.045"
          />
        </g>
        <circle
          cx="0"
          cy="0"
          r="1"
          fill="none"
          className="stroke-foreground/75"
          strokeWidth="0.055"
        />
        {marks.map(({ name, at }) => (
          // The axis: a dot in the foreground with a background keyline, so
          // it reads on the shaded and the open quadrants alike.
          <circle
            key={name}
            data-cmt-axis-dot={name}
            cx={at.x}
            cy={at.y}
            r="0.075"
            className="fill-foreground stroke-background"
            strokeWidth="0.035"
          />
        ))}
      </svg>
      {marks.map(({ name, axis, at }) => {
        // The letter beside its dot, on the side towards the centre so it
        // stays inside the ball.
        const left = ((at.x + VIEW) / (2 * VIEW)) * 100
        const top = ((at.y + VIEW) / (2 * VIEW)) * 100
        const dx = at.x > 0.35 ? "-130%" : "30%"
        const dy = at.y > 0.35 ? "-110%" : "10%"
        return (
          <span
            key={name}
            aria-hidden="true"
            data-cmt-axis={name}
            data-trend={Math.round(axis.trend)}
            data-plunge={Math.round(axis.plunge)}
            className="pointer-events-none absolute font-mono text-micro leading-none font-semibold text-foreground [text-shadow:0_0_2px_var(--background),0_0_2px_var(--background)]"
            style={{
              left: `${left}%`,
              top: `${top}%`,
              transform: `translate(${dx}, ${dy})`,
            }}
          >
            {name}
          </span>
        )
      })}
    </span>
  )
}
