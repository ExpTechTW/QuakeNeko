import type { TsunamiOutcome } from "@/engine/tsunami.ts"
import { useTimeZone } from "@/components/timezone-provider.tsx"
import { localStamp } from "@/event/format.ts"
import { fill } from "@/i18n/index.ts"
import { formatTick } from "@/lib/chartAxis.ts"
import { formatSignificant } from "@/lib/significant.ts"
import type { ThemeName } from "@/lib/tokens.ts"
import { coastClass, zoneClass } from "@/lib/tsunamiScale.ts"
import { useLocale } from "@/state/provider.tsx"
import { finestValue } from "./geo.ts"
import { ClassDot } from "./Legend.tsx"
import type { MarkHit } from "./mapLayers.ts"
import type { FieldScene } from "./mapRasters.ts"
import type { Layer } from "./tabs.ts"
import { afterText, countText, latText, lonText, placeName } from "./text.ts"
import type { MapPointer } from "./TsunamiMap.tsx"

/** Metres, or metres per second, as a height reads: `1.23`, `0.045`, `−0.3`. */
export function heightText(value: number): string {
  return formatSignificant(value, Math.abs(value) < 0.1 ? 2 : 3).replace(
    "-",
    "\u2212"
  )
}

export function layerValue(layer: Layer, value: number): string {
  switch (layer) {
    case "arrival_s":
      return `T+${afterText(value)}`
    case "max_speed":
      return `${heightText(value)} m/s`
    case "depth":
      return `${formatTick(value, 0)} m`
    default:
      return `${heightText(value)} m`
  }
}

/** The place under the pointer, the field's value there and the depth. */
export function PointerReadout({
  pointer,
  scene,
  layer,
}: {
  pointer: MapPointer | null
  scene: FieldScene | null
  layer: Layer
}) {
  const { t } = useLocale()
  if (pointer === null) {
    return null
  }
  const { lat, lon } = pointer
  const value = scene === null ? null : finestValue(scene.pictures, lon, lat)
  const depth =
    scene?.depths && layer !== "depth"
      ? finestValue(scene.depths, lon, lat)
      : null
  return (
    <div
      data-tsunami-readout
      className="pointer-events-none absolute right-2 bottom-8 flex gap-2 rounded-[3px] border bg-popover/95 px-1.5 py-0.5 font-mono text-micro"
    >
      <span className="text-muted-foreground">
        {latText(lat)} {lonText(lon)}
      </span>
      {scene !== null ? (
        <span>{value === null ? "\u2014" : layerValue(layer, value)}</span>
      ) : null}
      {depth !== null && depth > 0 ? (
        <span className="text-muted-foreground">
          {fill(t("tsunami.readout_depth"), { depth: countText(depth) })}
        </span>
      ) : null}
    </div>
  )
}

interface TipLine {
  label: string
  value: string
}

function tipOf(
  hit: MarkHit,
  outcome: TsunamiOutcome,
  t: (key: string) => string,
  locale: string,
  clock: (seconds: number) => string | null
): { title: string; cls: number; lines: TipLine[] } | null {
  const arrival = (seconds: number | null): TipLine => {
    const at = seconds === null ? null : clock(seconds)
    return {
      label: t("tsunami.col_arrival"),
      value:
        seconds === null
          ? t("tsunami.not_arrived")
          : `T+${afterText(seconds)}${at === null ? "" : ` · ${at}`}`,
    }
  }
  const metres = (key: string, value: number): TipLine => ({
    label: t(key),
    value: `${heightText(value)} m`,
  })
  if (hit.kind === "gauge") {
    const gauge = outcome.gauges[hit.index]
    return gauge === undefined
      ? null
      : {
          title: placeName(gauge, locale) || t("tsunami.gauge_unnamed"),
          cls: coastClass(gauge.max_m),
          lines: [
            metres("tsunami.col_max", gauge.max_m),
            arrival(gauge.arrival_s),
          ],
        }
  }
  if (hit.kind === "zone") {
    const zone = outcome.zones[hit.index]
    return zone === undefined
      ? null
      : {
          title: placeName(zone, locale),
          cls: zoneClass(zone).cls,
          lines: [
            metres("tsunami.col_height", zone.height_m),
            metres("tsunami.col_max", zone.max_m),
            arrival(zone.arrival_s),
          ],
        }
  }
  const point = outcome.coast[hit.index]
  return point === undefined
    ? null
    : {
        title: `${latText(point.lat)} ${lonText(point.lon)}`,
        cls: coastClass(point.height_m),
        lines: [
          metres("tsunami.coast_height", point.height_m),
          arrival(point.arrival_s),
        ],
      }
}

/** What the mark under the pointer is. */
export function MarkTip({
  pointer,
  outcome,
  theme,
}: {
  pointer: MapPointer | null
  outcome: TsunamiOutcome | null
  theme: ThemeName
}) {
  const { t, locale } = useLocale()
  const { offsetSeconds } = useTimeZone()
  if (pointer?.hit == null || outcome === null) {
    return null
  }
  const { time } = outcome.setup
  const tip = tipOf(pointer.hit, outcome, t, locale, (seconds) =>
    time === null
      ? null
      : localStamp(time + seconds, offsetSeconds).slice(5, 16)
  )
  if (tip === null) {
    return null
  }
  const left = pointer.x > pointer.width / 2
  return (
    <div
      role="tooltip"
      data-tsunami-tip={pointer.hit.kind}
      className="pointer-events-none absolute z-10 rounded-[3px] border bg-popover px-2 py-1 text-ui-sm whitespace-nowrap text-popover-foreground shadow-[0_8px_24px_rgb(0_0_0/0.35)]"
      style={{
        top: pointer.y,
        left: pointer.x,
        transform: `translate(${left ? "calc(-100% - 12px)" : "12px"}, -50%)`,
      }}
    >
      <div className="flex items-center gap-1.5 font-medium">
        <ClassDot cls={tip.cls} theme={theme} />
        {tip.title}
      </div>
      <dl className="grid grid-cols-[auto_auto] gap-x-3 text-micro">
        {tip.lines.map(({ label, value }) => (
          <div key={label} className="contents">
            <dt className="text-muted-foreground">{label}</dt>
            <dd className="text-right font-mono">{value}</dd>
          </div>
        ))}
      </dl>
    </div>
  )
}
