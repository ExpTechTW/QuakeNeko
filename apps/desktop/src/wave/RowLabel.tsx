import {
  memo,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  type PointerEvent as ReactPointerEvent,
  type RefObject,
} from "react"

import type { RowKind } from "@/engine/client.ts"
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
 * line (rate, scale, spectrogram window, coverage caption, and the channel
 * state's reason with its level's icon unless it is ready), the channel
 * settings popover and the height handle. The bar's colour is the state's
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
  meta,
  customWinS,
  caption,
  qcReason,
  hasLocation,
  hasResponse,
  status,
  issues,
  indicatorTip,
  kind,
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
  meta: string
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
  const qcTip = qcReason
    ? fill(t("wave.status_line"), {
        status: t("wave.status_anomaly"),
        detail: t(`qc.reason_${qcReason}`),
      })
    : null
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
        if (
          ev.target instanceof Element &&
          ev.target.closest(
            'button, input, select, textarea, [data-ui="control"]'
          )
        ) {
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
                failed || qcReason ? "text-danger" : "text-foreground"
              )}
            >
              {parts.station}
            </span>
            {parts.channel ? (
              <span data-row-channel className="truncate font-mono text-dim">
                {parts.channel}
              </span>
            ) : null}
            {qcReason ? (
              <span
                data-row-qc-badge
                title={qcTip ?? undefined}
                className="shrink-0 rounded-[2px] bg-danger/20 px-1 font-mono text-[9px] leading-tight font-semibold text-danger"
              >
                QC
              </span>
            ) : null}
            {spinner ? (
              <Spinner className="size-2.5 self-center text-muted-foreground" />
            ) : null}
          </span>
          <span className="flex min-w-0 items-center gap-1 text-[10px] leading-[13px] whitespace-nowrap text-muted-foreground">
            <span data-row-meta className="min-w-0 truncate font-mono">
              <span>{meta}</span>
              {customWinS !== undefined ? (
                <span data-row-spectro-window className="text-accent/90">
                  {" · "}
                  {formatSpectroWindowS(customWinS)}
                </span>
              ) : null}
              {caption ? (
                <span
                  data-row-caption={caption}
                  className={caption === "failed" ? "text-danger" : undefined}
                >
                  {" · "}
                  {t(CAPTION_KEY[caption])}
                </span>
              ) : null}
            </span>
            {status !== "ready" ? (
              <span
                data-row-reason={status}
                className="inline-flex max-w-[60%] shrink-0 items-center gap-0.5"
              >
                <StatusIcon
                  level={CHANNEL_STATUS_META[status].level}
                  className="size-2.5"
                />
                <span className="truncate">{t(`wave.reason_${status}`)}</span>
              </span>
            ) : null}
          </span>
        </div>
      </div>
      <ChannelSettingsPopover
        nslc={nslc}
        label={rowLabel(nslc)}
        kind={kind}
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
