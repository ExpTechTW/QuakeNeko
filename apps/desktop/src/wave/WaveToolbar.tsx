import type { ReactNode } from "react"
import { Menu } from "@base-ui/react/menu"
import {
  ChevronDownIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  MinusIcon,
  PlusIcon,
  SparklesIcon,
  Undo2Icon,
} from "lucide-react"

import { Button, buttonVariants } from "@/components/ui/button.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import { replaceRows } from "@/event/load.ts"
import {
  autoPickCommand,
  disabledReason,
  runningSection,
  suggestedAction,
} from "@/event/panel.ts"
import { fill } from "@/i18n/index.ts"
import {
  allChannelsOf,
  allChannelsShown,
  allVerticalsOf,
} from "@/shell/channels.ts"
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
import { windowSpan } from "@/state/workspace.ts"
import { cn } from "cn"
import { CHECK, ITEM, LABEL, POPUP, POSITIONER } from "./menu.ts"
import {
  commonKind,
  epicentreOf,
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
 * filter, pick and sort, left to right.
 */
export function WaveToolbar() {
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
  const pickDisplay = useWorkspace((state) => state.prefs.pickDisplay)
  const pickMethod = useWorkspace((state) => state.prefs.method)
  const sessions = useSessionStore()
  const stations = useSessionSelector((state) => state.stations)
  const event = useSessionSelector((state) => state.event)
  const mseed = useSessionSelector((state) => state.mseed)
  const history = useSessionSelector((state) => state.history)
  const locked = event?.pending != null
  const live = timeWindow.kind === "live"
  const span = windowSpan(timeWindow)
  const hasPartialSelection =
    selection.length > 0 && selection.length < rows.length
  const hasSpectro = rows.some((row) => row.kind === "spectrogram")
  const viewTargets = hasPartialSelection
    ? selection
    : rows.map((row) => row.nslc)
  const kind = commonKind(rows, viewTargets)
  const allChannels = allChannelsOf(stations)
  const allVerticals = allVerticalsOf(stations)
  const allShown = allChannelsShown(rows, stations)
  const canToggleAllChannels =
    allChannels.length > 0 &&
    (!allShown || allVerticals.length < allChannels.length)
  const epicentre = epicentreOf(event)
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
    const context = {
      stations: sessions.getState().stations,
      epicentre,
      picks: event?.picks ?? [],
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

  function toggleAllChannels() {
    if (allChannels.length === 0) {
      return
    }
    const target =
      allShown && allVerticals.length > 0 && allVerticals.length < allChannels.length
        ? allVerticals
        : allChannels
    store.update((state) => replaceRows(state, target))
  }

  const viewReason = rows.length === 0 ? t("wave.view_need_rows") : null
  const allChannelsReason =
    allChannels.length === 0 ? t("wave.all_channels_empty") : null
  const preset = presetIndex(span)
  const showAutoPick =
    mode === "manual" && (mseed !== null || history?.state === "ready")
  const activeRun = runningSection(event?.pending ?? null)
  const locating = activeRun === "locate" || activeRun === "magnitude"
  const autoCmd = showAutoPick
    ? autoPickCommand({ rows, window: timeWindow }, pickMethod, now())
    : null
  const autoReason = showAutoPick
    ? disabledReason(
        "picks",
        event?.pending ?? null,
        event?.prerequisites.autopick ?? null,
        t,
        autoCmd && "reason" in autoCmd ? autoCmd.reason : null
      )
    : null
  const autoDisabled =
    locked ||
    (event?.prerequisites.autopick ?? null) !== null ||
    (autoCmd !== null && "reason" in autoCmd)
  const autoPrimary =
    showAutoPick && (event === null || suggestedAction(event) === "autopick")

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
      ) : history?.state === "ready" &&
        history.t0 !== null &&
        history.t1 !== null ? (
        <Button
          data-ui="control"
          data-fit-history
          size="xs"
          variant="outline"
          title={t("history.fit_range_tip")}
          onClick={() =>
            actions.setWindow(
              { kind: "fixed", t0: history.t0!, t1: history.t1! },
              { push: true }
            )
          }
        >
          {t("file.fit_range")}
        </Button>
      ) : mseed ? (
        <Button
          data-ui="control"
          data-fit-mseed
          size="xs"
          variant="outline"
          title={t("file.fit_range_tip")}
          onClick={() =>
            actions.setWindow(
              { kind: "fixed", t0: mseed.t0, t1: mseed.t1 },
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
          role="group"
          aria-label={t("wave.view")}
          data-view-kinds
          data-mixed={kind === "mixed" ? "true" : "false"}
          className="flex shrink-0 items-center rounded-[3px] border p-px"
        >
          {VIEW_KINDS.map((item) => (
            <Button
              key={item.kind}
              data-ui="control"
              data-view-kind={item.kind}
              size="xs"
              variant="ghost"
              className="h-5 w-6 px-0 font-mono"
              aria-label={t(item.label)}
              aria-pressed={kind === item.kind}
              title={viewReason ? undefined : withKey(t(item.label), item.key)}
              disabled={viewReason !== null}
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
            </Button>
          ))}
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
                  hasPartialSelection
                    ? "text-accent"
                    : "text-muted-foreground"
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
          <div className="flex shrink-0 items-center gap-0.5">
            {(["P", "S"] as const).map((phase) => (
              <Button
                key={phase}
                data-ui="control"
                data-pick-tool={phase}
                size="xs"
                variant="ghost"
                className={cn(
                  "w-6 px-0 font-mono",
                  phase === "P" ? "text-phase-p" : "text-phase-s"
                )}
                aria-pressed={armed === phase}
                title={locked ? undefined : withKey(t("waves.arm_tip"), phase)}
                disabled={locked}
                onClick={() => actions.setArmed(armed === phase ? null : phase)}
              >
                {phase}
              </Button>
            ))}
          </div>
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
              const next = autoPickCommand(
                current,
                current.prefs.method,
                now()
              )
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
                    actions.setPrefs({ pickDisplay: value })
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
                  epicentre ? null : "h-auto flex-col items-start gap-0 py-1"
                )}
                disabled={!epicentre}
                onClick={() => sort("distance")}
              >
                {t("wave.sort_distance")}
                {epicentre ? null : (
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
      <Why reason={allChannelsReason}>
        <Button
          data-ui="control"
          data-all-channels
          size="xs"
          variant={allShown ? "secondary" : "ghost"}
          aria-pressed={allShown}
          disabled={!canToggleAllChannels}
          title={
            allChannelsReason ??
            (allShown
              ? t("wave.all_channels_off_tip")
              : t("wave.all_channels_on_tip"))
          }
          onClick={toggleAllChannels}
        >
          {allShown ? t("wave.all_channels_only_z") : t("wave.all_channels")}
        </Button>
      </Why>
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
