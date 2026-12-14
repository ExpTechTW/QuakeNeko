import { useEffect, useId, useState } from "react"
import { Popover } from "@base-ui/react/popover"
import { ChevronDownIcon, RotateCcwIcon } from "lucide-react"

import { Button, buttonVariants } from "@/components/ui/button.tsx"
import { Input } from "@/components/ui/input.tsx"
import type { Frame } from "@/engine/frame.ts"
import { fill } from "@/i18n/index.ts"
import {
  useActions,
  useLocale,
  useWaveFrame,
  useWorkspace,
} from "@/state/provider.tsx"
import { cn } from "cn"
import { POPUP, POSITIONER } from "./menu.ts"
import {
  resolveSpectroDb,
  SPECTRO_DB_MAX_LIMIT,
  SPECTRO_DB_MIN_LIMIT,
  spectroGradient,
  type SpectroDbRange,
  type SpectroPalette,
} from "./spectro.ts"

const SLIDER_MIN_DEFAULT = -160
const SLIDER_MAX_DEFAULT = 180

/** Computes the combined auto dB bounds across visible spectrogram rows in `frame`. */
function autoRangeOf(frame: Frame | null): { min: number; max: number } | null {
  if (!frame) {
    return null
  }
  let lo = Number.POSITIVE_INFINITY
  let hi = Number.NEGATIVE_INFINITY
  for (const row of frame.rows) {
    if (row.mode !== "spectrogram" || !row.grid) {
      continue
    }
    if (
      Number.isFinite(row.grid.dbMin) &&
      Number.isFinite(row.grid.dbMax) &&
      row.grid.dbMax > row.grid.dbMin
    ) {
      lo = Math.min(lo, row.grid.dbMin)
      hi = Math.max(hi, row.grid.dbMax)
    }
  }
  if (!Number.isFinite(lo) || !Number.isFinite(hi) || !(hi > lo)) {
    return null
  }
  return { min: Math.floor(lo), max: Math.ceil(hi) }
}

/**
 * Reusable dB color-scale editor shared by the wave toolbar popover and
 * Settings → Display. Switching to manual seeds from `autoRange` when present;
 * dragging either slider or editing either number switches to manual live.
 */
export function SpectroDbEditor({
  value,
  palette,
  autoRange,
  onChange,
}: {
  value: SpectroDbRange
  palette: SpectroPalette
  autoRange: { min: number; max: number } | null
  onChange: (next: SpectroDbRange) => void
}) {
  const { t } = useLocale()
  const baseId = useId()
  const minId = `${baseId}-min`
  const maxId = `${baseId}-max`
  const isManual = value.mode === "manual"
  const effectiveMin = isManual ? value.min : (autoRange?.min ?? value.min)
  const effectiveMax = isManual ? value.max : (autoRange?.max ?? value.max)
  const roundedMin = Math.round(effectiveMin)
  const roundedMax = Math.round(effectiveMax)
  const [minDraft, setMinDraft] = useState(String(roundedMin))
  const [maxDraft, setMaxDraft] = useState(String(roundedMax))

  useEffect(() => {
    setMinDraft(String(roundedMin))
  }, [roundedMin])

  useEffect(() => {
    setMaxDraft(String(roundedMax))
  }, [roundedMax])

  const sliderMin = Math.max(
    SPECTRO_DB_MIN_LIMIT,
    Math.min(SLIDER_MIN_DEFAULT, Math.floor(effectiveMin / 20) * 20)
  )
  const sliderMax = Math.min(
    SPECTRO_DB_MAX_LIMIT,
    Math.max(SLIDER_MAX_DEFAULT, Math.ceil(effectiveMax / 20) * 20)
  )

  function setManualBounds(nextMin: number, nextMax: number) {
    if (!Number.isFinite(nextMin) || !Number.isFinite(nextMax)) {
      return
    }
    const clampedMin = Math.max(
      SPECTRO_DB_MIN_LIMIT,
      Math.min(SPECTRO_DB_MAX_LIMIT - 1, Math.round(nextMin))
    )
    const clampedMax = Math.max(
      SPECTRO_DB_MIN_LIMIT + 1,
      Math.min(SPECTRO_DB_MAX_LIMIT, Math.round(nextMax))
    )
    if (!(clampedMax > clampedMin)) {
      return
    }
    onChange({ mode: "manual", min: clampedMin, max: clampedMax })
  }

  function switchMode(mode: "auto" | "manual") {
    if (mode === "auto") {
      onChange({ ...value, mode: "auto" })
      return
    }
    if (value.mode === "manual") {
      return
    }
    if (autoRange && autoRange.max > autoRange.min) {
      setManualBounds(autoRange.min, autoRange.max)
    } else {
      onChange({ ...value, mode: "manual" })
    }
  }

  return (
    <div className="flex flex-col gap-2" data-spectro-db-editor>
      <div className="flex items-center justify-between gap-2">
        <div
          role="group"
          aria-label={t("wave.spectro_db")}
          className="flex gap-1"
        >
          <Button
            data-ui="control"
            data-spectro-db-mode="auto"
            size="xs"
            variant={!isManual ? "secondary" : "ghost"}
            aria-pressed={!isManual}
            onClick={() => switchMode("auto")}
          >
            {t("wave.spectro_db_auto")}
          </Button>
          <Button
            data-ui="control"
            data-spectro-db-mode="manual"
            size="xs"
            variant={isManual ? "secondary" : "ghost"}
            aria-pressed={isManual}
            onClick={() => switchMode("manual")}
          >
            {t("wave.spectro_db_manual")}
          </Button>
        </div>
        {autoRange ? (
          <Button
            data-ui="control"
            data-spectro-db-capture
            size="xs"
            variant="ghost"
            className="text-[11px] text-muted-foreground"
            title={t("wave.spectro_db_capture_tip")}
            onClick={() => setManualBounds(autoRange.min, autoRange.max)}
          >
            {t("wave.spectro_db_capture")}
          </Button>
        ) : null}
      </div>

      <div className="flex flex-col gap-1">
        <span
          aria-hidden
          className="h-2.5 w-full rounded-[2px] border border-white/15"
          style={{ backgroundImage: spectroGradient(palette, "to right") }}
        />
        <div className="flex justify-between font-mono text-[10px] text-muted-foreground">
          <span>{Math.round(effectiveMin)} dB</span>
          <span>{Math.round(effectiveMax)} dB</span>
        </div>
      </div>

      <div className="grid grid-cols-[auto_1fr_4.5rem] items-center gap-x-2 gap-y-1.5">
        <label
          htmlFor={minId}
          className="text-[11px] text-muted-foreground"
        >
          {t("wave.spectro_db_min")}
        </label>
        <input
          type="range"
          aria-label={t("wave.spectro_db_min")}
          data-spectro-db-slider="min"
          min={sliderMin}
          max={sliderMax - 1}
          step={1}
          value={Math.min(sliderMax - 1, Math.max(sliderMin, effectiveMin))}
          onChange={(e) => {
            const next = Number(e.target.value)
            const top = Math.max(effectiveMax, next + 1)
            setManualBounds(next, top)
          }}
          className="h-1.5 w-full cursor-pointer accent-accent"
        />
        <Input
          id={minId}
          type="number"
          data-spectro-db-input="min"
          min={SPECTRO_DB_MIN_LIMIT}
          max={SPECTRO_DB_MAX_LIMIT - 1}
          step={1}
          value={minDraft}
          onChange={(e) => {
            const raw = e.target.value
            setMinDraft(raw)
            if (raw.trim() === "" || raw.trim() === "-") {
              return
            }
            const next = Number(raw)
            if (!Number.isFinite(next)) {
              return
            }
            const top = next >= effectiveMax ? next + 1 : effectiveMax
            setManualBounds(next, top)
          }}
          onBlur={() => setMinDraft(String(roundedMin))}
          className="h-6 px-1.5 text-right font-mono text-[11px]"
        />

        <label
          htmlFor={maxId}
          className="text-[11px] text-muted-foreground"
        >
          {t("wave.spectro_db_max")}
        </label>
        <input
          type="range"
          aria-label={t("wave.spectro_db_max")}
          data-spectro-db-slider="max"
          min={sliderMin + 1}
          max={sliderMax}
          step={1}
          value={Math.max(sliderMin + 1, Math.min(sliderMax, effectiveMax))}
          onChange={(e) => {
            const next = Number(e.target.value)
            const bottom = Math.min(effectiveMin, next - 1)
            setManualBounds(bottom, next)
          }}
          className="h-1.5 w-full cursor-pointer accent-accent"
        />
        <Input
          id={maxId}
          type="number"
          data-spectro-db-input="max"
          min={SPECTRO_DB_MIN_LIMIT + 1}
          max={SPECTRO_DB_MAX_LIMIT}
          step={1}
          value={maxDraft}
          onChange={(e) => {
            const raw = e.target.value
            setMaxDraft(raw)
            if (raw.trim() === "" || raw.trim() === "-") {
              return
            }
            const next = Number(raw)
            if (!Number.isFinite(next)) {
              return
            }
            const bottom = next <= effectiveMin ? next - 1 : effectiveMin
            setManualBounds(bottom, next)
          }}
          onBlur={() => setMaxDraft(String(roundedMax))}
          className="h-6 px-1.5 text-right font-mono text-[11px]"
        />
      </div>
    </div>
  )
}

/** Mounted only while the popover is open so live frame ticks never re-render WaveToolbar. */
function SpectroDbPopoverBody() {
  const { t } = useLocale()
  const actions = useActions()
  const spectroDb = useWorkspace((state) => state.prefs.spectroDb)
  const channelSpectroDb = useWorkspace((state) => state.prefs.channelSpectroDb)
  const spectroPalette = useWorkspace((state) => state.prefs.spectroPalette)
  const { frame } = useWaveFrame()
  const autoRange = autoRangeOf(frame)
  const customCount = Object.keys(channelSpectroDb).length

  return (
    <div className="flex flex-col gap-2">
      <SpectroDbEditor
        value={spectroDb}
        palette={spectroPalette}
        autoRange={autoRange}
        onChange={(next) => actions.setPrefs({ spectroDb: next })}
      />
      {customCount > 0 ? (
        <div className="flex items-center justify-between gap-2 border-t pt-2 text-[11px] text-muted-foreground">
          <span>
            {fill(t("wave.spectro_db_custom_count"), {
              n: String(customCount),
            })}
          </span>
          <Button
            data-ui="control"
            data-spectro-db-reset-all
            size="xs"
            variant="ghost"
            className="h-5 gap-1 px-1.5 text-[10px]"
            onClick={() => actions.clearChannelSpectroDb()}
          >
            <RotateCcwIcon className="size-2.5" />
            <span>{t("wave.spectro_db_reset_channels")}</span>
          </Button>
        </div>
      ) : null}
    </div>
  )
}

/**
 * Compact vertical spectrogram legend rendered inside the left channel gutter
 * (so it never covers the newest data on the right). Clicking opens a
 * per-channel dB range editor persisted per NSLC.
 */
export function ChannelSpectroLegend({
  nslc,
  label,
  autoMin,
  autoMax,
  palette,
  globalRange,
  customRange,
}: {
  nslc: string
  label: string
  autoMin: number
  autoMax: number
  palette: SpectroPalette
  globalRange: SpectroDbRange
  customRange?: SpectroDbRange
}) {
  const { t } = useLocale()
  const actions = useActions()
  const [open, setOpen] = useState(false)
  const effective = customRange ?? globalRange
  const { dbMin, dbMax } = resolveSpectroDb(autoMin, autoMax, effective)
  const isCustom = customRange !== undefined
  const rowAutoRange =
    Number.isFinite(autoMin) && Number.isFinite(autoMax) && autoMax > autoMin
      ? { min: Math.floor(autoMin), max: Math.ceil(autoMax) }
      : null

  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
      <Popover.Trigger
        data-ui="control"
        data-spectro-scale
        data-channel-spectro-db={nslc}
        data-custom={isCustom ? "true" : "false"}
        aria-label={fill(t("wave.spectro_db_channel_tip"), { channel: label })}
        title={fill(t("wave.spectro_db_channel_tip"), { channel: label })}
        onClick={(ev) => ev.stopPropagation()}
        onDoubleClick={(ev) => ev.stopPropagation()}
        className={cn(
          "my-[3px] flex h-[calc(100%-6px)] shrink-0 items-stretch gap-1 rounded-[2px] px-0.5 py-0.5 transition-colors outline-none hover:bg-panel/80 focus-visible:ring-1 focus-visible:ring-accent",
          isCustom ? "bg-accent/10" : null
        )}
      >
        <span
          className={cn(
            "flex flex-col justify-between text-right font-mono text-[9px] leading-none tabular-nums",
            isCustom ? "text-accent" : "text-muted-foreground"
          )}
        >
          <span>{Math.round(dbMax)}</span>
          <span>{Math.round(dbMin)}</span>
        </span>
        <span
          aria-hidden
          className="w-1.5 rounded-[1px] border border-white/20"
          style={{
            backgroundImage: spectroGradient(palette, "to bottom"),
          }}
        />
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Positioner
          side="right"
          align="center"
          sideOffset={6}
          className={POSITIONER}
        >
          <Popover.Popup
            className={cn(POPUP, "w-72 p-2.5")}
            data-channel-spectro-db-menu={nslc}
            onClick={(ev) => ev.stopPropagation()}
          >
            <div className="mb-2 flex items-center justify-between gap-2 border-b pb-1.5">
              <div className="flex min-w-0 items-center gap-1.5">
                <span className="truncate font-mono text-[11px] font-medium text-foreground">
                  {label}
                </span>
                <span
                  className={cn(
                    "shrink-0 rounded-[2px] border px-1 py-px text-[9px]",
                    isCustom
                      ? "border-accent/40 bg-accent/10 text-accent"
                      : "border-border text-muted-foreground"
                  )}
                >
                  {t(
                    isCustom
                      ? "wave.spectro_db_channel_custom"
                      : "wave.spectro_db_channel_global"
                  )}
                </span>
              </div>
              {isCustom ? (
                <Button
                  data-ui="control"
                  data-channel-spectro-db-reset
                  size="xs"
                  variant="ghost"
                  className="h-5 shrink-0 gap-1 px-1.5 text-[10px]"
                  onClick={() => actions.setChannelSpectroDb(nslc, null)}
                >
                  <RotateCcwIcon className="size-2.5" />
                  <span>{t("wave.spectro_db_follow_global")}</span>
                </Button>
              ) : null}
            </div>
            {open ? (
              <SpectroDbEditor
                value={effective}
                palette={palette}
                autoRange={rowAutoRange}
                onChange={(next) => actions.setChannelSpectroDb(nslc, next)}
              />
            ) : null}
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  )
}

/**
 * Toolbar popover for adjusting the spectrogram dB display scale. Only shown
 * when at least one row is displaying a spectrogram.
 */
export function SpectroDbControl() {
  const { t } = useLocale()
  const spectroDb = useWorkspace((state) => state.prefs.spectroDb)
  const [open, setOpen] = useState(false)
  const isManual = spectroDb.mode === "manual"
  const label = isManual
    ? fill(t("wave.spectro_db_range"), {
        min: String(Math.round(spectroDb.min)),
        max: String(Math.round(spectroDb.max)),
      })
    : t("wave.spectro_db_button_auto")

  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
      <Popover.Trigger
        data-ui="control"
        data-spectro-db-trigger
        title={t("wave.spectro_db_tip")}
        className={cn(
          buttonVariants({ variant: "ghost", size: "xs" }),
          "shrink-0 font-mono",
          isManual
            ? "border border-accent/35 bg-accent/10 text-accent hover:bg-accent/15"
            : null
        )}
      >
        <span>{label}</span>
        <ChevronDownIcon className="text-dim" />
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Positioner align="start" sideOffset={2} className={POSITIONER}>
          <Popover.Popup
            className={cn(POPUP, "w-72 p-2.5")}
            data-spectro-db-menu
          >
            {open ? <SpectroDbPopoverBody /> : null}
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  )
}
