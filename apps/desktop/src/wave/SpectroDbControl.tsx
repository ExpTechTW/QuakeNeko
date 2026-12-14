import { useEffect, useId, useMemo, useState } from "react"
import { Popover } from "@base-ui/react/popover"
import { ChevronDownIcon, RotateCcwIcon, SlidersHorizontalIcon } from "lucide-react"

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
import { rowLabel } from "./interact.ts"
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

interface DbBounds {
  min: number
  max: number
}

function finiteBounds(lo: number, hi: number): DbBounds | null {
  if (!Number.isFinite(lo) || !Number.isFinite(hi) || !(hi > lo)) {
    return null
  }
  return { min: Math.floor(lo), max: Math.ceil(hi) }
}

/** Computes the combined auto dB bounds across visible spectrogram rows in `frame`. */
function autoRangeOf(frame: Frame | null): DbBounds | null {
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
  return finiteBounds(lo, hi)
}

/** Map of `nslc -> live auto dB bounds` for every spectrogram row in `frame`. */
function autoRangesByRow(frame: Frame | null): Map<string, DbBounds> {
  const out = new Map<string, DbBounds>()
  if (!frame) {
    return out
  }
  for (const row of frame.rows) {
    if (row.mode !== "spectrogram" || !row.grid) {
      continue
    }
    const bounds = finiteBounds(row.grid.dbMin, row.grid.dbMax)
    if (bounds) {
      out.set(row.label, bounds)
    }
  }
  return out
}

function clampManualBounds(
  nextMin: number,
  nextMax: number
): DbBounds | null {
  if (!Number.isFinite(nextMin) || !Number.isFinite(nextMax)) {
    return null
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
    return null
  }
  return { min: clampedMin, max: clampedMax }
}

/**
 * Shared color-bar preview + min/max sliders + numeric inputs.
 * Any slider drag or valid number edit calls `onBoundsChange(min, max)`.
 */
function SpectroDbSliders({
  palette,
  effectiveMin,
  effectiveMax,
  onBoundsChange,
}: {
  palette: SpectroPalette
  effectiveMin: number
  effectiveMax: number
  onBoundsChange: (min: number, max: number) => void
}) {
  const { t } = useLocale()
  const baseId = useId()
  const minId = `${baseId}-min`
  const maxId = `${baseId}-max`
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

  function emit(nextMin: number, nextMax: number) {
    const clamped = clampManualBounds(nextMin, nextMax)
    if (clamped) {
      onBoundsChange(clamped.min, clamped.max)
    }
  }

  return (
    <div className="flex flex-col gap-2">
      <div className="flex flex-col gap-1">
        <span
          aria-hidden
          className="h-2.5 w-full rounded-[2px] border border-white/15"
          style={{ backgroundImage: spectroGradient(palette, "to right") }}
        />
        <div className="flex justify-between font-mono text-[10px] text-muted-foreground tabular-nums">
          <span>{roundedMin} dB</span>
          <span>{roundedMax} dB</span>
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
            emit(next, Math.max(effectiveMax, next + 1))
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
            emit(next, next >= effectiveMax ? next + 1 : effectiveMax)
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
            emit(Math.min(effectiveMin, next - 1), next)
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
            emit(next <= effectiveMin ? next - 1 : effectiveMin, next)
          }}
          onBlur={() => setMaxDraft(String(roundedMax))}
          className="h-6 px-1.5 text-right font-mono text-[11px]"
        />
      </div>
    </div>
  )
}

/**
 * Per-channel dB override editor.
 * Supports three explicit states for a single channel:
 * - Follow global (no override; tracks global Auto / Manual)
 * - Solo Manual (overrides global with custom fixed min..max dB)
 * - Solo Auto (overrides global Manual with this channel's live auto range)
 * Dragging a slider or typing a bound immediately activates Solo Manual.
 */
function ChannelSpectroDbEditor({
  nslc,
  palette,
  globalRange,
  customRange,
  autoRange,
}: {
  nslc: string
  palette: SpectroPalette
  globalRange: SpectroDbRange
  customRange: SpectroDbRange | undefined
  autoRange: DbBounds | null
}) {
  const { t } = useLocale()
  const actions = useActions()
  const isSolo = customRange !== undefined
  const soloMode: "global" | "manual" | "auto" = !isSolo
    ? "global"
    : customRange.mode === "manual"
      ? "manual"
      : "auto"

  const effectiveRange = customRange ?? globalRange
  const effectiveMin =
    effectiveRange.mode === "manual"
      ? effectiveRange.min
      : (autoRange?.min ?? effectiveRange.min)
  const effectiveMax =
    effectiveRange.mode === "manual"
      ? effectiveRange.max
      : (autoRange?.max ?? effectiveRange.max)

  function setSoloManual(min: number, max: number) {
    const clamped = clampManualBounds(min, max)
    if (!clamped) {
      return
    }
    actions.setChannelSpectroDb(nslc, {
      mode: "manual",
      min: clamped.min,
      max: clamped.max,
    })
  }

  function switchSoloMode(mode: "global" | "manual" | "auto") {
    if (mode === "global") {
      actions.setChannelSpectroDb(nslc, null)
      return
    }
    if (mode === "auto") {
      actions.setChannelSpectroDb(nslc, {
        mode: "auto",
        min: Math.round(effectiveMin),
        max: Math.round(effectiveMax),
      })
      return
    }
    // Switching to Solo Manual: seed from this channel's real auto range when
    // available so the visual doesn't jump unexpectedly.
    if (autoRange) {
      setSoloManual(autoRange.min, autoRange.max)
    } else {
      setSoloManual(effectiveMin, effectiveMax)
    }
  }

  return (
    <div className="flex flex-col gap-2" data-channel-spectro-db-editor={nslc}>
      <div className="flex items-center justify-between gap-1.5">
        <div
          role="group"
          aria-label={t("wave.spectro_db_solo")}
          className="inline-flex rounded-[3px] border border-border/80 bg-panel p-0.5"
        >
          <button
            type="button"
            data-ui="control"
            data-channel-db-mode="global"
            aria-pressed={soloMode === "global"}
            onClick={() => switchSoloMode("global")}
            className={cn(
              "rounded-[2px] px-2 py-0.5 text-[11px] transition-colors",
              soloMode === "global"
                ? "bg-raised font-medium text-foreground shadow-xs"
                : "text-muted-foreground hover:text-foreground"
            )}
          >
            {t("wave.spectro_db_follow_global")}
          </button>
          <button
            type="button"
            data-ui="control"
            data-channel-db-mode="manual"
            aria-pressed={soloMode === "manual"}
            onClick={() => switchSoloMode("manual")}
            className={cn(
              "rounded-[2px] px-2 py-0.5 text-[11px] transition-colors",
              soloMode === "manual"
                ? "bg-accent/20 font-medium text-accent shadow-xs"
                : "text-muted-foreground hover:text-foreground"
            )}
          >
            {t("wave.spectro_db_solo_manual")}
          </button>
          <button
            type="button"
            data-ui="control"
            data-channel-db-mode="auto"
            aria-pressed={soloMode === "auto"}
            onClick={() => switchSoloMode("auto")}
            className={cn(
              "rounded-[2px] px-2 py-0.5 text-[11px] transition-colors",
              soloMode === "auto"
                ? "bg-accent/20 font-medium text-accent shadow-xs"
                : "text-muted-foreground hover:text-foreground"
            )}
          >
            {t("wave.spectro_db_solo_auto")}
          </button>
        </div>

        {autoRange ? (
          <Button
            data-ui="control"
            data-spectro-db-capture
            size="xs"
            variant="ghost"
            className="h-6 px-1.5 text-[10px] text-muted-foreground"
            title={t("wave.spectro_db_capture_tip")}
            onClick={() => setSoloManual(autoRange.min, autoRange.max)}
          >
            {t("wave.spectro_db_capture")}
          </Button>
        ) : null}
      </div>

      <SpectroDbSliders
        palette={palette}
        effectiveMin={effectiveMin}
        effectiveMax={effectiveMax}
        onBoundsChange={setSoloManual}
      />
    </div>
  )
}

/**
 * Unified dB configuration panel shared by the WaveToolbar popover and
 * Settings → Display:
 * - Global Auto / Manual (mutually exclusive)
 * - Per-channel Solo overrides (independent layer that overrides Global)
 */
function SpectroDbManager() {
  const { t } = useLocale()
  const actions = useActions()
  const rows = useWorkspace((state) => state.rows)
  const spectroDb = useWorkspace((state) => state.prefs.spectroDb)
  const channelSpectroDb = useWorkspace((state) => state.prefs.channelSpectroDb)
  const spectroPalette = useWorkspace((state) => state.prefs.spectroPalette)
  const { frame } = useWaveFrame()

  const [view, setView] = useState<"global" | "solo">("global")
  const [selectedNslc, setSelectedNslc] = useState<string | null>(null)

  const globalAutoRange = useMemo(() => autoRangeOf(frame), [frame])
  const rowAutoMap = useMemo(() => autoRangesByRow(frame), [frame])

  // Active spectrogram rows + any saved per-channel overrides not currently visible.
  const channelItems = useMemo(() => {
    const seen = new Set<string>()
    const list: { nslc: string; visible: boolean }[] = []
    for (const row of rows) {
      if (row.kind === "spectrogram" && !seen.has(row.nslc)) {
        seen.add(row.nslc)
        list.push({ nslc: row.nslc, visible: true })
      }
    }
    for (const nslc of Object.keys(channelSpectroDb)) {
      if (!seen.has(nslc)) {
        seen.add(nslc)
        list.push({ nslc, visible: false })
      }
    }
    return list
  }, [rows, channelSpectroDb])

  const soloCount = Object.keys(channelSpectroDb).length
  const activeNslc =
    selectedNslc && channelItems.some((item) => item.nslc === selectedNslc)
      ? selectedNslc
      : (channelItems.find((item) => channelSpectroDb[item.nslc] !== undefined)
          ?.nslc ??
        channelItems[0]?.nslc ??
        null)

  const isGlobalManual = spectroDb.mode === "manual"
  const globalEffectiveMin = isGlobalManual
    ? spectroDb.min
    : (globalAutoRange?.min ?? spectroDb.min)
  const globalEffectiveMax = isGlobalManual
    ? spectroDb.max
    : (globalAutoRange?.max ?? spectroDb.max)

  function setGlobalManual(min: number, max: number) {
    const clamped = clampManualBounds(min, max)
    if (!clamped) {
      return
    }
    actions.setPrefs({
      spectroDb: { mode: "manual", min: clamped.min, max: clamped.max },
    })
  }

  function selectGlobalMode(mode: "auto" | "manual") {
    setView("global")
    if (mode === "auto") {
      actions.setPrefs({ spectroDb: { ...spectroDb, mode: "auto" } })
      return
    }
    if (spectroDb.mode === "manual") {
      return
    }
    if (globalAutoRange) {
      setGlobalManual(globalAutoRange.min, globalAutoRange.max)
    } else {
      actions.setPrefs({ spectroDb: { ...spectroDb, mode: "manual" } })
    }
  }

  return (
    <div className="flex flex-col gap-2.5" data-spectro-db-editor>
      {/* Top 3-way control: Global (Auto / Manual mutually exclusive) | Solo (per-channel override) */}
      <div className="flex items-center justify-between gap-1.5">
        <div
          role="group"
          aria-label={t("wave.spectro_db")}
          className="inline-flex rounded-[3px] border border-border/80 bg-panel p-0.5"
        >
          <button
            type="button"
            data-ui="control"
            data-spectro-db-mode="auto"
            aria-pressed={view === "global" && !isGlobalManual}
            onClick={() => selectGlobalMode("auto")}
            className={cn(
              "inline-flex items-center gap-1 rounded-[2px] px-2.5 py-0.5 text-[11px] transition-colors",
              view === "global" && !isGlobalManual
                ? "bg-raised font-medium text-foreground shadow-xs"
                : !isGlobalManual
                  ? "text-foreground/80 hover:text-foreground"
                  : "text-muted-foreground hover:text-foreground"
            )}
          >
            {view === "solo" && !isGlobalManual ? (
              <span className="size-1.5 rounded-full bg-live" />
            ) : null}
            {t("wave.spectro_db_auto")}
          </button>
          <button
            type="button"
            data-ui="control"
            data-spectro-db-mode="manual"
            aria-pressed={view === "global" && isGlobalManual}
            onClick={() => selectGlobalMode("manual")}
            className={cn(
              "inline-flex items-center gap-1 rounded-[2px] px-2.5 py-0.5 text-[11px] transition-colors",
              view === "global" && isGlobalManual
                ? "bg-raised font-medium text-foreground shadow-xs"
                : isGlobalManual
                  ? "text-foreground/80 hover:text-foreground"
                  : "text-muted-foreground hover:text-foreground"
            )}
          >
            {view === "solo" && isGlobalManual ? (
              <span className="size-1.5 rounded-full bg-live" />
            ) : null}
            {t("wave.spectro_db_manual")}
          </button>
        </div>

        <button
          type="button"
          data-ui="control"
          data-spectro-db-tab="solo"
          aria-pressed={view === "solo"}
          onClick={() => setView("solo")}
          className={cn(
            "inline-flex items-center gap-1 rounded-[3px] border px-2 py-0.5 text-[11px] transition-colors",
            view === "solo"
              ? "border-accent/50 bg-accent/15 font-medium text-accent"
              : soloCount > 0
                ? "border-accent/35 bg-accent/10 text-accent hover:bg-accent/15"
                : "border-border/80 bg-panel text-muted-foreground hover:text-foreground"
          )}
        >
          <SlidersHorizontalIcon className="size-3" />
          <span>{t("wave.spectro_db_solo")}</span>
          {soloCount > 0 ? (
            <span className="rounded-[2px] bg-accent/25 px-1 font-mono text-[10px] leading-tight text-accent tabular-nums">
              {soloCount}
            </span>
          ) : null}
        </button>
      </div>

      {view === "global" ? (
        <>
          <div className="flex items-center justify-between gap-2">
            <p className="text-[10px] leading-snug text-muted-foreground">
              {t("wave.spectro_db_global_hint")}
            </p>
            {globalAutoRange ? (
              <Button
                data-ui="control"
                data-spectro-db-capture
                size="xs"
                variant="ghost"
                className="h-5 shrink-0 px-1.5 text-[10px] text-muted-foreground"
                title={t("wave.spectro_db_capture_tip")}
                onClick={() =>
                  setGlobalManual(globalAutoRange.min, globalAutoRange.max)
                }
              >
                {t("wave.spectro_db_capture")}
              </Button>
            ) : null}
          </div>

          <SpectroDbSliders
            palette={spectroPalette}
            effectiveMin={globalEffectiveMin}
            effectiveMax={globalEffectiveMax}
            onBoundsChange={setGlobalManual}
          />

          {soloCount > 0 ? (
            <div className="flex items-center justify-between gap-2 border-t pt-2 text-[11px]">
              <span className="inline-flex items-center gap-1.5 text-accent">
                <span className="size-1.5 rounded-full bg-accent" />
                {fill(t("wave.spectro_db_custom_count"), {
                  n: String(soloCount),
                })}
              </span>
              <div className="flex items-center gap-1">
                <Button
                  data-ui="control"
                  size="xs"
                  variant="ghost"
                  className="h-5 px-1.5 text-[10px] text-accent"
                  onClick={() => setView("solo")}
                >
                  {t("wave.spectro_db_manage_solo")}
                </Button>
                <Button
                  data-ui="control"
                  data-spectro-db-reset-all
                  size="xs"
                  variant="ghost"
                  className="h-5 gap-1 px-1.5 text-[10px] text-muted-foreground"
                  onClick={() => actions.clearChannelSpectroDb()}
                >
                  <RotateCcwIcon className="size-2.5" />
                  <span>{t("wave.spectro_db_reset_channels")}</span>
                </Button>
              </div>
            </div>
          ) : null}
        </>
      ) : (
        <div className="flex flex-col gap-2" data-spectro-db-solo-panel>
          <p className="text-[10px] leading-snug text-muted-foreground">
            {t("wave.spectro_db_solo_hint")}
          </p>

          {channelItems.length === 0 ? (
            <p className="rounded-[3px] border border-dashed py-3 text-center text-[11px] text-muted-foreground">
              {t("wave.spectro_db_solo_empty")}
            </p>
          ) : (
            <>
              <div className="max-h-36 overflow-y-auto rounded-[3px] border border-border/80 bg-panel/60 p-1">
                <div className="flex flex-col gap-0.5">
                  {channelItems.map((item) => {
                    const custom = channelSpectroDb[item.nslc]
                    const isSolo = custom !== undefined
                    const isSelected = activeNslc === item.nslc
                    const rowAuto = rowAutoMap.get(item.nslc) ?? null
                    const eff = custom ?? spectroDb
                    const resolved = rowAuto
                      ? resolveSpectroDb(rowAuto.min, rowAuto.max, eff)
                      : eff.mode === "manual"
                        ? { dbMin: eff.min, dbMax: eff.max }
                        : null
                    const rangeText = resolved
                      ? `${Math.round(resolved.dbMin)}–${Math.round(resolved.dbMax)}`
                      : "—"
                    return (
                      <div
                        key={item.nslc}
                        role="button"
                        tabIndex={0}
                        data-ui="control"
                        data-spectro-solo-item={item.nslc}
                        data-selected={isSelected ? "true" : "false"}
                        onClick={() => setSelectedNslc(item.nslc)}
                        onKeyDown={(ev) => {
                          if (ev.key === "Enter" || ev.key === " ") {
                            ev.preventDefault()
                            setSelectedNslc(item.nslc)
                          }
                        }}
                        className={cn(
                          "flex cursor-pointer items-center justify-between gap-1.5 rounded-[2px] px-1.5 py-1 text-[11px] transition-colors",
                          isSelected
                            ? "bg-raised text-foreground"
                            : "text-muted-foreground hover:bg-raised/50 hover:text-foreground"
                        )}
                      >
                        <div className="flex min-w-0 items-center gap-1.5">
                          <span
                            className={cn(
                              "h-2.5 w-[2px] shrink-0 rounded-full",
                              isSolo ? "bg-accent" : "bg-border"
                            )}
                          />
                          <span className="truncate font-mono font-medium">
                            {rowLabel(item.nslc)}
                          </span>
                          {!item.visible ? (
                            <span className="shrink-0 text-[9px] text-dim">
                              {t("wave.spectro_db_offscreen")}
                            </span>
                          ) : null}
                        </div>
                        <div className="flex shrink-0 items-center gap-1.5">
                          <span className="font-mono text-[10px] tabular-nums">
                            {rangeText}
                          </span>
                          {isSolo ? (
                            <>
                              <span className="rounded-[2px] border border-accent/40 bg-accent/15 px-1 py-px text-[9px] font-medium text-accent">
                                {custom.mode === "auto"
                                  ? t("wave.spectro_db_solo_auto")
                                  : t("wave.spectro_db_solo_badge")}
                              </span>
                              <button
                                type="button"
                                data-ui="control"
                                title={t("wave.spectro_db_follow_global")}
                                aria-label={t("wave.spectro_db_follow_global")}
                                onClick={(ev) => {
                                  ev.stopPropagation()
                                  actions.setChannelSpectroDb(item.nslc, null)
                                }}
                                className="flex size-4 items-center justify-center rounded-[2px] text-muted-foreground hover:bg-panel hover:text-foreground"
                              >
                                <RotateCcwIcon className="size-2.5" />
                              </button>
                            </>
                          ) : (
                            <span className="text-[9px] text-dim">
                              {t("wave.spectro_db_channel_global")}
                            </span>
                          )}
                        </div>
                      </div>
                    )
                  })}
                </div>
              </div>

              {activeNslc ? (
                <div className="border-t pt-2">
                  <div className="mb-1.5 flex items-center justify-between gap-2">
                    <span className="font-mono text-[11px] font-medium text-foreground">
                      {rowLabel(activeNslc)}
                    </span>
                    <span
                      className={cn(
                        "rounded-[2px] border px-1 py-px text-[9px]",
                        channelSpectroDb[activeNslc]
                          ? "border-accent/40 bg-accent/15 font-medium text-accent"
                          : "border-border text-muted-foreground"
                      )}
                    >
                      {t(
                        channelSpectroDb[activeNslc]
                          ? "wave.spectro_db_channel_custom"
                          : "wave.spectro_db_channel_global"
                      )}
                    </span>
                  </div>
                  <ChannelSpectroDbEditor
                    nslc={activeNslc}
                    palette={spectroPalette}
                    globalRange={spectroDb}
                    customRange={channelSpectroDb[activeNslc]}
                    autoRange={rowAutoMap.get(activeNslc) ?? null}
                  />
                </div>
              ) : null}

              {soloCount > 0 ? (
                <div className="flex justify-end border-t pt-1.5">
                  <Button
                    data-ui="control"
                    data-spectro-db-reset-all
                    size="xs"
                    variant="ghost"
                    className="h-5 gap-1 px-1.5 text-[10px] text-muted-foreground"
                    onClick={() => actions.clearChannelSpectroDb()}
                  >
                    <RotateCcwIcon className="size-2.5" />
                    <span>{t("wave.spectro_db_reset_channels")}</span>
                  </Button>
                </div>
              ) : null}
            </>
          )}
        </div>
      )}
    </div>
  )
}

/**
 * Self-contained dB manager for Settings → Display. Subscribes to live wave
 * frames only while mounted so auto mode always reflects the real range and
 * per-channel overrides can be managed from Settings too.
 */
export function LiveSpectroDbEditor() {
  return <SpectroDbManager />
}

/**
 * Compact vertical spectrogram legend rendered inside the left channel gutter
 * (so it never covers the newest data on the right). Clicking (or choosing
 * "Spectrogram dB range…" from the row context menu) opens the per-channel
 * Solo override editor.
 */
export function ChannelSpectroLegend({
  nslc,
  label,
  autoMin,
  autoMax,
  palette,
  globalRange,
  customRange,
  open: controlledOpen,
  onOpenChange: controlledOnOpenChange,
}: {
  nslc: string
  label: string
  autoMin: number
  autoMax: number
  palette: SpectroPalette
  globalRange: SpectroDbRange
  customRange?: SpectroDbRange
  open?: boolean
  onOpenChange?: (open: boolean) => void
}) {
  const { t } = useLocale()
  const [uncontrolledOpen, setUncontrolledOpen] = useState(false)
  const open = controlledOpen ?? uncontrolledOpen
  const setOpen = controlledOnOpenChange ?? setUncontrolledOpen

  const effective = customRange ?? globalRange
  const { dbMin, dbMax } = resolveSpectroDb(autoMin, autoMax, effective)
  const hasMinMax = Number.isFinite(dbMin) && Number.isFinite(dbMax)
  const isSolo = customRange !== undefined
  const rowAutoRange = finiteBounds(autoMin, autoMax)

  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
      <Popover.Trigger
        data-ui="control"
        data-spectro-scale
        data-channel-spectro-db={nslc}
        data-custom={isSolo ? "true" : "false"}
        aria-label={fill(t("wave.spectro_db_channel_tip"), { channel: label })}
        title={fill(t("wave.spectro_db_channel_tip"), { channel: label })}
        onClick={(ev) => ev.stopPropagation()}
        onDoubleClick={(ev) => ev.stopPropagation()}
        className="my-[3px] flex h-[calc(100%-6px)] shrink-0 cursor-pointer items-stretch gap-1 rounded-[2px] px-0.5 py-0.5 transition-colors outline-none hover:bg-panel/70"
      >
        <span
          className={cn(
            "flex flex-col items-end justify-between text-right font-mono text-[9px] leading-none tabular-nums",
            isSolo ? "text-accent/90" : "text-muted-foreground"
          )}
        >
          <span>{hasMinMax ? Math.round(dbMax) : "—"}</span>
          {isSolo ? (
            <span
              data-spectro-solo-badge
              aria-label={t("wave.spectro_db_solo_badge")}
              className="size-1.5 rounded-full bg-accent"
            />
          ) : null}
          <span>{hasMinMax ? Math.round(dbMin) : "—"}</span>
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
            className={cn(POPUP, "w-76 p-2.5")}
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
                    isSolo
                      ? "border-accent/40 bg-accent/15 font-medium text-accent"
                      : "border-border text-muted-foreground"
                  )}
                >
                  {t(
                    isSolo
                      ? "wave.spectro_db_channel_custom"
                      : "wave.spectro_db_channel_global"
                  )}
                </span>
              </div>
              <span className="shrink-0 font-mono text-[10px] text-muted-foreground">
                {globalRange.mode === "manual"
                  ? `${t("wave.spectro_db_manual")} ${Math.round(globalRange.min)}–${Math.round(globalRange.max)}`
                  : t("wave.spectro_db_button_auto")}
              </span>
            </div>
            {open ? (
              <ChannelSpectroDbEditor
                nslc={nslc}
                palette={palette}
                globalRange={globalRange}
                customRange={customRange}
                autoRange={rowAutoRange}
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
  const channelSpectroDb = useWorkspace((state) => state.prefs.channelSpectroDb)
  const [open, setOpen] = useState(false)
  const isManual = spectroDb.mode === "manual"
  const soloCount = Object.keys(channelSpectroDb).length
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
          "shrink-0 gap-1 font-mono",
          isManual || soloCount > 0
            ? "border border-accent/35 bg-accent/10 text-accent hover:bg-accent/15"
            : null
        )}
      >
        <span>{label}</span>
        {soloCount > 0 ? (
          <span
            data-spectro-db-solo-count={soloCount}
            title={fill(t("wave.spectro_db_custom_count"), {
              n: String(soloCount),
            })}
            className="inline-flex items-center gap-1 font-mono text-[10px] leading-none text-accent tabular-nums"
          >
            <span className="size-1.5 rounded-full bg-accent" />
            {soloCount}
          </span>
        ) : null}
        <ChevronDownIcon className="text-dim" />
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Positioner align="start" sideOffset={2} className={POSITIONER}>
          <Popover.Popup
            className={cn(POPUP, "w-80 p-2.5")}
            data-spectro-db-menu
          >
            {open ? <SpectroDbManager /> : null}
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  )
}
