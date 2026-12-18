import type { IntensityScaleId } from "@/engine/client.ts"
import { fill } from "@/i18n/index.ts"
import { BELOW_SCALE_STYLE } from "@/lib/intensityScale.ts"
import { useLocale } from "@/state/provider.tsx"
import { legendSteps, SCALE_LABEL_KEYS } from "./intensity.ts"

/**
 * The 震度 mode's legend, after TREM-Lite's IntensityLegend: the selected
 * scale's felt steps as one vertical colour scale, the highest on top, then
 * the grey dot of a station that measured something below the first step.
 * A station that measured nothing has no mark, so it has no entry.
 */
export function IntensityLegend({ scale }: { scale: IntensityScaleId }) {
  const { t } = useLocale()
  const steps = legendSteps(scale)
  const first = steps[0]?.label ?? ""
  return (
    <div data-intensity-legend={scale} className="flex flex-col gap-1.5">
      <span className="text-micro text-muted-foreground">
        {t(SCALE_LABEL_KEYS[scale])}
      </span>
      <ul className="flex flex-col-reverse">
        {steps.map((step) => (
          <li
            key={step.label}
            data-intensity-legend-step={step.label}
            className="flex items-center gap-1.5 leading-none"
          >
            <span
              className="inline-block h-3.5 w-3 border-x border-foreground/30"
              style={{ backgroundColor: step.style.bg }}
            />
            <span className="font-mono text-micro tabular-nums">
              {step.label}
            </span>
          </li>
        ))}
      </ul>
      <span
        data-intensity-legend-below
        className="flex items-center gap-1.5 text-micro"
      >
        <span
          className="ml-0.5 inline-block size-2 rounded-full"
          style={{ backgroundColor: BELOW_SCALE_STYLE.bg }}
        />
        {fill(t("map.legend_below_scale"), { step: first })}
      </span>
    </div>
  )
}
