import { useId, useMemo } from "react"

import type { FocalPlaneView } from "@/engine/client.ts"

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
    2 *
      (mne! * gNorth * gEast +
        mnd! * gNorth * gDown +
        med! * gEast * gDown)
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

/** Lower-hemisphere equal-area focal mechanism beachball rendered from a deviatoric MT. */
export function Beachball({
  mt,
  plane1,
  plane2,
  size = 54,
  className,
}: {
  mt: readonly number[]
  plane1: FocalPlaneView
  plane2: FocalPlaneView
  size?: number
  className?: string
}) {
  const clipId = useId()
  const { fillPath, p1Path, p2Path } = useMemo(
    () => ({
      fillPath: compressionalPath(mt),
      p1Path: nodalPlanePath(plane1),
      p2Path: nodalPlanePath(plane2),
    }),
    [mt, plane1, plane2]
  )

  return (
    <svg
      width={size}
      height={size}
      viewBox="-1.08 -1.08 2.16 2.16"
      role="img"
      aria-label={`Focal mechanism NP1 ${Math.round(plane1.strike)}/${Math.round(plane1.dip)}/${Math.round(plane1.rake)}`}
      data-cmt-beachball
      className={className}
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
    </svg>
  )
}
