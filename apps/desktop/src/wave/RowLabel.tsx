import {
  memo,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  type PointerEvent as ReactPointerEvent,
  type RefObject,
} from "react"

import { isQcFault, type RowKind } from "@/engine/client.ts"
import { fill } from "@/i18n/index.ts"
import { useEngine, useLocale } from "@/state/provider.tsx"
import type { SelectMode } from "@/state/workspace.ts"
import { StatusIcon } from "@/components/StatusIcon.tsx"
import { FOCUS_RING } from "@/components/ui/focus-ring.ts"
import { Spinner } from "@/components/ui/spinner.tsx"
import { cn } from "cn"
import { rowLabel, rowParts, type CoverageCaption } from "./interact.ts"
import { CHANNEL_STATUS_META, type ChannelHealthStatus } from "./rows.ts"
import {
  formatSpectroWindowS,
  type SpectroDbRange,
  type SpectroPalette,
} from "./spectro.ts"
import { ChannelSettingsPopover } from "./SpectroDbControl.tsx"
import { CAPTION_KEY, selectMode } from "./stageGeometry.ts"

/** What a row label calls back into the stage with (see `rowActions`). */
export interface RowLabelActions {
  pointerDown(
    down: ReactPointerEvent<HTMLDivElement>,
    nslc: string,
    index: number
  ): void
  pointerMove(move: ReactPointerEvent<HTMLDivElement>): void
  finishDrag(end: ReactPointerEvent<HTMLDivElement>, commit: boolean): void
  click(nslc: string, mode: SelectMode): void
  settingsOpenChange(nslc: string, open: boolean): void
  resizeStart(ev: ReactPointerEvent<HTMLDivElement>, index: number): void
  resizeMove(ev: ReactPointerEvent<HTMLDivElement>): void
  resizeEnd(ev: ReactPointerEvent<HTMLDivElement>): void
  resizeCancel(ev: ReactPointerEvent<HTMLDivElement>): void
  resizeReset(): void
}

/**
 * One row of the label column: station and channel, status bar, the second
 * line (the channel state's reason with its level's icon unless it is ready,
 * a coverage caption, then the rate and spectrogram window; the reason never
 * gives way to the rate, at any density), the scale with its unit on a third
 * line (`scaleLine`), the channel settings popover and the height handle. A
 * row too short for a third line puts the scale on the second, right after
 * the state's icon (its words go to the tooltip and to screen readers): the
 * unit is never cut off. The bar's colour is the state's
 * level (`CHANNEL_STATUS_META`); the reason says which state it is. Memoised on plain values and one
 * stable callback object, so the stage's live overlay renders (up to 10 a
 * second) leave the labels and their popovers alone. The `tabStop` label is
 * the column's one Tab stop; Enter or Space on a label clicks it.
 */
export const RowLabel = memo(function RowLabel({
  nslc,
  index,
  rowPx,
  selected,
  tabStop,
  dragging,
  rowCount,
  errorTip,
  failed,
  spinner,
  scale,
  meta,
  metaTip,
  scaleLine,
  customWinS,
  caption,
  qcReason,
  hasLocation,
  hasResponse,
  status,
  issues,
  indicatorTip,
  kind,
  drawnSpectro,
  barLines,
  rate,
  autoMin,
  autoMax,
  palette,
  globalRange,
  customRange,
  globalWindowS,
  customWindowS,
  lat,
  lon,
  settingsOpen,
  actions,
}: {
  nslc: string
  index: number
  rowPx: number
  selected: boolean
  /** The label column's Tab stop: the first selected row, else the first. */
  tabStop: boolean
  dragging: boolean
  rowCount: number
  /** The read failure, shown as the label's tooltip. */
  errorTip: string | null
  failed: boolean
  spinner: boolean
  /** `±3.5k counts`; null on rows without an amplitude axis. */
  scale: string | null
  /** The rate, `20 Hz`. */
  meta: string
  /** Scale and rate together, for the second line's tooltip. */
  metaTip: string
  /** The row has room for the scale on a line of its own. */
  scaleLine: boolean
  customWinS: number | undefined
  caption: CoverageCaption | null
  qcReason: string | null
  hasLocation: boolean
  hasResponse: boolean
  status: ChannelHealthStatus
  /** Every active issue, comma separated. */
  issues: string
  indicatorTip: string
  kind: RowKind
  /** The frame draws this row as a spectrogram. */
  drawnSpectro: boolean
  /** Micro lines the colour bar has room for (`colourBarLines`). */
  barLines: number
  rate: number
  autoMin: number
  autoMax: number
  palette: SpectroPalette
  globalRange: SpectroDbRange
  customRange: SpectroDbRange | undefined
  globalWindowS: number
  customWindowS: number | undefined
  lat: number | null
  lon: number | null
  settingsOpen: boolean
  actions: RefObject<RowLabelActions | null>
}) {
  const { t } = useLocale()
  const engine = useEngine()
  const parts = rowParts(nslc)
  const coords = useMemo(
    () => (lat !== null && lon !== null ? { lat, lon } : null),
    [lat, lon]
  )
  const onSettingsOpenChange = useCallback(
    (open: boolean) => actions.current?.settingsOpenChange(nslc, open),
    [actions, nslc]
  )
  // A fault is danger; teleseismic waves on a healthy instrument are warn.
  const qcFault = isQcFault(qcReason)
  const qcTip = qcReason
    ? fill(t("wave.status_line"), {
        status: t(qcFault ? "wave.status_anomaly" : "wave.status_teleseismic"),
        detail: t(`qc.reason_${qcReason}`),
      })
    : null
  // The second line: the state's reason first (never cut short by the
  // rate), then a coverage caption, then the rate in the room left; the
  // line's tooltip says all of it. The scale has the third line, or, on a
  // row too short for one, comes right after the state, which then shows as
  // its icon alone.
  const reason = status !== "ready" ? t(`wave.reason_${status}`) : null
  const captionText = caption ? t(CAPTION_KEY[caption]) : null
  const scaleInline = scale !== null && !scaleLine
  const reasonIconOnly = scaleInline && reason !== null
  const lineTip = [
    reason,
    captionText,
    metaTip,
    customWinS !== undefined ? formatSpectroWindowS(customWinS) : null,
  ]
    .filter((part): part is string => part !== null)
    .join(" · ")
  const draggable = rowCount > 1
  // Focus follows the selection the arrow keys move, while it is on a label
  // of this column: the Tab stop moves to the newly selected row.
  const labelRef = useRef<HTMLDivElement>(null)
  useEffect(() => {
    const label = labelRef.current
    const active = document.activeElement
    if (
      selected &&
      tabStop &&
      label !== null &&
      active instanceof HTMLElement &&
      active !== label &&
      active.matches('[role="button"][data-row]') &&
      label.parentElement?.contains(active) === true
    ) {
      label.focus()
    }
  }, [selected, tabStop])
  return (
    <div
      ref={labelRef}
      role="button"
      tabIndex={tabStop ? 0 : -1}
      data-ui="control"
      data-row={nslc}
      data-selected={selected ? "true" : "false"}
      data-dragging={dragging ? "true" : undefined}
      title={errorTip ?? t("wave.label_tip")}
      className={cn(
        "group absolute inset-x-0 flex items-center justify-between gap-1 overflow-hidden border-b border-border/60 pr-1 pl-1.5 select-none focus-visible:z-10",
        FOCUS_RING,
        dragging
          ? "z-20 cursor-grabbing bg-raised/95 ring-1 ring-accent/70"
          : draggable
            ? selected
              ? "cursor-grab bg-raised"
              : "cursor-grab hover:bg-raised/40"
            : selected
              ? "cursor-default bg-raised"
              : "cursor-default hover:bg-raised/40"
      )}
      style={{ top: index * rowPx, height: rowPx }}
      onPointerDown={(down) => actions.current?.pointerDown(down, nslc, index)}
      onPointerMove={(move) => actions.current?.pointerMove(move)}
      onPointerUp={(up) => actions.current?.finishDrag(up, true)}
      onPointerCancel={(cancel) => actions.current?.finishDrag(cancel, false)}
      onClick={(click) => {
        if (
          click.target instanceof Node &&
          !click.currentTarget.contains(click.target)
        ) {
          return
        }
        actions.current?.click(nslc, selectMode(click))
      }}
      onKeyDown={(key) => {
        if (
          (key.key === "Enter" || key.key === " ") &&
          key.target === key.currentTarget &&
          !key.repeat
        ) {
          key.preventDefault()
          actions.current?.click(nslc, selectMode(key))
        }
      }}
      onDoubleClick={(ev) => {
        if (
          ev.target instanceof Node &&
          !ev.currentTarget.contains(ev.target)
        ) {
          return
        }
        // A control inside the label keeps its own double-click. The label
        // is itself `data-ui="control"` (one Tab stop), so it does not count.
        const control =
          ev.target instanceof Element
            ? ev.target.closest(
                'button, input, select, textarea, [data-ui="control"]'
              )
            : null
        if (control !== null && control !== ev.currentTarget) {
          return
        }
        void engine.openHelicorderWindow(nslc).catch(() => undefined)
      }}
    >
      {selected ? (
        <span
          data-row-accent
          className="absolute inset-y-0 left-0 w-[2px] bg-accent"
        />
      ) : null}
      <div className="relative flex min-w-0 flex-1 items-center gap-1.5">
        <span
          data-row-location={hasLocation ? "known" : "unknown"}
          data-row-response={hasResponse ? "known" : "unknown"}
          data-row-status={status}
          data-row-issues={issues}
          data-row-qc={qcReason ?? undefined}
          title={indicatorTip}
          className={cn(
            "h-6 w-[2px] shrink-0 rounded-full",
            CHANNEL_STATUS_META[status].barClass
          )}
        />
        <div className="flex min-w-0 flex-1 flex-col justify-center">
          <span className="flex min-w-0 items-center gap-1 whitespace-nowrap">
            <span
              data-row-station
              className={cn(
                "shrink-0 font-mono",
                failed || qcFault ? "text-danger" : "text-foreground"
              )}
            >
              {parts.station}
            </span>
            {parts.channel ? (
              <span
                data-row-channel
                className="truncate font-mono text-muted-foreground"
              >
                {parts.channel}
              </span>
            ) : null}
            {qcReason ? (
              <span
                data-row-qc-badge
                title={qcTip ?? undefined}
                className={cn(
                  "shrink-0 rounded-[2px] px-1 font-mono text-micro leading-tight font-semibold",
                  qcFault ? "bg-danger/20 text-danger" : "bg-warn/20 text-warn"
                )}
              >
                QC
              </span>
            ) : null}
            {spinner ? (
              <Spinner className="size-2.5 self-center text-muted-foreground" />
            ) : null}
          </span>
          {/* One line; what does not fit wraps below it, out of sight. */}
          <span
            data-row-line2
            title={lineTip}
            className="flex h-[1.3em] min-w-0 flex-wrap content-start items-center gap-x-1 overflow-hidden text-micro leading-[1.3] whitespace-nowrap text-muted-foreground"
          >
            {reason !== null ? (
              <span
                data-row-reason={status}
                data-icon-only={reasonIconOnly ? "true" : undefined}
                title={reasonIconOnly ? reason : undefined}
                className="inline-flex max-w-full shrink-0 items-center gap-0.5"
              >
                <StatusIcon
                  level={CHANNEL_STATUS_META[status].level}
                  className="size-[1em]"
                />
                <span
                  className={reasonIconOnly ? "sr-only" : "min-w-0 truncate"}
                >
                  {reason}
                </span>
              </span>
            ) : null}
            {scaleInline ? (
              <span data-row-scale className="shrink-0 font-mono">
                {scale}
              </span>
            ) : null}
            {caption ? (
              <span
                data-row-caption={caption}
                className={cn(
                  "max-w-full min-w-0 shrink-0 truncate",
                  caption === "failed" && "text-danger"
                )}
              >
                {captionText}
              </span>
            ) : null}
            <span
              data-row-meta
              className={cn(
                "flex-1 truncate font-mono",
                // After a reason or caption, the rate shows whole or not
                // at all: a few letters of it say nothing.
                reason !== null || caption || scaleInline
                  ? "min-w-[5ch]"
                  : "min-w-0"
              )}
            >
              <span>{meta}</span>
              {customWinS !== undefined ? (
                <span data-row-spectro-window className="text-accent/90">
                  {" · "}
                  {formatSpectroWindowS(customWinS)}
                </span>
              ) : null}
            </span>
          </span>
          {scale !== null && scaleLine ? (
            <span
              data-row-scale
              className="h-[1.3em] font-mono text-micro leading-[1.3] whitespace-nowrap text-muted-foreground"
            >
              {scale}
            </span>
          ) : null}
        </div>
      </div>
      <ChannelSettingsPopover
        nslc={nslc}
        label={rowLabel(nslc)}
        kind={kind}
        drawnSpectro={drawnSpectro}
        barLines={barLines}
        rowCount={rowCount}
        rate={rate}
        autoMin={autoMin}
        autoMax={autoMax}
        palette={palette}
        globalRange={globalRange}
        customRange={customRange}
        globalWindowS={globalWindowS}
        customWindowS={customWindowS}
        coords={coords}
        open={settingsOpen}
        onOpenChange={onSettingsOpenChange}
      />
      <div
        data-ui="control"
        data-row-resize-handle
        title={t("wave.row_height_resize_tip")}
        className="absolute inset-x-0 bottom-0 z-20 h-[5px] cursor-ns-resize transition-colors hover:bg-accent/55"
        onPointerDown={(ev) => actions.current?.resizeStart(ev, index)}
        onPointerMove={(ev) => actions.current?.resizeMove(ev)}
        onPointerUp={(ev) => actions.current?.resizeEnd(ev)}
        onPointerCancel={(ev) => actions.current?.resizeCancel(ev)}
        onClick={(ev) => ev.stopPropagation()}
        onDoubleClick={(ev) => {
          ev.stopPropagation()
          actions.current?.resizeReset()
        }}
      />
    </div>
  )
})
