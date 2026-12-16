import { memo, useMemo, type ReactNode } from "react"
import { Menu } from "@base-ui/react/menu"
import { Popover } from "@base-ui/react/popover"
import {
  ArrowUpDownIcon,
  ChevronDownIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  MinusIcon,
  PlusIcon,
  SparklesIcon,
  Undo2Icon,
} from "lucide-react"

import { Button, buttonVariants } from "@/components/ui/button.tsx"
import { Segmented, SegmentedItem } from "@/components/ui/segmented.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type { MessageView, RowKind } from "@/engine/client.ts"
import {
  autoPickCommand,
  disabledReason,
  runningSection,
  suggestedAction,
} from "@/event/panel.ts"
import { fill } from "@/i18n/index.ts"
import { ChannelPresetMenu } from "@/shell/ChannelPresetMenu.tsx"
import {
  useActions,
  useAppMode,
  useEngineNow,
  useEventActions,
  useLocale,
  useSessionSelector,
  useSessionStore,
  useWorkspace,
  useWorkspaceStore,
} from "@/state/provider.tsx"
import { useConfig } from "@/state/config.ts"
import { usePrefsActions } from "@/state/prefs.ts"
import { windowSpan } from "@/state/workspace.ts"
import { cn } from "cn"
import { CHECK, ITEM, LABEL, POPUP, POSITIONER } from "./menu.ts"
import {
  clampRowHeightPx,
  commonKind,
  epicentreOf,
  ROW_HEIGHT_PRESETS,
  ROW_MAX_PX,
  ROW_MIN_PX,
  ROW_STEP_PX,
  sameOrder,
  sortRows,
  VIEW_KINDS,
  type SortOrder,
} from "./rows.ts"
import { formatSpan, presetIndex, SPAN_PRESETS } from "./span.ts"
import { FilterControl } from "./FilterControl.tsx"
import { SpectroDbControl } from "./SpectroDbControl.tsx"

function Separator() {
  return <span aria-hidden className="mx-1 h-4 w-px shrink-0 bg-border" />
}

/** A message as a string the store can compare, `null` for none. */
function messageKey(message: MessageView | null): string | null {
  return message === null ? null : JSON.stringify(message)
}

/** A disabled button shows no tooltip of its own; the reason sits on a wrapper. */
function Why({
  reason,
  children,
}: {
  reason: string | null
  children: ReactNode
}) {
  return (
    <span className="inline-flex shrink-0" title={reason ?? undefined}>
      {children}
    </span>
  )
}

/**
 * The wave pane toolbar (docs/DESIGN.md, "Wave pane"): time, live, view,
 * filter, pick and sort, left to right. It takes no props and reads only the
 * slices it shows, so the pane redrawing for each event push leaves it be.
 */
export const WaveToolbar = memo(function WaveToolbar() {
  const { t } = useLocale()
  const mode = useAppMode()
  const actions = useActions()
  const events = useEventActions()
  const store = useWorkspaceStore()
  const now = useEngineNow()
  const timeWindow = useWorkspace((state) => state.window)
  const canBack = useWorkspace((state) => state.history.length > 0)
  const armed = useWorkspace((state) => state.armed)
  const rows = useWorkspace((state) => state.rows)
  const selection = useWorkspace((state) => state.selection)
  // The engine keeps both for every window (docs/STATE.md P12).
  const pickDisplay = useConfig((view) => view.display.pick_display)
  const pickMethod = useConfig((view) => view.locate.method)
  const prefs = usePrefsActions()
  const sessions = useSessionStore()
  // Only what the toolbar shows, as primitives: a moving pick, a progress
  // tick or a history fetch's progress does not redraw it.
  const pending = useSessionSelector((state) => state.event?.pending ?? null)
  const autopickHeldKey = useSessionSelector((state) =>
    messageKey(state.event?.prerequisites.autopick ?? null)
  )
  const autopickHeld = useMemo(
    () =>
      autopickHeldKey === null
        ? null
        : (JSON.parse(autopickHeldKey) as MessageView),
    [autopickHeldKey]
  )
  const suggestsAutopick = useSessionSelector(
    (state) =>
      state.event === null || suggestedAction(state.event) === "autopick"
  )
  const hasEpicentre = useSessionSelector(
    (state) => epicentreOf(state.event) !== null
  )
  const showsPhases = useSessionSelector(
    (state) =>
      state.event !== null &&
      (state.event.origin !== null || state.event.picks.length > 0)
  )
  const mseedT0 = useSessionSelector((state) => state.mseed?.t0 ?? null)
  const mseedT1 = useSessionSelector((state) => state.mseed?.t1 ?? null)
  const historyReady = useSessionSelector(
    (state) => state.history?.state === "ready"
  )
  const historyT0 = useSessionSelector((state) => state.history?.t0 ?? null)
  const historyT1 = useSessionSelector((state) => state.history?.t1 ?? null)
  const locked = pending !== null
  const live = timeWindow.kind === "live"
  const span = windowSpan(timeWindow)
  const hasPartialSelection =
    selection.length > 0 && selection.length < rows.length
  const hasSpectro = rows.some((row) => row.kind === "spectrogram")
  const viewTargets = hasPartialSelection
    ? selection
    : rows.map((row) => row.nslc)
  const kind = commonKind(rows, viewTargets)
  const withKey = (label: string, key: string) =>
    fill(t("wave.with_key"), { label, key })

  function applySpan(seconds: number) {
    const current = store.getState().window
    if (current.kind === "live") {
      actions.setWindow({ kind: "live", span_s: seconds }, { push: true })
      return
    }
    const mid = (current.t0 + current.t1) / 2
    actions.setWindow(
      { kind: "fixed", t0: mid - seconds / 2, t1: mid + seconds / 2 },
      { push: true, now: now() }
    )
  }

  function sort(order: SortOrder) {
    const session = sessions.getState()
    const context = {
      stations: session.stations,
      epicentre: epicentreOf(session.event),
      picks: session.event?.picks ?? [],
    }
    store.update((state) => {
      const next = sortRows(state.rows, order, context)
      if (sameOrder(next, state.rows)) {
        return state
      }
      const chosen = new Set(state.selection)
      return {
        ...state,
        rows: next,
        selection: next
          .filter((row) => chosen.has(row.nslc))
          .map((row) => row.nslc),
      }
    })
  }

  const viewReason = rows.length === 0 ? t("wave.view_need_rows") : null
  const preset = presetIndex(span)
  const showAutoPick = mode === "manual" && (mseedT0 !== null || historyReady)
  const activeRun = runningSection(pending)
  const locating = activeRun === "locate" || activeRun === "magnitude"
  const autoCmd = showAutoPick
    ? autoPickCommand({ rows, window: timeWindow }, pickMethod, now())
    : null
  const autoReason = showAutoPick
    ? disabledReason(
        "picks",
        pending,
        autopickHeld,
        t,
        autoCmd && "reason" in autoCmd ? autoCmd.reason : null
      )
    : null
  const autoDisabled =
    locked || autopickHeld !== null || (autoCmd !== null && "reason" in autoCmd)
  const autoPrimary = showAutoPick && suggestsAutopick

  return (
    <div
      role="toolbar"
      aria-label={t("wave.toolbar")}
      data-wave-toolbar
      className="flex min-h-[30px] shrink-0 flex-wrap items-center gap-x-0.5 gap-y-1 border-b bg-panel py-1 pr-2 pl-2.5"
    >
      <Button
        data-ui="control"
        data-pan="back"
        size="icon"
        variant="ghost"
        aria-label={t("wave.pan_back")}
        title={t("wave.pan_back")}
        onClick={() => actions.pan(-0.2, now())}
      >
        <ChevronLeftIcon />
      </Button>
      <Why reason={live ? t("wave.pan_forward_live") : null}>
        <Button
          data-ui="control"
          data-pan="forward"
          size="icon"
          variant="ghost"
          aria-label={t("wave.pan_forward")}
          title={t("wave.pan_forward")}
          disabled={live}
          onClick={() => actions.pan(0.2, now())}
        >
          <ChevronRightIcon />
        </Button>
      </Why>
      <Button
        data-ui="control"
        data-zoom="out"
        size="icon"
        variant="ghost"
        aria-label={t("wave.zoom_out")}
        title={t("wave.zoom_out")}
        onClick={() => actions.zoom(2, now())}
      >
        <MinusIcon />
      </Button>
      <Menu.Root>
        <Menu.Trigger
          data-ui="control"
          data-span
          aria-label={t("wave.span")}
          title={t("wave.span")}
          className={cn(
            buttonVariants({ variant: "ghost", size: "xs" }),
            "min-w-[64px] justify-between font-mono"
          )}
        >
          {formatSpan(span, t)}
          <ChevronDownIcon className="text-dim" />
        </Menu.Trigger>
        <Menu.Portal>
          <Menu.Positioner align="start" sideOffset={2} className={POSITIONER}>
            <Menu.Popup className={POPUP} data-span-menu>
              <Menu.RadioGroup
                value={preset >= 0 ? SPAN_PRESETS[preset] : null}
                onValueChange={(value: number) => applySpan(value)}
              >
                {SPAN_PRESETS.map((seconds) => (
                  <Menu.RadioItem
                    key={seconds}
                    value={seconds}
                    closeOnClick
                    data-span-preset={seconds}
                    className={ITEM}
                  >
                    <span className={CHECK}>
                      <Menu.RadioItemIndicator>✓</Menu.RadioItemIndicator>
                    </span>
                    <span className="font-mono">{formatSpan(seconds, t)}</span>
                  </Menu.RadioItem>
                ))}
              </Menu.RadioGroup>
            </Menu.Popup>
          </Menu.Positioner>
        </Menu.Portal>
      </Menu.Root>
      <Button
        data-ui="control"
        data-zoom="in"
        size="icon"
        variant="ghost"
        aria-label={t("wave.zoom_in")}
        title={t("wave.zoom_in")}
        onClick={() => actions.zoom(0.5, now())}
      >
        <PlusIcon />
      </Button>
      <Why reason={canBack ? null : t("wave.back_empty")}>
        <Button
          data-ui="control"
          data-history-back
          size="icon"
          variant="ghost"
          aria-label={t("wave.back")}
          title={t("wave.back")}
          disabled={!canBack}
          onClick={() => actions.back()}
        >
          <Undo2Icon />
        </Button>
      </Why>
      <Separator />
      {mode === "live" ? (
        live ? (
          <span
            data-ui="label"
            data-live
            title={t("wave.live_tip")}
            className="flex h-[22px] shrink-0 items-center gap-1.5 px-1.5 whitespace-nowrap text-foreground"
          >
            <span aria-hidden className="size-1.5 rounded-full bg-live" />
            {t("waves.live")}
          </span>
        ) : (
          <Button
            data-ui="control"
            data-go-live
            size="xs"
            variant="outline"
            title={t("wave.back_to_live_tip")}
            onClick={() => events.returnToLive()}
          >
            <span aria-hidden className="size-1.5 rounded-full bg-dim" />
            {t("waves.back_to_live")}
          </Button>
        )
      ) : historyReady && historyT0 !== null && historyT1 !== null ? (
        <Button
          data-ui="control"
          data-fit-history
          size="xs"
          variant="outline"
          title={t("history.fit_range_tip")}
          onClick={() =>
            actions.setWindow(
              { kind: "fixed", t0: historyT0, t1: historyT1 },
              { push: true }
            )
          }
        >
          {t("file.fit_range")}
        </Button>
      ) : mseedT0 !== null && mseedT1 !== null ? (
        <Button
          data-ui="control"
          data-fit-mseed
          size="xs"
          variant="outline"
          title={t("file.fit_range_tip")}
          onClick={() =>
            actions.setWindow(
              { kind: "fixed", t0: mseedT0, t1: mseedT1 },
              { push: true }
            )
          }
        >
          {t("file.fit_range")}
        </Button>
      ) : null}
      <Separator />
      <Why
        reason={viewReason ?? (kind === "mixed" ? t("wave.view_mixed") : null)}
      >
        <div
          data-view-kinds
          data-mixed={kind === "mixed" ? "true" : "false"}
          className="flex shrink-0 items-center rounded-[3px] border p-px"
        >
          <Segmented<RowKind>
            aria-label={t("wave.view")}
            value={kind === "mixed" ? null : kind}
            disabled={viewReason !== null}
            className="flex items-center"
          >
            {VIEW_KINDS.map((item) => (
              <SegmentedItem
                key={item.kind}
                value={item.kind}
                variant="ghost"
                data-ui="control"
                data-view-kind={item.kind}
                className="h-5 w-6 px-0 font-mono"
                aria-label={t(item.label)}
                title={
                  viewReason ? undefined : withKey(t(item.label), item.key)
                }
                onClick={() => {
                  const current = store.getState()
                  if (
                    current.selection.length > 0 &&
                    current.selection.length < current.rows.length
                  ) {
                    actions.setKind(current.selection, item.kind)
                  } else {
                    actions.setAllKind(item.kind)
                  }
                }}
              >
                {item.letter}
              </SegmentedItem>
            ))}
          </Segmented>
          {rows.length > 1 ? (
            <>
              <span
                aria-hidden
                className="mx-0.5 h-3.5 w-px shrink-0 bg-border"
              />
              <Button
                data-ui="control"
                data-view-scope={hasPartialSelection ? "selected" : "all"}
                size="xs"
                variant="ghost"
                className={cn(
                  "h-5 px-1.5 text-[11px]",
                  hasPartialSelection ? "text-accent" : "text-muted-foreground"
                )}
                title={
                  hasPartialSelection
                    ? t("wave.view_scope_selected_tip")
                    : t("wave.view_scope_all_tip")
                }
                onClick={() => {
                  if (hasPartialSelection) {
                    actions.clearSelection()
                  } else if (rows[0]) {
                    actions.select(rows[0].nslc, "only")
                  }
                }}
              >
                {hasPartialSelection
                  ? fill(t("wave.view_scope_selected"), {
                      n: String(selection.length),
                    })
                  : t("wave.view_scope_all")}
              </Button>
            </>
          ) : null}
        </div>
      </Why>
      <Separator />
      <WaveFilterControl />
      {hasSpectro ? <SpectroDbControl /> : null}
      <Separator />
      {mode === "manual" ? (
        <Why reason={locked ? t("events.busy") : null}>
          <Segmented<"P" | "S">
            aria-label={t("wave.picks")}
            value={armed}
            disabled={locked}
            className="flex shrink-0 items-center gap-0.5"
          >
            {(["P", "S"] as const).map((phase) => (
              <SegmentedItem
                key={phase}
                value={phase}
                variant="ghost"
                data-ui="control"
                data-pick-tool={phase}
                className={cn(
                  "w-6 px-0 font-mono",
                  phase === "P" ? "text-phase-p" : "text-phase-s"
                )}
                title={locked ? undefined : withKey(t("waves.arm_tip"), phase)}
                onClick={() => actions.setArmed(armed === phase ? null : phase)}
              >
                {phase}
              </SegmentedItem>
            ))}
          </Segmented>
        </Why>
      ) : null}
      {showAutoPick ? (
        <Why reason={autoDisabled ? autoReason : null}>
          <Button
            data-ui="control"
            data-action="autopick"
            data-primary={autoPrimary ? "" : undefined}
            data-running={activeRun === "picks" ? "" : undefined}
            size="xs"
            variant={autoPrimary ? "default" : "outline"}
            disabled={autoDisabled}
            title={
              autoDisabled
                ? undefined
                : fill(t("event.autopick_hint"), { rows: String(rows.length) })
            }
            className="ml-0.5 gap-1 px-2 text-[11px] font-medium"
            onClick={() => {
              const current = store.getState()
              const next = autoPickCommand(current, pickMethod, now())
              if (!("cmd" in next)) {
                return
              }
              const ev = sessions.getState().event
              const isManualPick = (p: { source: string; method: string }) =>
                p.source === "Manual" || p.method === "manual"
              const manualCount =
                (ev?.picks.filter(isManualPick).length ?? 0) +
                (ev?.other_picks.filter(isManualPick).length ?? 0)
              if (manualCount > 0) {
                actions.openModal({
                  kind: "confirm_autopick",
                  manualCount,
                  cmd: next.cmd,
                })
                return
              }
              events.command(next.cmd)
            }}
          >
            {activeRun === "picks" ? (
              <Spinner className="size-3 shrink-0" />
            ) : (
              <SparklesIcon className="size-3 shrink-0" />
            )}
            <span>{t("inspector.run_auto")}</span>
          </Button>
        </Why>
      ) : null}
      {mode === "manual" && locating ? (
        <span
          data-ui="label"
          data-auto-locating
          className="ml-1 inline-flex h-[22px] shrink-0 items-center gap-1 rounded-[3px] border border-accent/40 bg-accent/10 px-1.5 text-[11px] text-accent"
        >
          <Spinner className="size-3 shrink-0" />
          <span>{t("event.auto_locating")}</span>
        </span>
      ) : null}
      <Menu.Root>
        <Menu.Trigger
          data-ui="control"
          data-pick-display={pickDisplay}
          title={t("wave.picks_tip")}
          className={buttonVariants({ variant: "ghost", size: "xs" })}
        >
          {t("wave.picks")}
          <ChevronDownIcon className="text-dim" />
        </Menu.Trigger>
        <Menu.Portal>
          <Menu.Positioner align="start" sideOffset={2} className={POSITIONER}>
            <Menu.Popup className={POPUP} data-pick-display-menu>
              <Menu.Group>
                <Menu.GroupLabel className={LABEL}>
                  {t("wave.picks_show")}
                </Menu.GroupLabel>
                <Menu.RadioGroup
                  value={pickDisplay}
                  onValueChange={(value: "current" | "all") =>
                    void prefs.setDisplay({ pick_display: value })
                  }
                >
                  {(["current", "all"] as const).map((value) => (
                    <Menu.RadioItem
                      key={value}
                      value={value}
                      closeOnClick
                      data-pick-display-item={value}
                      className={ITEM}
                    >
                      <span className={CHECK}>
                        <Menu.RadioItemIndicator>✓</Menu.RadioItemIndicator>
                      </span>
                      {t(
                        value === "current"
                          ? "wave.picks_current"
                          : "wave.picks_all"
                      )}
                    </Menu.RadioItem>
                  ))}
                </Menu.RadioGroup>
              </Menu.Group>
            </Menu.Popup>
          </Menu.Positioner>
        </Menu.Portal>
      </Menu.Root>
      <Separator />
      <Menu.Root>
        <Menu.Trigger
          data-ui="control"
          data-sort
          className={buttonVariants({ variant: "ghost", size: "xs" })}
        >
          {t("wave.sort")}
          <ChevronDownIcon className="text-dim" />
        </Menu.Trigger>
        <Menu.Portal>
          <Menu.Positioner align="start" sideOffset={2} className={POSITIONER}>
            <Menu.Popup className={POPUP} data-sort-menu>
              <Menu.Item
                data-sort-by="station"
                className={ITEM}
                onClick={() => sort("station")}
              >
                {t("wave.sort_station")}
              </Menu.Item>
              <Menu.Item
                data-sort-by="distance"
                className={cn(
                  ITEM,
                  hasEpicentre ? null : "h-auto flex-col items-start gap-0 py-1"
                )}
                disabled={!hasEpicentre}
                onClick={() => sort("distance")}
              >
                {t("wave.sort_distance")}
                {hasEpicentre ? null : (
                  <span
                    data-reason
                    className="text-[11px] text-muted-foreground"
                  >
                    {t("wave.sort_need_origin")}
                  </span>
                )}
              </Menu.Item>
              <Menu.Item
                data-sort-by="p_time"
                className={ITEM}
                onClick={() => sort("p_time")}
              >
                {t("wave.sort_p")}
              </Menu.Item>
            </Menu.Popup>
          </Menu.Positioner>
        </Menu.Portal>
      </Menu.Root>
      <Separator />
      <RowHeightControl />
      <Separator />
      <ChannelPresetMenu variant="ghost" align="start" testId="toolbar" />
      {mode === "manual" || showsPhases ? (
        <div
          data-ui="label"
          data-wave-legend
          title={t("wave.legend_tip")}
          className="ml-auto flex shrink-0 items-center gap-2 rounded-[3px] border border-border/60 bg-raised/50 px-1.5 py-0.5 font-mono text-[10px] leading-none text-muted-foreground"
        >
          <span className="inline-flex items-center gap-1">
            <span className="inline-block h-2.5 w-[2px] rounded-[1px] bg-phase-p" />
            <span className="font-semibold text-phase-p">P</span>
          </span>
          <span className="inline-flex items-center gap-1">
            <span className="inline-block h-2.5 w-[2px] rounded-[1px] bg-phase-s" />
            <span className="font-semibold text-phase-s">S</span>
          </span>
          <span className="inline-flex items-center gap-1">
            <span className="inline-block h-2.5 border-l-2 border-dashed border-phase-p-pred" />
            <span className="font-sans text-phase-p-pred">
              {t("wave.legend_pred_p")}
            </span>
          </span>
          <span className="inline-flex items-center gap-1">
            <span className="inline-block h-2.5 border-l-2 border-dashed border-phase-s-pred" />
            <span className="font-sans text-phase-s-pred">
              {t("wave.legend_pred_s")}
            </span>
          </span>
        </div>
      ) : null}
    </div>
  )
})

/** Compact channel row height control (`- | Auto / Npx | +` + presets/slider popover). */
function RowHeightControl() {
  const { t } = useLocale()
  const prefs = usePrefsActions()
  const rowHeightPx = useConfig((view) => view.display.row_height_px)
  const rowCount = useWorkspace((state) => state.rows.length)

  function currentEffectivePx(): number {
    if (rowHeightPx !== null) {
      return rowHeightPx
    }
    const stageEl =
      typeof document !== "undefined"
        ? document.querySelector<HTMLElement>("[data-wave-rows]")
        : null
    const viewH = stageEl?.clientHeight ?? 0
    if (viewH > 0 && rowCount > 0) {
      return clampRowHeightPx(Math.max(ROW_MIN_PX, viewH / rowCount))
    }
    return 96
  }

  function nudge(delta: number) {
    const base = currentEffectivePx()
    const snapped = Math.round(base / ROW_STEP_PX) * ROW_STEP_PX
    const next = clampRowHeightPx(snapped + delta)
    void prefs.setDisplay({ row_height_px: next })
  }

  const sliderValue = rowHeightPx ?? currentEffectivePx()

  return (
    <div
      data-row-height-control
      className="inline-flex h-[22px] shrink-0 items-center rounded-[3px] border border-border/70 bg-background/40"
    >
      <button
        type="button"
        data-ui="control"
        data-row-height-dec
        disabled={rowHeightPx !== null && rowHeightPx <= ROW_MIN_PX}
        title={t("wave.row_height_decrease")}
        aria-label={t("wave.row_height_decrease")}
        onClick={() => nudge(-ROW_STEP_PX)}
        className="inline-flex h-full w-5 items-center justify-center text-muted-foreground transition-colors hover:bg-raised hover:text-foreground disabled:opacity-35"
      >
        <MinusIcon className="size-3" />
      </button>
      <Popover.Root>
        <Popover.Trigger
          data-ui="control"
          data-row-height-trigger
          title={t("wave.row_height_tip")}
          className={cn(
            "inline-flex h-full items-center gap-1 border-x border-border/70 px-1.5 font-mono text-[11px] transition-colors hover:bg-raised",
            rowHeightPx !== null
              ? "text-accent"
              : "text-muted-foreground hover:text-foreground"
          )}
        >
          <ArrowUpDownIcon className="size-3 shrink-0" />
          <span>
            {rowHeightPx !== null
              ? `${rowHeightPx}px`
              : t("wave.row_height_auto")}
          </span>
        </Popover.Trigger>
        <Popover.Portal>
          <Popover.Positioner
            align="start"
            sideOffset={4}
            className={POSITIONER}
          >
            <Popover.Popup
              data-row-height-popover
              className={cn(POPUP, "w-60 p-2.5")}
            >
              <div className="flex items-center justify-between gap-2 pb-2">
                <span className="text-[11px] font-medium text-foreground">
                  {t("wave.row_height")}
                </span>
                <button
                  type="button"
                  data-ui="control"
                  data-row-height-auto
                  title={t("wave.row_height_auto_tip")}
                  onClick={() => void prefs.setDisplay({ row_height_px: null })}
                  className={cn(
                    "rounded-[2px] border px-1.5 py-0.5 text-[10px] font-medium transition-colors",
                    rowHeightPx === null
                      ? "border-accent bg-accent/15 text-accent"
                      : "border-border text-muted-foreground hover:bg-raised hover:text-foreground"
                  )}
                >
                  {t("wave.row_height_auto")}
                </button>
              </div>

              <div className="flex items-center gap-2 py-1">
                <input
                  type="range"
                  data-row-height-slider
                  min={ROW_MIN_PX}
                  max={ROW_MAX_PX}
                  step={4}
                  value={sliderValue}
                  onChange={(ev) =>
                    void prefs.setDisplay({
                      row_height_px: clampRowHeightPx(Number(ev.target.value)),
                    })
                  }
                  className="h-1.5 flex-1 cursor-pointer accent-[var(--accent)]"
                />
                <span className="w-11 shrink-0 text-right font-mono text-[11px] text-foreground">
                  {rowHeightPx !== null
                    ? `${rowHeightPx}px`
                    : t("wave.row_height_auto")}
                </span>
              </div>

              <div className="mt-2 flex flex-wrap gap-1 border-t border-border/60 pt-2">
                {ROW_HEIGHT_PRESETS.map((px) => {
                  const active = rowHeightPx === px
                  return (
                    <button
                      key={px}
                      type="button"
                      data-ui="control"
                      data-row-height-preset={px}
                      onClick={() =>
                        void prefs.setDisplay({ row_height_px: px })
                      }
                      className={cn(
                        "rounded-[2px] border px-1.5 py-0.5 font-mono text-[10px] transition-colors",
                        active
                          ? "border-accent bg-accent/15 text-accent"
                          : "border-border/80 text-muted-foreground hover:bg-raised hover:text-foreground"
                      )}
                    >
                      {px}
                    </button>
                  )
                })}
              </div>
            </Popover.Popup>
          </Popover.Positioner>
        </Popover.Portal>
      </Popover.Root>
      <button
        type="button"
        data-ui="control"
        data-row-height-inc
        disabled={rowHeightPx !== null && rowHeightPx >= ROW_MAX_PX}
        title={t("wave.row_height_increase")}
        aria-label={t("wave.row_height_increase")}
        onClick={() => nudge(ROW_STEP_PX)}
        className="inline-flex h-full w-5 items-center justify-center text-muted-foreground transition-colors hover:bg-raised hover:text-foreground disabled:opacity-35"
      >
        <PlusIcon className="size-3" />
      </button>
    </div>
  )
}

/** The wave pane's filter: the shared control bound to the workspace filter. */
function WaveFilterControl() {
  const actions = useActions()
  const mode = useAppMode()
  const filter = useWorkspace((state) => state.filter)
  const windowKind = useWorkspace((state) => state.window.kind)
  return (
    <FilterControl
      filter={filter}
      allowZeroPhase={mode === "manual" || windowKind === "fixed"}
      onFilter={(next) => actions.setFilter(next)}
    />
  )
}
