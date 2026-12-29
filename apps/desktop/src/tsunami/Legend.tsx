import { useState } from "react"
import { ChevronDownIcon, ChevronUpIcon } from "lucide-react"

import { useLocale } from "@/state/provider.tsx"
import { fill } from "@/i18n/index.ts"
import type { ThemeName } from "@/lib/tokens.ts"
import {
  bandRgb,
  COAST_CLASS_EDGES,
  coastClassColour,
  rgbCss,
  scaleGradient,
  scaleKnots,
  type FieldScale,
} from "@/lib/tsunamiScale.ts"
import { GAUGE_PATH } from "./mapLayers.ts"
import { MARK_KINDS, type MarkKind } from "./tabs.ts"
import { afterText } from "./text.ts"

/**
 * The map's key: the colour scale of the field with its unit, which always
 * shows, then the marks, each with a switch, which fold away. Drawn with the
 * values the map is drawn with.
 */

/** A lower window starts with the marks folded: the map needs the room. */
const MARKS_FROM_PX = 760

const EN_DASH = "\u2013"

interface LegendTick {
  /** 0–1 along the bar. */
  at: number
  text: string
}

/** Pixels of the bar, and of a character of its labels. */
const BAR_PX = 256
const CHARACTER_PX = 6.7
const APART_PX = 7

/** The ticks whose labels stand apart; the first and the last always stay. */
function thinned(ticks: readonly LegendTick[]): LegendTick[] {
  const half = ({ text }: LegendTick) => (text.length * CHARACTER_PX) / 2
  const clear = (a: LegendTick, b: LegendTick) =>
    (b.at - a.at) * BAR_PX - half(a) - half(b) >= APART_PX
  const last = ticks[ticks.length - 1]!
  const kept = [ticks[0]!]
  for (const tick of ticks.slice(1, -1)) {
    if (clear(kept[kept.length - 1]!, tick) && clear(tick, last)) {
      kept.push(tick)
    }
  }
  return [...kept, last]
}

/** The labels of a scale: its knots, or for a signed one those of both arms. */
export function legendTicks(scale: FieldScale): LegendTick[] {
  if (scale.kind === "arrival") {
    return thinned(
      Array.from({ length: scale.count + 1 }, (_, i) => ({
        at: i / scale.count,
        text: afterText(i * scale.step),
      }))
    )
  }
  const knots = scaleKnots(scale)
  const last = knots.length - 1
  if (scale.kind !== "signed") {
    // Above the last knot the last colour is kept.
    return thinned(
      knots.map((v, i) => ({
        at: i / last,
        text: i === last ? `\u2265${v}` : String(v),
      }))
    )
  }
  const below = [...knots.keys()].slice(2, last).map((i) => ({
    at: 0.5 + i / last / 2,
    text: `\u2212${knots[i]!}`,
  }))
  // Both arms have the same labels, those of the longer text.
  const arm = thinned([{ at: 0.5, text: "0" }, ...below]).slice(1)
  return [
    ...arm.toReversed().map(({ at, text }) => ({ at: 1 - at, text })),
    { at: 0.5, text: "0" },
    ...arm.map(({ at, text }) => ({ at, text: text.slice(1) })),
  ]
}

/** `<0.2`, `0.2–1`, …, `>10`: the heights of a class. */
export function classLabel(cls: number): string {
  const from = COAST_CLASS_EDGES[cls]!
  const to = COAST_CLASS_EDGES[cls + 1]
  return to === undefined
    ? `>${from}`
    : cls === 0
      ? `<${to}`
      : `${from}${EN_DASH}${to}`
}

function ScaleBar({ scale, theme }: { scale: FieldScale; theme: ThemeName }) {
  return (
    <div className="px-4">
      {scale.kind === "arrival" ? (
        <div className="flex h-2.5 overflow-hidden rounded-[2px]">
          {Array.from({ length: scale.count }, (_, i) => (
            <span
              key={i}
              className="flex-1 border-r border-background last:border-r-0"
              style={{
                backgroundColor: rgbCss(bandRgb(theme, i, scale.count)),
              }}
            />
          ))}
        </div>
      ) : (
        <div
          className="h-2.5 rounded-[2px]"
          style={{ backgroundImage: scaleGradient(scale, theme) }}
        />
      )}
      <div className="relative h-3.5 font-mono text-micro tabular-nums">
        {legendTicks(scale).map(({ at, text }) => (
          <span
            key={text}
            data-legend-tick
            className="absolute top-0.5 -translate-x-1/2 leading-none"
            style={{ left: `${at * 100}%` }}
          >
            {text}
          </span>
        ))}
      </div>
    </div>
  )
}

/** A coastal class as the map draws it: a dot, hollow for the lowest. */
export function ClassDot({ cls, theme }: { cls: number; theme: ThemeName }) {
  const colour = coastClassColour(theme, cls)
  return (
    <span
      aria-hidden="true"
      data-coast-class={cls}
      className="inline-block size-2.5 shrink-0 rounded-full border"
      style={{
        backgroundColor: colour ?? "transparent",
        borderColor:
          colour === null ? "var(--muted-foreground)" : "var(--foreground)",
      }}
    />
  )
}

function MarkSwatch({ kind }: { kind: MarkKind }) {
  return (
    <svg viewBox="0 0 11 11" className="size-3 shrink-0" aria-hidden="true">
      {kind === "gauges" ? (
        <path d={GAUGE_PATH} fill="currentColor" />
      ) : (
        <circle
          cx="5.5"
          cy="5.5"
          r={kind === "zones" ? 4.2 : 2.6}
          fill="none"
          stroke="currentColor"
          strokeWidth={kind === "zones" ? 2 : 1}
        />
      )}
    </svg>
  )
}

export function Legend({
  title,
  highest,
  scale,
  theme,
  floods,
  marks,
  hidden,
  onToggle,
}: {
  /** What the colours are, with the unit. */
  title: string
  /** The strongest value there is; null where the scale says it all. */
  highest: string | null
  scale: FieldScale
  theme: ThemeName
  /** Whether the model floods land: its heights at the coast are read as they are. */
  floods: boolean
  /** How many marks of each kind the layer has. */
  marks: Readonly<Record<MarkKind, number>>
  hidden: readonly MarkKind[]
  onToggle: (kind: MarkKind) => void
}) {
  const { t } = useLocale()
  const [open, setOpen] = useState(() => window.innerHeight >= MARKS_FROM_PX)
  const Chevron = open ? ChevronDownIcon : ChevronUpIcon
  const kinds = MARK_KINDS.filter((kind) => marks[kind] > 0)
  const coast = marks.coast > 0 || marks.zones > 0
  const small =
    (scale.kind === "height" || scale.kind === "signed") && scale.small
  return (
    <div
      data-tsunami-legend={scale.kind}
      className="absolute bottom-2 left-2 w-72 rounded-[3px] border bg-popover/95 text-popover-foreground"
    >
      <div className="flex items-center gap-1.5 px-2 py-1 text-ui-sm">
        <span className="min-w-0 flex-1 truncate" title={title}>
          {title}
        </span>
        {highest === null ? null : (
          <span
            data-legend-highest
            className="shrink-0 font-mono text-micro text-muted-foreground"
          >
            {fill(t("tsunami.legend_highest"), { value: highest })}
          </span>
        )}
      </div>
      <div className="flex flex-col gap-1.5 pb-1.5">
        <ScaleBar scale={scale} theme={theme} />
        {small ? (
          <p className="px-2 text-micro text-muted-foreground">
            {t("tsunami.legend_small")}
          </p>
        ) : null}
      </div>
      {kinds.length === 0 ? null : (
        <div className="border-t">
          <button
            type="button"
            tabIndex={0}
            data-ui="control"
            data-legend-marks
            aria-expanded={open}
            className="flex w-full items-center gap-1.5 px-2 py-1 text-left text-micro text-muted-foreground hover:text-foreground"
            onClick={() => setOpen(!open)}
          >
            <span className="min-w-0 flex-1 truncate">
              {t(
                !coast
                  ? "tsunami.legend_marks"
                  : floods
                    ? "tsunami.legend_coast_read"
                    : "tsunami.legend_coast_green"
              )}
            </span>
            <Chevron aria-hidden="true" className="size-3 shrink-0" />
          </button>
          {open ? (
            <div className="flex flex-col gap-1 px-2 pb-1.5">
              {coast ? (
                <ul className="flex flex-wrap gap-x-2 gap-y-0.5 font-mono text-micro">
                  {COAST_CLASS_EDGES.map((_, cls) => (
                    <li key={cls} className="flex items-center gap-1">
                      <ClassDot cls={cls} theme={theme} />
                      {classLabel(cls)}
                    </li>
                  ))}
                </ul>
              ) : null}
              <div className="flex flex-wrap gap-x-3 gap-y-0.5 text-micro">
                {kinds.map((kind) => (
                  <label
                    key={kind}
                    className="flex cursor-pointer items-center gap-1"
                  >
                    <input
                      type="checkbox"
                      data-tsunami-mark={kind}
                      checked={!hidden.includes(kind)}
                      className="size-3 accent-(--accent)"
                      onChange={() => onToggle(kind)}
                    />
                    <MarkSwatch kind={kind} />
                    {fill(t(`tsunami.mark_${kind}`), {
                      n: String(marks[kind]),
                    })}
                  </label>
                ))}
              </div>
            </div>
          ) : null}
        </div>
      )}
    </div>
  )
}
