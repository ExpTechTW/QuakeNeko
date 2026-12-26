import { useDensity } from "@/components/theme-provider.tsx"
import { Segmented, SegmentedItem } from "@/components/ui/segmented.tsx"
import { DENSITIES, type Density } from "@/lib/density.ts"
import { useSection } from "@/state/config.ts"
import { usePrefsActions } from "@/state/prefs.ts"
import { useActions, useLocale, useWorkspaceStore } from "@/state/provider.tsx"
import { STARTUP_SPAN_PRESETS } from "@/state/workspace.ts"
import { formatSpan } from "@/wave/span.ts"
import { LiveSpectroDbEditor } from "@/wave/SpectroDbControl.tsx"
import {
  SPECTRO_PALETTES,
  spectroGradient,
  type SpectroPalette,
} from "@/wave/spectro.ts"
import { cn } from "cn"
import { Label } from "./ModalShell.tsx"

/** Each density's label, listed literally so the keys stay findable. */
const DENSITY_LABELS: Record<Density, string> = {
  compact: "settings.density_compact",
  standard: "settings.density_standard",
  spacious: "settings.density_spacious",
}

/**
 * Settings → Display: the engine's `display` (docs/STATE.md,
 * "Settings sections").
 */
export function DisplaySettingsSection() {
  const { t } = useLocale()
  const density = useDensity()
  const { spectro_palette: spectroPalette, startup_span_s: startupSpanS } =
    useSection("display")
  const prefs = usePrefsActions()
  const actions = useActions()
  const store = useWorkspaceStore()
  const startupPreset = STARTUP_SPAN_PRESETS.find(
    (secs) => Math.abs(startupSpanS - secs) < 1
  )
  return (
    <>
      <Label>{t("settings.density")}</Label>
      <p className="mt-0.5 text-ui-sm text-muted-foreground">
        {t("settings.density_tip")}
      </p>
      <Segmented<Density>
        aria-label={t("settings.density")}
        data-density-setting={density}
        value={density}
        className="mt-1.5 flex flex-wrap gap-1"
      >
        {DENSITIES.map((option) => (
          <SegmentedItem
            key={option}
            value={option}
            data-ui="control"
            data-density-opt={option}
            onClick={() => void prefs.setDisplay({ density: option })}
          >
            {t(DENSITY_LABELS[option])}
          </SegmentedItem>
        ))}
      </Segmented>
      <div className="mt-4 border-t pt-3">
        <Label>{t("settings.startup_span")}</Label>
        <p className="mt-0.5 text-ui-sm text-muted-foreground">
          {t("settings.startup_span_tip")}
        </p>
        <Segmented
          aria-label={t("settings.startup_span")}
          data-startup-span={startupSpanS}
          value={startupPreset === undefined ? null : String(startupPreset)}
          className="mt-1.5 flex flex-wrap gap-1"
        >
          {STARTUP_SPAN_PRESETS.map((secs) => (
            <SegmentedItem
              key={secs}
              value={String(secs)}
              data-ui="control"
              data-startup-span-opt={secs}
              onClick={() => {
                void prefs.setDisplay({ startup_span_s: secs })
                if (store.getState().window.kind === "live") {
                  actions.setWindow({ kind: "live", span_s: secs })
                }
              }}
            >
              {formatSpan(secs, t)}
            </SegmentedItem>
          ))}
        </Segmented>
      </div>
      <div className="mt-4 border-t pt-3">
        <Label>{t("settings.spectro_palette")}</Label>
        <p className="mt-0.5 text-ui-sm text-muted-foreground">
          {t("settings.spectro_palette_tip")}
        </p>
        <Segmented<SpectroPalette>
          aria-label={t("settings.spectro_palette")}
          data-spectro-palettes
          value={spectroPalette}
          className="mt-2 grid grid-cols-2 gap-1.5"
        >
          {SPECTRO_PALETTES.map((palette: SpectroPalette) => {
            const selected = spectroPalette === palette
            return (
              <SegmentedItem
                key={palette}
                value={palette}
                plain
                data-ui="control"
                data-spectro-palette={palette}
                onClick={() =>
                  void prefs.setDisplay({ spectro_palette: palette })
                }
                className={(pressed) =>
                  cn(
                    "flex flex-col gap-1.5 rounded-[3px] border p-2 text-left transition-colors",
                    pressed
                      ? "border-accent bg-secondary/70 text-foreground"
                      : "border-border bg-background/40 text-muted-foreground hover:bg-raised hover:text-foreground"
                  )
                }
              >
                <span className="flex items-center justify-between text-ui-sm font-medium">
                  <span>{t(`settings.palette_${palette}`)}</span>
                  {selected ? (
                    <span className="text-micro text-accent">✓</span>
                  ) : null}
                </span>
                <span
                  aria-hidden
                  className="h-2.5 w-full rounded-[2px] border border-foreground/15"
                  style={{
                    backgroundImage: spectroGradient(palette, "to right"),
                  }}
                />
              </SegmentedItem>
            )
          })}
        </Segmented>
      </div>
      <div className="mt-4 border-t pt-3">
        <Label>{t("wave.spectro_db")}</Label>
        <p className="mt-0.5 text-ui-sm text-muted-foreground">
          {t("wave.spectro_db_tip")}
        </p>
        <div className="mt-2">
          <LiveSpectroDbEditor />
        </div>
      </div>
    </>
  )
}
