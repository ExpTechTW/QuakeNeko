import { useCallback, useMemo } from "react"
import { PauseIcon, PlayIcon } from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { Segmented, SegmentedItem } from "@/components/ui/segmented.tsx"
import type {
  TsunamiCatalog,
  TsunamiOutcome,
  TsunamiRunView,
  TsunamiSetup,
} from "@/engine/tsunami.ts"
import type { TsunamiClient } from "@/engine/tsunamiClient.ts"
import { localStamp } from "@/event/format.ts"
import type { ThemeName } from "@/lib/tokens.ts"
import { useLocale } from "@/state/provider.tsx"
import type { FieldCache } from "./fieldCache.ts"
import { sourceArea } from "./geo.ts"
import { parseNumber } from "./form.ts"
import { Legend } from "./Legend.tsx"
import type { MapMarks } from "./mapLayers.ts"
import { heightText, MarkTip, PointerReadout } from "./MapReadout.tsx"
import {
  LAYERS,
  layerMarks,
  type Layer,
  type MarkKind,
  type ResultView,
  type Tab,
} from "./tabs.ts"
import { afterText, floodsLand } from "./text.ts"
import { TsunamiMap } from "./TsunamiMap.tsx"
import { useLiveScene, useResultScene } from "./useFields.ts"
import { usePlayback } from "./usePlayback.ts"

/** The marks of a tab: what it is about to compute, or what it found. */
function marksOf(
  tab: Tab,
  setup: TsunamiSetup | null,
  outcome: TsunamiOutcome | null,
  shows: (kind: MarkKind) => boolean
): MapMarks {
  const lat = setup?.lat ?? parseNumber(tab.draft.numbers.lat.text)
  const lon = setup?.lon ?? parseNumber(tab.draft.numbers.lon.text)
  const of = <T,>(kind: MarkKind, list: readonly T[] | undefined) =>
    list === undefined || !shows(kind) ? [] : list
  return {
    epicentre: lat === null || lon === null ? null : { lat, lon },
    faults: setup?.faults ?? [],
    grids: setup?.grids.map(({ area }) => area) ?? [],
    coast: of("coast", outcome?.coast),
    zones: of("zones", outcome?.zones),
    gauges: of("gauges", outcome?.gauges),
  }
}

/** How many marks of each kind stand on a layer, shown or switched off. */
function markCounts(
  layer: Layer,
  outcome: TsunamiOutcome | null
): Record<MarkKind, number> {
  const count = (kind: MarkKind) =>
    layerMarks(layer).includes(kind) ? (outcome?.[kind].length ?? 0) : 0
  return {
    coast: count("coast"),
    zones: count("zones"),
    gauges: count("gauges"),
  }
}

/** The strongest value of a whole layer, for its key. */
function highestText(
  layer: Layer,
  outcome: TsunamiOutcome | null
): string | null {
  switch (layer) {
    case "max_eta":
      return outcome && heightText(outcome.limits.max_eta)
    case "max_speed":
      return outcome && heightText(outcome.limits.max_speed)
    case "uplift":
      return outcome && heightText(outcome.limits.uplift_max)
    default:
      return null
  }
}

/** Steps through the moments of the wave field. */
function Playback({
  outcome,
  frame,
  ready,
  onFrame,
  offsetSeconds,
}: {
  outcome: TsunamiOutcome
  frame: number
  ready: boolean
  onFrame: (frame: number) => void
  offsetSeconds: number
}) {
  const { t } = useLocale()
  const { frames, setup } = outcome
  const { playing, toggle, stop } = usePlayback({
    frames: frames.length,
    frame,
    ready,
    onFrame,
  })
  const seconds = frames[frame] ?? 0
  const label = t(playing ? "tsunami.pause" : "tsunami.play")
  const clock =
    setup.time === null
      ? ""
      : ` · ${localStamp(setup.time + seconds, offsetSeconds).slice(5, 16)}`
  return (
    <div
      data-tsunami-playback
      className="flex shrink-0 items-center gap-2 border-t bg-panel px-2 py-1"
    >
      <Button
        size="icon"
        variant="outline"
        data-tsunami-play
        aria-label={label}
        title={label}
        onClick={toggle}
      >
        {playing ? <PauseIcon /> : <PlayIcon />}
      </Button>
      <input
        type="range"
        min={0}
        max={Math.max(0, frames.length - 1)}
        step={1}
        value={frame}
        aria-label={t("tsunami.moment")}
        aria-valuetext={`T+${afterText(seconds)}`}
        className="min-w-0 flex-1 accent-(--accent)"
        onChange={(event) => {
          stop()
          onFrame(Number(event.target.value))
        }}
      />
      <span
        data-tsunami-moment
        className="shrink-0 font-mono text-ui-sm tabular-nums"
      >
        T+{afterText(seconds)}
        <span className="text-muted-foreground">{clock}</span>
      </span>
    </div>
  )
}

/** The map of the active tab with its layers, key and readouts. */
export function Stage({
  tab,
  run,
  setup,
  outcome,
  client,
  cache,
  catalog,
  theme,
  offsetSeconds,
  onView,
}: {
  tab: Tab
  run: TsunamiRunView | undefined
  setup: TsunamiSetup | null
  outcome: TsunamiOutcome | null
  client: TsunamiClient
  cache: FieldCache
  catalog: TsunamiCatalog | null
  theme: ThemeName
  offsetSeconds: number
  onView: (patch: Partial<ResultView>) => void
}) {
  const { t } = useLocale()
  const { layer, frame, hidden } = tab.view
  const live = useLiveScene(client, run)
  const result = useResultScene(cache, outcome, layer, frame)
  const shown = outcome === null ? live : result.shown
  // Another layer's picture stays until its own is read, with its own key.
  const shownLayer =
    outcome === null
      ? ("surface" as const)
      : (LAYERS.find((id) => shown?.key === `${outcome.id}/${id}`) ?? layer)
  const marks = useMemo(
    () =>
      marksOf(
        tab,
        setup,
        outcome,
        (kind) =>
          layerMarks(shownLayer).includes(kind) && !hidden.includes(kind)
      ),
    [tab, setup, outcome, hidden, shownLayer]
  )
  const area = setup?.grids[0]?.area ?? null
  // What the sea floor did fits in a corner of the area the wave crosses.
  const atSource = shownLayer === "uplift" || shownLayer === "initial"
  const faults = setup?.faults
  const focus = useMemo(
    () => (atSource && faults ? sourceArea(faults) : area),
    [atSource, faults, area]
  )
  const fitKey = `${tab.key} ${
    area === null
      ? ""
      : [area.west, area.east, area.south, area.north]
          .map((v) => v.toFixed(1))
          .join(" ")
  }`
  const onFrame = useCallback(
    (next: number) => onView({ frame: next }),
    [onView]
  )
  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col">
      {outcome === null ? null : (
        <div className="flex shrink-0 items-center gap-2 overflow-x-auto border-b bg-panel px-2 py-1">
          <Segmented
            aria-label={t("tsunami.layer")}
            value={layer}
            className="flex items-center gap-0.5"
          >
            {LAYERS.map((id) => (
              <SegmentedItem
                key={id}
                value={id}
                data-tsunami-layer={id}
                onClick={() => onView({ layer: id })}
              >
                {t(`tsunami.layer_${id}`)}
              </SegmentedItem>
            ))}
          </Segmented>
        </div>
      )}
      <TsunamiMap
        theme={theme}
        scene={shown?.scene ?? null}
        marks={marks}
        area={focus}
        fitKey={fitKey}
      >
        {(pointer) => (
          <>
            {shown !== null && shownLayer === "surface" ? (
              <span
                data-tsunami-shown={shown.frame}
                className="absolute top-2 left-2 rounded-[3px] border bg-popover/95 px-1.5 py-0.5 font-mono text-ui-sm"
              >
                T+{afterText(shown.timeS)}
              </span>
            ) : null}
            {result.error !== null ? (
              <span
                role="alert"
                className="absolute top-2 left-2 rounded-[3px] border border-danger/40 bg-popover px-2 py-1 text-ui-sm text-danger"
              >
                {result.error}
              </span>
            ) : null}
            {shown !== null ? (
              <Legend
                title={t(`tsunami.legend_${shownLayer}`)}
                highest={highestText(shownLayer, outcome)}
                scale={shown.scene.scale}
                theme={theme}
                floods={floodsLand(catalog, outcome?.setup.model)}
                marks={markCounts(shownLayer, outcome)}
                hidden={hidden}
                onToggle={(kind) =>
                  onView({
                    hidden: hidden.includes(kind)
                      ? hidden.filter((other) => other !== kind)
                      : [...hidden, kind],
                  })
                }
              />
            ) : null}
            <PointerReadout
              pointer={pointer}
              scene={shown?.scene ?? null}
              layer={shownLayer}
            />
            <MarkTip pointer={pointer} outcome={outcome} theme={theme} />
          </>
        )}
      </TsunamiMap>
      {outcome !== null && layer === "surface" ? (
        <Playback
          outcome={outcome}
          frame={frame}
          ready={
            shown?.key === `${outcome.id}/surface` && shown.frame === frame
          }
          onFrame={onFrame}
          offsetSeconds={offsetSeconds}
        />
      ) : null}
    </div>
  )
}
