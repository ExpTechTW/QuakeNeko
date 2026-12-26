import { memo, useId, useMemo, useRef, useState, type RefObject } from "react"
import { Popover } from "@base-ui/react/popover"
import {
  ActivityIcon,
  ChevronDownIcon,
  MapPinIcon,
  RotateCcwIcon,
  SlidersHorizontalIcon,
  Trash2Icon,
} from "lucide-react"

import { Button, buttonVariants } from "@/components/ui/button.tsx"
import { FOCUS_RING } from "@/components/ui/focus-ring.ts"
import { Input } from "@/components/ui/input.tsx"
import { Segmented, SegmentedItem } from "@/components/ui/segmented.tsx"
import type { RowKind } from "@/engine/client.ts"
import type { Frame } from "@/engine/frame.ts"
import { fill } from "@/i18n/index.ts"
import { useFollowedDraft } from "@/lib/useFollowedDraft.ts"
import { useSection } from "@/state/config.ts"
import { useChannelPrefs, usePrefsActions } from "@/state/prefs.ts"
import {
  useActions,
  useEngine,
  useHeliFrame,
  useLocale,
  useWaveFrame,
  useWorkspace,
} from "@/state/provider.tsx"
import { cn } from "cn"
import { rowLabel } from "./interact.ts"
import { POPUP, POSITIONER } from "./menu.ts"
import {
  DEFAULT_SPECTRO_WINDOW_S,
  formatSpectroWindowS,
  MAX_SPECTRO_WINDOW_S,
  MIN_SPECTRO_WINDOW_S,
  normalizeSpectroWindowS,
  resolveSpectroDb,
  SPECTRO_DB_MAX_LIMIT,
  SPECTRO_DB_MIN_LIMIT,
  SPECTRO_WINDOW_PRESETS,
  spectroGradient,
  type SpectroDbRange,
  type SpectroPalette,
} from "./spectro.ts"

const SLIDER_MIN_DEFAULT = -160
const SLIDER_MAX_DEFAULT = 180

const CHANNEL_VIEW_KINDS: readonly {
  kind: RowKind
  label: string
  letter: string
}[] = [
  { kind: "wave", label: "wave.view_wave", letter: "W" },
  { kind: "spectrogram", label: "wave.view_spectrogram", letter: "G" },
  { kind: "spectra", label: "wave.view_spectra", letter: "S" },
  { kind: "particle_motion", label: "wave.view_particle", letter: "O" },
]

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

/** Map of `nslc -> sample rate (Hz)` for every row in `frame`. */
function ratesByRow(frame: Frame | null): Map<string, number> {
  const out = new Map<string, number>()
  if (!frame) {
    return out
  }
  for (const row of frame.rows) {
    if (Number.isFinite(row.rate) && row.rate > 0) {
      out.set(row.label, row.rate)
    }
  }
  return out
}

function clampManualBounds(nextMin: number, nextMax: number): DbBounds | null {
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
 * Shared spectrogram STFT window-size control (`0.25–64 s`, default `2 s`).
 * Works in both Global mode (`perChannel = false`) and Per-Channel mode
 * (`perChannel = true`, adding a "Follow global" pill and solo state badge).
 */
function SpectroWindowEditor({
  globalWindowS,
  customWindowS,
  perChannel = false,
  rate,
  onChange,
}: {
  globalWindowS: number
  customWindowS?: number
  perChannel?: boolean
  rate?: number
  onChange: (seconds: number | null) => void
}) {
  const { t } = useLocale()
  const inputId = useId()
  const isSolo = perChannel && customWindowS !== undefined
  const effective = isSolo ? customWindowS : globalWindowS
  const formatted = String(Number(effective.toFixed(2)))
  // Follow global while a channel has no window of its own; otherwise the
  // preset the window equals, if any.
  const matched = SPECTRO_WINDOW_PRESETS.find(
    (seconds) => Math.abs(effective - seconds) < 1e-6
  )
  const windowValue =
    perChannel && !isSolo
      ? "global"
      : matched === undefined
        ? null
        : String(matched)
  // The typed seconds follow the window size until the user edits them.
  const text = useFollowedDraft(formatted)

  const sampleHint =
    rate && Number.isFinite(rate) && rate > 0
      ? (() => {
          const nperseg = Math.max(
            8,
            Math.min(4096, Math.round(effective * rate))
          )
          const df = rate / nperseg
          const dfText = df >= 1 ? df.toFixed(1) : df.toFixed(2)
          return `${nperseg} pts · Δf ${dfText} Hz`
        })()
      : null

  function commitNumber(raw: string) {
    const num = Number(raw)
    if (!Number.isFinite(num) || num <= 0) {
      text.cancel()
      return
    }
    onChange(normalizeSpectroWindowS(num, effective))
    text.commit()
  }

  return (
    <div
      className="flex flex-col gap-1.5"
      data-spectro-window-editor={perChannel ? "channel" : "global"}
    >
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-1.5">
          <label
            htmlFor={inputId}
            className="text-ui-sm font-medium text-foreground"
          >
            {t("wave.spectro_window")}
          </label>
          {perChannel ? (
            <span
              className={cn(
                "rounded-[2px] border px-1 py-px text-micro",
                isSolo
                  ? "border-accent/40 bg-accent/15 font-medium text-accent"
                  : "border-border text-muted-foreground"
              )}
            >
              {isSolo
                ? `${t("wave.spectro_db_solo_badge")} ${formatSpectroWindowS(effective)}`
                : `${t("wave.spectro_db_channel_global")} ${formatSpectroWindowS(globalWindowS)}`}
            </span>
          ) : null}
        </div>
        <div className="flex items-center gap-1.5">
          {sampleHint ? (
            <span className="font-mono text-micro text-muted-foreground tabular-nums">
              {sampleHint}
            </span>
          ) : null}
          {isSolo ? (
            <button
              type="button"
              tabIndex={0}
              data-ui="control"
              data-spectro-window-reset
              title={t("wave.spectro_db_follow_global")}
              onClick={() => onChange(null)}
              className="inline-flex size-4 cursor-pointer items-center justify-center rounded-[2px] text-muted-foreground hover:bg-raised hover:text-foreground"
            >
              <RotateCcwIcon className="size-2.5" />
            </button>
          ) : null}
        </div>
      </div>

      <div className="flex items-center gap-1">
        <Segmented
          aria-label={t("wave.spectro_window")}
          value={windowValue}
          className="flex min-w-0 flex-1 flex-wrap items-center gap-0.5 rounded-[3px] border border-border/80 bg-panel p-0.5"
        >
          {perChannel ? (
            <SegmentedItem
              value="global"
              plain
              data-ui="control"
              data-spectro-window-preset="global"
              onClick={() => onChange(null)}
              className={(pressed) =>
                cn(
                  "cursor-pointer rounded-[2px] px-1.5 py-0.5 text-micro transition-colors",
                  pressed
                    ? "bg-raised font-medium text-foreground shadow-xs"
                    : "text-muted-foreground hover:text-foreground"
                )
              }
            >
              {t("wave.spectro_db_channel_global")}
            </SegmentedItem>
          ) : null}
          {SPECTRO_WINDOW_PRESETS.map((preset) => (
            <SegmentedItem
              key={preset}
              value={String(preset)}
              plain
              data-ui="control"
              data-spectro-window-preset={preset}
              onClick={() => onChange(preset)}
              className={(pressed) =>
                cn(
                  "cursor-pointer rounded-[2px] px-1.5 py-0.5 font-mono text-micro tabular-nums transition-colors",
                  pressed
                    ? perChannel
                      ? "bg-accent/20 font-medium text-accent shadow-xs"
                      : "bg-raised font-medium text-foreground shadow-xs"
                    : "text-muted-foreground hover:text-foreground"
                )
              }
            >
              {formatSpectroWindowS(preset)}
            </SegmentedItem>
          ))}
        </Segmented>

        <div className="relative flex w-14 shrink-0 items-center">
          <Input
            id={inputId}
            type="number"
            data-ui="control"
            data-spectro-window-input
            min={MIN_SPECTRO_WINDOW_S}
            max={MAX_SPECTRO_WINDOW_S}
            step={0.25}
            value={text.draft}
            onChange={(e) => {
              const raw = e.target.value
              text.edit(raw)
              const num = Number(raw)
              if (
                raw.trim() !== "" &&
                Number.isFinite(num) &&
                num >= MIN_SPECTRO_WINDOW_S &&
                num <= MAX_SPECTRO_WINDOW_S
              ) {
                onChange(normalizeSpectroWindowS(num, effective))
              }
            }}
            onBlur={() => commitNumber(text.draft)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                commitNumber(text.draft)
              }
            }}
            className="h-[calc(var(--control-h)+2px)] pr-4 pl-1.5 text-right font-mono text-micro tabular-nums"
          />
          <span className="pointer-events-none absolute right-1.5 font-mono text-micro text-muted-foreground">
            s
          </span>
        </div>
      </div>
    </div>
  )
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
  // Each number field follows its bound until the user types in it; leaving
  // the field shows the bound again.
  const minText = useFollowedDraft(String(roundedMin))
  const maxText = useFollowedDraft(String(roundedMax))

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
          className="h-2.5 w-full rounded-[2px] border border-foreground/15"
          style={{ backgroundImage: spectroGradient(palette, "to right") }}
        />
        <div className="flex justify-between gap-2 font-mono text-micro text-muted-foreground tabular-nums">
          <span>{roundedMin} dB</span>
          <span className="min-w-0 truncate">{t("wave.spectro_db_ref")}</span>
          <span>{roundedMax} dB</span>
        </div>
      </div>

      <div className="grid grid-cols-[auto_1fr_4.25rem] items-center gap-x-2 gap-y-1.5">
        <label htmlFor={minId} className="text-ui-sm text-muted-foreground">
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
          value={minText.draft}
          onChange={(e) => {
            const raw = e.target.value
            minText.edit(raw)
            if (raw.trim() === "" || raw.trim() === "-") {
              return
            }
            const next = Number(raw)
            if (!Number.isFinite(next)) {
              return
            }
            emit(next, next >= effectiveMax ? next + 1 : effectiveMax)
          }}
          onBlur={minText.cancel}
          className="h-[calc(var(--control-h)+2px)] px-1.5 text-right font-mono text-ui-sm"
        />

        <label htmlFor={maxId} className="text-ui-sm text-muted-foreground">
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
          value={maxText.draft}
          onChange={(e) => {
            const raw = e.target.value
            maxText.edit(raw)
            if (raw.trim() === "" || raw.trim() === "-") {
              return
            }
            const next = Number(raw)
            if (!Number.isFinite(next)) {
              return
            }
            emit(next <= effectiveMin ? next - 1 : effectiveMin, next)
          }}
          onBlur={maxText.cancel}
          className="h-[calc(var(--control-h)+2px)] px-1.5 text-right font-mono text-ui-sm"
        />
      </div>
    </div>
  )
}

/**
 * Per-channel dB override editor:
 * - Follow global (tracks global Auto / Manual)
 * - Solo Manual (custom fixed min..max dB)
 * - Solo Auto (live auto range even when global is Manual)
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
  const prefs = usePrefsActions()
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
    void prefs.setChannelPrefs(nslc, {
      spectro_db: { mode: "manual", min: clamped.min, max: clamped.max },
    })
  }

  function switchSoloMode(mode: "global" | "manual" | "auto") {
    if (mode === "global") {
      void prefs.setChannelPrefs(nslc, { spectro_db: null })
      return
    }
    if (mode === "auto") {
      void prefs.setChannelPrefs(nslc, {
        spectro_db: {
          mode: "auto",
          min: Math.round(effectiveMin),
          max: Math.round(effectiveMax),
        },
      })
      return
    }
    if (autoRange) {
      setSoloManual(autoRange.min, autoRange.max)
    } else {
      setSoloManual(effectiveMin, effectiveMax)
    }
  }

  return (
    <div className="flex flex-col gap-2" data-channel-spectro-db-editor={nslc}>
      <div className="flex items-center justify-between gap-1.5">
        <div className="flex items-center gap-1.5">
          <span className="text-ui-sm font-medium text-foreground">
            {t("wave.spectro_db_short")}
          </span>
          <span
            className={cn(
              "rounded-[2px] border px-1 py-px text-micro",
              isSolo
                ? "border-accent/40 bg-accent/15 font-medium text-accent"
                : "border-border text-muted-foreground"
            )}
          >
            {isSolo
              ? t("wave.spectro_db_channel_custom")
              : globalRange.mode === "manual"
                ? `${t("wave.spectro_db_channel_global")} ${Math.round(globalRange.min)}–${Math.round(globalRange.max)}`
                : t("wave.spectro_db_channel_global")}
          </span>
        </div>

        {autoRange ? (
          <Button
            data-ui="control"
            data-spectro-db-capture
            size="xs"
            variant="ghost"
            className="h-[calc(var(--control-h)-2px)] px-1.5 text-micro text-muted-foreground"
            title={t("wave.spectro_db_capture_tip")}
            onClick={() => setSoloManual(autoRange.min, autoRange.max)}
          >
            {t("wave.spectro_db_capture")}
          </Button>
        ) : null}
      </div>

      <Segmented
        aria-label={t("wave.spectro_db_solo")}
        value={soloMode}
        className="grid grid-cols-3 rounded-[3px] border border-border/80 bg-panel p-0.5"
      >
        <SegmentedItem
          value="global"
          plain
          data-ui="control"
          data-channel-db-mode="global"
          onClick={() => switchSoloMode("global")}
          className={(pressed) =>
            cn(
              "cursor-pointer rounded-[2px] px-1.5 py-0.5 text-micro transition-colors",
              pressed
                ? "bg-raised font-medium text-foreground shadow-xs"
                : "text-muted-foreground hover:text-foreground"
            )
          }
        >
          {t("wave.spectro_db_follow_global")}
        </SegmentedItem>
        <SegmentedItem
          value="manual"
          plain
          data-ui="control"
          data-channel-db-mode="manual"
          onClick={() => switchSoloMode("manual")}
          className={(pressed) =>
            cn(
              "cursor-pointer rounded-[2px] px-1.5 py-0.5 text-micro transition-colors",
              pressed
                ? "bg-accent/20 font-medium text-accent shadow-xs"
                : "text-muted-foreground hover:text-foreground"
            )
          }
        >
          {t("wave.spectro_db_solo_manual")}
        </SegmentedItem>
        <SegmentedItem
          value="auto"
          plain
          data-ui="control"
          data-channel-db-mode="auto"
          onClick={() => switchSoloMode("auto")}
          className={(pressed) =>
            cn(
              "cursor-pointer rounded-[2px] px-1.5 py-0.5 text-micro transition-colors",
              pressed
                ? "bg-accent/20 font-medium text-accent shadow-xs"
                : "text-muted-foreground hover:text-foreground"
            )
          }
        >
          {t("wave.spectro_db_solo_auto")}
        </SegmentedItem>
      </Segmented>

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
 * Unified spectrogram settings manager shared by the WaveToolbar popover and
 * Settings → Display:
 * - Global tab: Window size (default 2s) + dB range (Auto / Manual)
 * - Per-channel tab: Solo overrides for window size and dB range per channel
 */
function SpectroSettingsManager() {
  const { t } = useLocale()
  const prefs = usePrefsActions()
  const rows = useWorkspace((state) => state.rows)
  // The engine's settings, the same in every window (docs/STATE.md,
  // "Settings sections").
  const {
    spectro_db: spectroDb,
    spectro_window_s: spectroWindowS,
    spectro_palette: spectroPalette,
  } = useSection("display")
  const { channelSpectroDb, channelSpectroWindowS } = useChannelPrefs()
  const { frame: waveFrame } = useWaveFrame()
  const { frame: heliFrame } = useHeliFrame()
  const frame = waveFrame ?? heliFrame

  const [view, setView] = useState<"global" | "solo">("global")
  const [selectedNslc, setSelectedNslc] = useState<string | null>(null)

  const globalAutoRange = useMemo(() => autoRangeOf(frame), [frame])
  const rowAutoMap = useMemo(() => autoRangesByRow(frame), [frame])
  const rowRateMap = useMemo(() => ratesByRow(frame), [frame])

  // Active spectrogram rows + any saved per-channel dB or window overrides not currently visible.
  const channelItems = useMemo(() => {
    const seen = new Set<string>()
    const list: { nslc: string; visible: boolean }[] = []
    for (const row of rows) {
      if (row.kind === "spectrogram" && !seen.has(row.nslc)) {
        seen.add(row.nslc)
        list.push({ nslc: row.nslc, visible: true })
      }
    }
    for (const nslc of [
      ...Object.keys(channelSpectroDb),
      ...Object.keys(channelSpectroWindowS),
    ]) {
      if (!seen.has(nslc)) {
        seen.add(nslc)
        list.push({ nslc, visible: false })
      }
    }
    return list
  }, [rows, channelSpectroDb, channelSpectroWindowS])

  const soloNslcs = useMemo(() => {
    const set = new Set<string>()
    for (const k of Object.keys(channelSpectroDb)) {
      set.add(k)
    }
    for (const k of Object.keys(channelSpectroWindowS)) {
      set.add(k)
    }
    return set
  }, [channelSpectroDb, channelSpectroWindowS])
  const soloCount = soloNslcs.size

  const activeNslc =
    selectedNslc && channelItems.some((item) => item.nslc === selectedNslc)
      ? selectedNslc
      : (channelItems.find((item) => soloNslcs.has(item.nslc))?.nslc ??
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
    void prefs.setDisplay({
      spectro_db: { mode: "manual", min: clamped.min, max: clamped.max },
    })
  }

  function selectGlobalMode(mode: "auto" | "manual") {
    setView("global")
    if (mode === "auto") {
      void prefs.setDisplay({ spectro_db: { ...spectroDb, mode: "auto" } })
      return
    }
    if (spectroDb.mode === "manual") {
      return
    }
    if (globalAutoRange) {
      setGlobalManual(globalAutoRange.min, globalAutoRange.max)
    } else {
      void prefs.setDisplay({ spectro_db: { ...spectroDb, mode: "manual" } })
    }
  }

  function resetAllChannelOverrides() {
    void prefs.clearChannelPrefs()
  }

  return (
    <div className="flex flex-col gap-2.5" data-spectro-db-editor>
      {/* Top 3-way control: Global (Auto / Manual) | Per-channel Solo */}
      <Segmented<"auto" | "manual" | "solo">
        aria-label={t("wave.spectro_db")}
        value={view === "solo" ? "solo" : isGlobalManual ? "manual" : "auto"}
        className="flex items-center justify-between gap-1.5"
      >
        <div className="inline-flex rounded-[3px] border border-border/80 bg-panel p-0.5">
          <SegmentedItem
            value="auto"
            plain
            data-ui="control"
            data-spectro-db-mode="auto"
            onClick={() => selectGlobalMode("auto")}
            className={(pressed) =>
              cn(
                "inline-flex cursor-pointer items-center gap-1 rounded-[2px] px-2.5 py-0.5 text-ui-sm transition-colors",
                pressed
                  ? "bg-raised font-medium text-foreground shadow-xs"
                  : !isGlobalManual
                    ? "text-foreground/80 hover:text-foreground"
                    : "text-muted-foreground hover:text-foreground"
              )
            }
          >
            {view === "solo" && !isGlobalManual ? (
              <span className="size-1.5 rounded-full bg-live" />
            ) : null}
            {t("wave.spectro_db_auto")}
          </SegmentedItem>
          <SegmentedItem
            value="manual"
            plain
            data-ui="control"
            data-spectro-db-mode="manual"
            onClick={() => selectGlobalMode("manual")}
            className={(pressed) =>
              cn(
                "inline-flex cursor-pointer items-center gap-1 rounded-[2px] px-2.5 py-0.5 text-ui-sm transition-colors",
                pressed
                  ? "bg-raised font-medium text-foreground shadow-xs"
                  : isGlobalManual
                    ? "text-foreground/80 hover:text-foreground"
                    : "text-muted-foreground hover:text-foreground"
              )
            }
          >
            {view === "solo" && isGlobalManual ? (
              <span className="size-1.5 rounded-full bg-live" />
            ) : null}
            {t("wave.spectro_db_manual")}
          </SegmentedItem>
        </div>

        <SegmentedItem
          value="solo"
          plain
          data-ui="control"
          data-spectro-db-tab="solo"
          onClick={() => setView("solo")}
          className={(pressed) =>
            cn(
              "inline-flex cursor-pointer items-center gap-1 rounded-[3px] border px-2 py-0.5 text-ui-sm transition-colors",
              pressed
                ? "border-accent/50 bg-accent/15 font-medium text-accent"
                : soloCount > 0
                  ? "border-accent/35 bg-accent/10 text-accent hover:bg-accent/15"
                  : "border-border/80 bg-panel text-muted-foreground hover:text-foreground"
            )
          }
        >
          <SlidersHorizontalIcon className="size-3" />
          <span>{t("wave.spectro_db_solo")}</span>
          {soloCount > 0 ? (
            <span className="rounded-[2px] bg-accent/25 px-1 font-mono text-micro leading-tight text-accent tabular-nums">
              {soloCount}
            </span>
          ) : null}
        </SegmentedItem>
      </Segmented>

      {view === "global" ? (
        <>
          <SpectroWindowEditor
            globalWindowS={spectroWindowS}
            onChange={(next) => {
              if (next !== null) {
                void prefs.setDisplay({ spectro_window_s: next })
              }
            }}
          />

          <div className="border-t pt-2.5">
            <div className="mb-1.5 flex items-center justify-between gap-2">
              <p className="text-micro leading-snug text-muted-foreground">
                {t("wave.spectro_db_global_hint")}
              </p>
              {globalAutoRange ? (
                <Button
                  data-ui="control"
                  data-spectro-db-capture
                  size="xs"
                  variant="ghost"
                  className="h-[calc(var(--control-h)-2px)] shrink-0 px-1.5 text-micro text-muted-foreground"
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
          </div>

          {soloCount > 0 ? (
            <div className="flex items-center justify-between gap-2 border-t pt-2 text-ui-sm">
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
                  className="h-[calc(var(--control-h)-2px)] px-1.5 text-micro text-accent"
                  onClick={() => setView("solo")}
                >
                  {t("wave.spectro_db_manage_solo")}
                </Button>
                <Button
                  data-ui="control"
                  data-spectro-db-reset-all
                  size="xs"
                  variant="ghost"
                  className="h-[calc(var(--control-h)-2px)] gap-1 px-1.5 text-micro text-muted-foreground"
                  onClick={resetAllChannelOverrides}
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
          <p className="text-micro leading-snug text-muted-foreground">
            {t("wave.spectro_db_solo_hint")}
          </p>

          {channelItems.length === 0 ? (
            <p className="rounded-[3px] border border-dashed py-3 text-center text-ui-sm text-muted-foreground">
              {t("wave.spectro_db_solo_empty")}
            </p>
          ) : (
            <>
              <div className="max-h-36 overflow-y-auto rounded-[3px] border border-border/80 bg-panel/60 p-1">
                <div className="flex flex-col gap-0.5">
                  {channelItems.map((item) => {
                    const customDb = channelSpectroDb[item.nslc]
                    const customWin = channelSpectroWindowS[item.nslc]
                    const isSolo =
                      customDb !== undefined || customWin !== undefined
                    const isSelected = activeNslc === item.nslc
                    const effDb = customDb ?? spectroDb
                    const auto = rowAutoMap.get(item.nslc) ?? null
                    const lo =
                      effDb.mode === "manual"
                        ? Math.round(effDb.min)
                        : auto
                          ? Math.round(auto.min)
                          : null
                    const hi =
                      effDb.mode === "manual"
                        ? Math.round(effDb.max)
                        : auto
                          ? Math.round(auto.max)
                          : null
                    const rangeLabel =
                      lo !== null && hi !== null ? `${lo}–${hi}` : "—"
                    const winLabel = formatSpectroWindowS(
                      customWin ?? spectroWindowS
                    )

                    return (
                      <div
                        key={item.nslc}
                        data-spectro-solo-row={item.nslc}
                        className={cn(
                          "flex items-center gap-1 rounded-[2px] px-1.5 py-1 text-ui-sm transition-colors",
                          isSelected
                            ? "bg-raised text-foreground"
                            : "text-muted-foreground hover:bg-raised/50 hover:text-foreground"
                        )}
                      >
                        <button
                          type="button"
                          tabIndex={0}
                          data-ui="control"
                          onClick={() => setSelectedNslc(item.nslc)}
                          className="flex min-w-0 flex-1 cursor-pointer items-center gap-1.5 text-left"
                        >
                          <span
                            className={cn(
                              "size-1.5 shrink-0 rounded-full",
                              isSolo ? "bg-accent" : "bg-border"
                            )}
                          />
                          <span className="truncate font-mono text-ui-sm text-foreground">
                            {rowLabel(item.nslc)}
                          </span>
                          {!item.visible ? (
                            <span className="shrink-0 text-micro text-muted-foreground">
                              {t("wave.spectro_db_offscreen")}
                            </span>
                          ) : null}
                        </button>

                        <span
                          className={cn(
                            "shrink-0 font-mono text-micro tabular-nums",
                            customWin !== undefined
                              ? "font-medium text-accent"
                              : "text-muted-foreground"
                          )}
                        >
                          {winLabel}
                        </span>
                        <span className="shrink-0 font-mono text-micro text-muted-foreground tabular-nums">
                          {rangeLabel}
                        </span>

                        {isSolo ? (
                          <button
                            type="button"
                            tabIndex={0}
                            data-ui="control"
                            data-spectro-solo-clear={item.nslc}
                            title={t("wave.spectro_db_follow_global")}
                            aria-label={t("wave.spectro_db_follow_global")}
                            onClick={() =>
                              void prefs.setChannelPrefs(item.nslc, {
                                spectro_db: null,
                                spectro_window_s: null,
                              })
                            }
                            className="inline-flex size-4 shrink-0 cursor-pointer items-center justify-center rounded-[2px] text-muted-foreground hover:bg-panel hover:text-foreground"
                          >
                            <RotateCcwIcon className="size-2.5" />
                          </button>
                        ) : null}
                      </div>
                    )
                  })}
                </div>
              </div>

              {activeNslc ? (
                <div className="flex flex-col gap-2.5 rounded-[3px] border border-border/80 bg-panel/40 p-2">
                  <div className="flex items-center justify-between gap-2 border-b pb-1">
                    <span className="truncate font-mono text-ui-sm font-medium text-foreground">
                      {rowLabel(activeNslc)}
                    </span>
                    <span className="truncate font-mono text-micro text-muted-foreground">
                      {activeNslc}
                    </span>
                  </div>
                  <SpectroWindowEditor
                    perChannel
                    globalWindowS={spectroWindowS}
                    customWindowS={channelSpectroWindowS[activeNslc]}
                    rate={rowRateMap.get(activeNslc)}
                    onChange={(next) =>
                      void prefs.setChannelPrefs(activeNslc, {
                        spectro_window_s: next,
                      })
                    }
                  />
                  <div className="border-t pt-2">
                    <ChannelSpectroDbEditor
                      nslc={activeNslc}
                      palette={spectroPalette}
                      globalRange={spectroDb}
                      customRange={channelSpectroDb[activeNslc]}
                      autoRange={rowAutoMap.get(activeNslc) ?? null}
                    />
                  </div>
                </div>
              ) : null}

              {soloCount > 0 ? (
                <div className="flex justify-end">
                  <Button
                    data-ui="control"
                    data-spectro-db-reset-all
                    size="xs"
                    variant="ghost"
                    className="h-[calc(var(--control-h)-2px)] gap-1 px-1.5 text-micro text-muted-foreground"
                    onClick={resetAllChannelOverrides}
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
 * Self-contained spectrogram manager for Settings → Display.
 */
export function LiveSpectroDbEditor() {
  return <SpectroSettingsManager />
}

/**
 * Unified per-channel settings popover anchored to each row in the left channel
 * gutter. On spectrogram rows the trigger is the compact vertical dB color bar
 * (the row's legend: it shows while the row is drawn as a spectrogram, from
 * the frame, as well as when the channel's view type is one);
 * on other row kinds an invisible anchor lets the row context menu ("通道設定…")
 * open the exact same unified panel right beside the row. Memoised: the wave
 * stage renders up to 10 times a second while live, and its row labels hand
 * over stable props (`coords` and `onOpenChange` included).
 */
export const ChannelSettingsPopover = memo(function ChannelSettingsPopover({
  nslc,
  label,
  kind,
  drawnSpectro = false,
  barLines = 3,
  rowCount,
  rate,
  autoMin,
  autoMax,
  palette,
  globalRange,
  customRange,
  globalWindowS,
  customWindowS,
  coords,
  open: controlledOpen,
  onOpenChange: controlledOnOpenChange,
}: {
  nslc: string
  label: string
  kind: RowKind
  /** The frame draws this row as a spectrogram (before or after `kind` says so). */
  drawnSpectro?: boolean
  /** Micro lines the colour bar has room for (`colourBarLines`). */
  barLines?: number
  rowCount: number
  rate: number
  autoMin: number
  autoMax: number
  palette: SpectroPalette
  globalRange: SpectroDbRange
  customRange?: SpectroDbRange
  globalWindowS: number
  customWindowS?: number
  coords: { lat: number; lon: number } | null
  open?: boolean
  onOpenChange?: (open: boolean) => void
}) {
  const { t } = useLocale()
  const actions = useActions()
  const prefs = usePrefsActions()
  const engine = useEngine()
  const [uncontrolledOpen, setUncontrolledOpen] = useState(false)
  const open = controlledOpen ?? uncontrolledOpen
  const setOpen = controlledOnOpenChange ?? setUncontrolledOpen
  // Opened from the row's context menu, the panel had no trigger with focus
  // to give it back to: when Esc closes it and focus is still lost after
  // base-ui's own return (a microtask), the row label takes it.
  const anchorRef = useRef<HTMLButtonElement>(null)
  const closedByEsc = useRef(false)
  const onOpenChange = (
    next: boolean,
    details: Popover.Root.ChangeEventDetails
  ) => {
    closedByEsc.current = !next && details.reason === "escape-key"
    setOpen(next)
  }
  const restoreFocus = (isOpen: boolean) => {
    const label = anchorRef.current?.closest<HTMLElement>("[data-row]")
    if (isOpen || !closedByEsc.current || !label) {
      return
    }
    requestAnimationFrame(() => {
      const active = document.activeElement
      if (label.isConnected && (active === null || active === document.body)) {
        label.focus()
      }
    })
  }

  // The colour bar is the legend of what the row shows: the frame's
  // spectrogram keeps it, and its settings, even while the view type the
  // engine has not drawn yet says otherwise.
  const isSpectro = kind === "spectrogram" || drawnSpectro
  const effectiveDb = customRange ?? globalRange
  const { dbMin, dbMax } = resolveSpectroDb(autoMin, autoMax, effectiveDb)
  const hasMinMax = Number.isFinite(dbMin) && Number.isFinite(dbMax)
  const hasDbOverride = customRange !== undefined
  const hasWindowOverride = customWindowS !== undefined
  const hasAnyOverride = hasDbOverride || hasWindowOverride
  const rowAutoRange = finiteBounds(autoMin, autoMax)
  const rateLabel =
    Number.isFinite(rate) && rate > 0
      ? `${Math.round(rate * 10) / 10} Hz`
      : null

  return (
    <Popover.Root
      open={open}
      onOpenChange={onOpenChange}
      onOpenChangeComplete={restoreFocus}
    >
      {isSpectro ? (
        <Popover.Trigger
          ref={anchorRef}
          data-ui="control"
          data-spectro-scale
          data-channel-spectro-db={nslc}
          data-custom={hasAnyOverride ? "true" : "false"}
          aria-label={fill(t("wave.channel_settings_tip"), { channel: label })}
          title={`${t("wave.spectro_db_ref")}: ${hasMinMax ? fill(t("wave.spectro_db_range"), { min: String(Math.round(dbMin)), max: String(Math.round(dbMax)) }) : "—"}\n${fill(t("wave.channel_settings_tip"), { channel: label })}`}
          onClick={(ev) => ev.stopPropagation()}
          onDoubleClick={(ev) => ev.stopPropagation()}
          className={cn(
            // 3 px above, 6 px below: clear of the row's 5 px height handle.
            "mt-[3px] mb-[6px] flex h-[calc(100%-9px)] shrink-0 cursor-pointer items-stretch gap-1 rounded-[2px] px-0.5 py-0.5 transition-colors outline-none hover:bg-panel/70",
            FOCUS_RING
          )}
        >
          {/* As many of top, unit and bottom as the row has room for
              (`barLines`); the reference is in the title and on the plot. */}
          <span
            className={cn(
              "flex flex-col items-end justify-between text-right font-mono text-micro leading-none tabular-nums",
              hasAnyOverride ? "text-accent/90" : "text-muted-foreground",
              barLines < 2 && "hidden"
            )}
          >
            <span data-spectro-max>{hasMinMax ? Math.round(dbMax) : "—"}</span>
            {barLines >= 3 || hasAnyOverride ? (
              <span className="flex items-center gap-0.5">
                {hasAnyOverride ? (
                  <span
                    data-spectro-solo-badge
                    aria-label={t("wave.spectro_db_solo_badge")}
                    className="size-1.5 rounded-full bg-accent"
                  />
                ) : null}
                {barLines >= 3 ? <span data-spectro-unit>dB</span> : null}
              </span>
            ) : null}
            <span data-spectro-min>{hasMinMax ? Math.round(dbMin) : "—"}</span>
          </span>
          <span
            aria-hidden
            className="w-1.5 rounded-[1px] border border-foreground/20"
            style={{
              backgroundImage: spectroGradient(palette, "to bottom"),
            }}
          />
        </Popover.Trigger>
      ) : (
        <Popover.Trigger
          ref={anchorRef}
          tabIndex={-1}
          aria-hidden="true"
          data-channel-settings-anchor={nslc}
          className="pointer-events-none h-full w-0 shrink-0 p-0 opacity-0"
        />
      )}

      <Popover.Portal>
        <Popover.Positioner
          side="right"
          align="center"
          sideOffset={6}
          className={POSITIONER}
        >
          <Popover.Popup
            className={cn(POPUP, "w-80 p-3")}
            data-channel-settings-menu={nslc}
            data-channel-spectro-db-menu={nslc}
            onPointerDown={(ev) => ev.stopPropagation()}
            onClick={(ev) => ev.stopPropagation()}
            onDoubleClick={(ev) => ev.stopPropagation()}
          >
            {/* Header */}
            <div className="flex items-start justify-between gap-2 border-b pb-2">
              <div className="flex min-w-0 flex-col">
                <div className="flex items-center gap-1.5">
                  <span className="truncate font-mono text-ui font-semibold text-foreground">
                    {label}
                  </span>
                  {hasAnyOverride ? (
                    <span className="shrink-0 rounded-[2px] border border-accent/40 bg-accent/15 px-1 py-px text-micro font-medium text-accent">
                      {t("wave.channel_settings_customized")}
                    </span>
                  ) : null}
                </div>
                <span className="truncate font-mono text-micro text-muted-foreground">
                  {nslc}
                  {rateLabel ? ` · ${rateLabel}` : ""}
                </span>
              </div>
              {hasAnyOverride ? (
                <Button
                  data-ui="control"
                  data-channel-settings-reset={nslc}
                  size="xs"
                  variant="ghost"
                  className="h-[calc(var(--control-h)-2px)] shrink-0 gap-1 px-1.5 text-micro text-muted-foreground"
                  onClick={() =>
                    void prefs.setChannelPrefs(nslc, {
                      spectro_db: null,
                      spectro_window_s: null,
                    })
                  }
                >
                  <RotateCcwIcon className="size-2.5" />
                  <span>{t("wave.channel_settings_reset")}</span>
                </Button>
              ) : null}
            </div>

            {open ? (
              <div className="mt-2.5 flex flex-col gap-3">
                {/* Section 1: View Mode */}
                <div className="flex flex-col gap-1.5">
                  <div className="flex items-center justify-between gap-2">
                    <span className="text-ui-sm font-medium text-foreground">
                      {t("wave.view")}
                    </span>
                    {rowCount > 1 ? (
                      <button
                        type="button"
                        tabIndex={0}
                        data-ui="control"
                        onClick={() => actions.setAllKind(kind)}
                        className="cursor-pointer text-micro text-muted-foreground hover:text-accent hover:underline"
                      >
                        {t("wave.view_apply_all")}
                      </button>
                    ) : null}
                  </div>
                  <Segmented<RowKind>
                    aria-label={t("wave.view")}
                    value={kind}
                    className="grid grid-cols-4 gap-0.5 rounded-[3px] border border-border/80 bg-panel p-0.5"
                  >
                    {CHANNEL_VIEW_KINDS.map((item) => (
                      <SegmentedItem
                        key={item.kind}
                        value={item.kind}
                        plain
                        data-ui="control"
                        data-channel-kind={item.kind}
                        onClick={() => actions.setKind([nslc], item.kind)}
                        className={(pressed) =>
                          cn(
                            "flex cursor-pointer items-center justify-center gap-1 rounded-[2px] px-1.5 py-1 text-micro transition-colors",
                            pressed
                              ? "bg-raised font-medium text-foreground shadow-xs"
                              : "text-muted-foreground hover:text-foreground"
                          )
                        }
                      >
                        <span className="truncate">{t(item.label)}</span>
                      </SegmentedItem>
                    ))}
                  </Segmented>
                </div>

                {/* Section 2: Spectrogram parameters (Window Size + dB Range) */}
                {isSpectro ? (
                  <div className="flex flex-col gap-3 border-t pt-2.5">
                    <SpectroWindowEditor
                      perChannel
                      globalWindowS={globalWindowS}
                      customWindowS={customWindowS}
                      rate={rate}
                      onChange={(next) =>
                        void prefs.setChannelPrefs(nslc, {
                          spectro_window_s: next,
                        })
                      }
                    />
                    <div className="border-t pt-2.5">
                      <ChannelSpectroDbEditor
                        nslc={nslc}
                        palette={palette}
                        globalRange={globalRange}
                        customRange={customRange}
                        autoRange={rowAutoRange}
                      />
                    </div>
                  </div>
                ) : null}

                {/* Section 3: Quick Channel Actions */}
                <div className="grid grid-cols-3 gap-1 border-t pt-2">
                  <Button
                    data-ui="control"
                    size="xs"
                    variant="ghost"
                    className="h-[calc(var(--control-h)+2px)] gap-1 px-1.5 text-micro text-muted-foreground hover:text-foreground"
                    onClick={() => {
                      setOpen(false)
                      void engine
                        .openHelicorderWindow(nslc)
                        .catch(() => undefined)
                    }}
                  >
                    <ActivityIcon className="size-3 shrink-0" />
                    <span className="truncate">
                      {t("wave.channel_action_heli")}
                    </span>
                  </Button>
                  <Button
                    data-ui="control"
                    size="xs"
                    variant="ghost"
                    disabled={!coords}
                    className="h-[calc(var(--control-h)+2px)] gap-1 px-1.5 text-micro text-muted-foreground hover:text-foreground"
                    onClick={() => {
                      setOpen(false)
                      actions.showOnMap(coords)
                    }}
                  >
                    <MapPinIcon className="size-3 shrink-0" />
                    <span className="truncate">
                      {t("wave.channel_action_map")}
                    </span>
                  </Button>
                  <Button
                    data-ui="control"
                    size="xs"
                    variant="ghost"
                    className="h-[calc(var(--control-h)+2px)] gap-1 px-1.5 text-micro text-muted-foreground hover:bg-danger/10 hover:text-danger"
                    onClick={() => {
                      setOpen(false)
                      actions.removeRows([nslc])
                    }}
                  >
                    <Trash2Icon className="size-3 shrink-0" />
                    <span className="truncate">{t("wave.remove_row")}</span>
                  </Button>
                </div>
              </div>
            ) : null}
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  )
})

/**
 * What the toolbar's spectrogram control shows: the dB scale and the window
 * (`dB Auto · 5 s`), how many channels have their own, and whether anything
 * differs from the defaults. The overflow `⋯` reads it for its entry.
 */
export function useSpectroDbSummary(): {
  label: string
  soloCount: number
  customised: boolean
} {
  const { t } = useLocale()
  const { spectro_db: spectroDb, spectro_window_s: spectroWindowS } =
    useSection("display")
  const { channelSpectroDb, channelSpectroWindowS } = useChannelPrefs()
  const isManual = spectroDb.mode === "manual"
  const soloCount = useMemo(() => {
    const set = new Set<string>([
      ...Object.keys(channelSpectroDb),
      ...Object.keys(channelSpectroWindowS),
    ])
    return set.size
  }, [channelSpectroDb, channelSpectroWindowS])

  const dbLabel = isManual
    ? fill(t("wave.spectro_db_range"), {
        min: String(Math.round(spectroDb.min)),
        max: String(Math.round(spectroDb.max)),
      })
    : t("wave.spectro_db_button_auto")
  const winLabel = formatSpectroWindowS(spectroWindowS)
  const hasCustomGlobal =
    isManual || spectroWindowS !== DEFAULT_SPECTRO_WINDOW_S
  return {
    label: `${dbLabel} · ${winLabel}`,
    soloCount,
    customised: hasCustomGlobal || soloCount > 0,
  }
}

/**
 * Toolbar popover for adjusting spectrogram window size & dB display scale.
 * Only shown when at least one row is displaying a spectrogram. With
 * `anchor`, it has no trigger of its own: the toolbar's overflow `⋯` mounts
 * it open at that element once its entry is chosen, and `onClose` follows.
 */
export function SpectroDbControl({
  anchor,
  onClose,
}: {
  anchor?: RefObject<HTMLElement | null>
  onClose?: () => void
} = {}) {
  const { t } = useLocale()
  const summary = useSpectroDbSummary()
  const [open, setOpen] = useState(anchor !== undefined)

  return (
    <Popover.Root
      open={open}
      onOpenChange={(next) => {
        setOpen(next)
        if (!next) {
          onClose?.()
        }
      }}
    >
      {anchor ? null : (
        <Popover.Trigger
          data-ui="control"
          data-spectro-db-trigger
          title={t("wave.spectro_db_tip")}
          className={cn(
            buttonVariants({ variant: "ghost", size: "xs" }),
            "shrink-0 gap-1 font-mono",
            summary.customised
              ? "border border-accent/35 bg-accent/10 text-accent hover:bg-accent/15"
              : null
          )}
        >
          <span>{summary.label}</span>
          {summary.soloCount > 0 ? (
            <span
              data-spectro-db-solo-count={summary.soloCount}
              title={fill(t("wave.spectro_db_custom_count"), {
                n: String(summary.soloCount),
              })}
              className="inline-flex items-center gap-1 font-mono text-micro leading-none text-accent tabular-nums"
            >
              <span className="size-1.5 rounded-full bg-accent" />
              {summary.soloCount}
            </span>
          ) : null}
          <ChevronDownIcon className="text-muted-foreground" />
        </Popover.Trigger>
      )}
      <Popover.Portal>
        <Popover.Positioner
          anchor={anchor}
          align={anchor ? "end" : "start"}
          sideOffset={2}
          className={POSITIONER}
        >
          <Popover.Popup
            className={cn(POPUP, "w-84 p-2.5")}
            data-spectro-db-menu
            finalFocus={anchor}
          >
            {open ? <SpectroSettingsManager /> : null}
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  )
}
