import { useMemo, type ReactNode } from "react"
import { Menu } from "@base-ui/react/menu"
import { Popover } from "@base-ui/react/popover"
import {
  ArrowUpDownIcon,
  ChevronDownIcon,
  ChevronRightIcon,
  MinusIcon,
  PlusIcon,
  SparklesIcon,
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
import { rootPx } from "@/lib/density.ts"
import {
  ChannelPresetMenu,
  useChannelPresetSummary,
} from "@/shell/ChannelPresetMenu.tsx"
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
import {
  formatBinding,
  useKeybindings,
  type BindingId,
} from "@/state/keybindings.ts"
import { isMac } from "@/state/keys.ts"
import { usePrefsActions } from "@/state/prefs.ts"
import { cn } from "cn"
import { FilterControl, FilterSubmenu } from "./FilterControl.tsx"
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
import { SpectroDbControl, useSpectroDbSummary } from "./SpectroDbControl.tsx"

/*
 * The wave toolbar's groups (docs/DESIGN.md, "Wave pane"). Each one has two
 * forms with the same actions, state, accessible names and `data-*`
 * selectors: on the line (the default), and as entries of the overflow `⋯`
 * (`menu`), built on base-ui Menu parts, so they only render inside a Menu
 * popup. `WaveToolbar` decides which form shows (`useToolbarFit`).
 */

/** A submenu's trigger: the name, then the current value and a chevron. */
const SUBMENU_TRIGGER = cn(ITEM, "justify-between gap-4")

/** A submenu's positioner props, beside its entry. */
const SUBMENU_POSITIONER = {
  className: POSITIONER,
  alignOffset: -4,
  sideOffset: 2,
} as const

/** An entry that adds a reason under its name. */
const ITEM_WITH_REASON = "h-auto flex-col items-start gap-0 py-1"

export function Separator() {
  return <span aria-hidden className="mx-1 h-4 w-px shrink-0 bg-border" />
}

/** A disabled button shows no tooltip of its own; the reason sits on a wrapper. */
export function Why({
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

/** A submenu trigger's value and chevron. */
function SubmenuValue({
  children,
  className,
}: {
  children?: ReactNode
  className?: string
}) {
  return (
    <span className="flex min-w-0 items-center gap-1">
      {children === undefined ? null : (
        <span
          className={cn(
            "max-w-40 min-w-0 truncate text-muted-foreground",
            className
          )}
        >
          {children}
        </span>
      )}
      <ChevronRightIcon className="size-3 shrink-0 text-dim" />
    </span>
  )
}

/** The active shortcut of `id` (rebindable), at the end of an entry. */
function KeyHint({ binding }: { binding: BindingId }) {
  const keybindings = useKeybindings()
  const label = formatBinding(binding, isMac(), keybindings)
  return label === "" ? null : (
    <span className="ml-auto pl-4 font-mono text-muted-foreground">
      {label}
    </span>
  )
}

/** The view keys' bindings, by row kind. */
const VIEW_BINDINGS: Record<RowKind, BindingId> = {
  wave: "wave.view_wave",
  spectra: "wave.view_spectra",
  spectrogram: "wave.view_spectrogram",
  particle_motion: "wave.view_particle",
}

// ------------------------------------------------------------- live or fit

type LiveVariant = "live" | "go_live" | "fit_history" | "fit_mseed"

/**
 * What the live / fit slot holds: in the live window `● 即時` while following
 * now, else `回到即時`; in the review desk `完整波形` once history or files
 * are loaded; else nothing.
 */
export function useLiveVariant(): LiveVariant | null {
  const mode = useAppMode()
  const live = useWorkspace((state) => state.window.kind === "live")
  const historyFits = useSessionSelector(
    (state) =>
      state.history?.state === "ready" &&
      state.history.t0 !== null &&
      state.history.t1 !== null
  )
  const mseedFits = useSessionSelector((state) => state.mseed !== null)
  if (mode === "live") {
    return live ? "live" : "go_live"
  }
  if (historyFits) {
    return "fit_history"
  }
  return mseedFits ? "fit_mseed" : null
}

export function LiveControl({ menu = false }: { menu?: boolean }) {
  const { t } = useLocale()
  const actions = useActions()
  const events = useEventActions()
  const variant = useLiveVariant()
  const historyT0 = useSessionSelector((state) => state.history?.t0 ?? null)
  const historyT1 = useSessionSelector((state) => state.history?.t1 ?? null)
  const mseedT0 = useSessionSelector((state) => state.mseed?.t0 ?? null)
  const mseedT1 = useSessionSelector((state) => state.mseed?.t1 ?? null)

  function fit(t0: number | null, t1: number | null) {
    if (t0 !== null && t1 !== null) {
      actions.setWindow({ kind: "fixed", t0, t1 }, { push: true })
    }
  }

  switch (variant) {
    case "live":
      return menu ? (
        <Menu.Item
          data-live
          disabled
          title={t("wave.live_tip")}
          className={ITEM}
        >
          <span aria-hidden className="size-1.5 rounded-full bg-live" />
          {t("waves.live")}
        </Menu.Item>
      ) : (
        <span
          data-ui="label"
          data-live
          title={t("wave.live_tip")}
          className="flex h-(--control-h) shrink-0 items-center gap-1.5 px-1.5 whitespace-nowrap text-foreground"
        >
          <span aria-hidden className="size-1.5 rounded-full bg-live" />
          {t("waves.live")}
        </span>
      )
    case "go_live":
      return menu ? (
        <Menu.Item
          data-go-live
          title={t("wave.back_to_live_tip")}
          className={ITEM}
          onClick={() => events.returnToLive()}
        >
          <span aria-hidden className="size-1.5 rounded-full bg-dim" />
          {t("waves.back_to_live")}
          <KeyHint binding="wave.live" />
        </Menu.Item>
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
    case "fit_history":
      return menu ? (
        <Menu.Item
          data-fit-history
          title={t("history.fit_range_tip")}
          className={ITEM}
          onClick={() => fit(historyT0, historyT1)}
        >
          {t("file.fit_range")}
        </Menu.Item>
      ) : (
        <Button
          data-ui="control"
          data-fit-history
          size="xs"
          variant="outline"
          title={t("history.fit_range_tip")}
          onClick={() => fit(historyT0, historyT1)}
        >
          {t("file.fit_range")}
        </Button>
      )
    case "fit_mseed":
      return menu ? (
        <Menu.Item
          data-fit-mseed
          title={t("file.fit_range_tip")}
          className={ITEM}
          onClick={() => fit(mseedT0, mseedT1)}
        >
          {t("file.fit_range")}
        </Menu.Item>
      ) : (
        <Button
          data-ui="control"
          data-fit-mseed
          size="xs"
          variant="outline"
          title={t("file.fit_range_tip")}
          onClick={() => fit(mseedT0, mseedT1)}
        >
          {t("file.fit_range")}
        </Button>
      )
    default:
      return null
  }
}

// -------------------------------------------------------------------- view

/** W S G O for the selected rows, or every row when none or all are selected. */
export function ViewControl({ menu = false }: { menu?: boolean }) {
  const { t } = useLocale()
  const actions = useActions()
  const store = useWorkspaceStore()
  const rows = useWorkspace((state) => state.rows)
  const selection = useWorkspace((state) => state.selection)
  const hasPartialSelection =
    selection.length > 0 && selection.length < rows.length
  const kind = commonKind(
    rows,
    hasPartialSelection ? selection : rows.map((row) => row.nslc)
  )
  const viewReason = rows.length === 0 ? t("wave.view_need_rows") : null
  const withKey = (label: string, key: string) =>
    fill(t("wave.with_key"), { label, key })

  function apply(next: RowKind) {
    const current = store.getState()
    if (
      current.selection.length > 0 &&
      current.selection.length < current.rows.length
    ) {
      actions.setKind(current.selection, next)
    } else {
      actions.setAllKind(next)
    }
  }

  function toggleScope() {
    if (hasPartialSelection) {
      actions.clearSelection()
    } else if (rows[0]) {
      actions.select(rows[0].nslc, "only")
    }
  }

  const scopeLabel = hasPartialSelection
    ? fill(t("wave.view_scope_selected"), { n: String(selection.length) })
    : t("wave.view_scope_all")
  const scopeTip = hasPartialSelection
    ? t("wave.view_scope_selected_tip")
    : t("wave.view_scope_all_tip")

  if (menu) {
    return (
      <Menu.Group
        data-view-kinds
        data-mixed={kind === "mixed" ? "true" : "false"}
      >
        <Menu.GroupLabel className={LABEL}>{t("wave.view")}</Menu.GroupLabel>
        <Menu.RadioGroup
          value={kind === "mixed" ? null : kind}
          disabled={viewReason !== null}
        >
          {VIEW_KINDS.map((item) => (
            <Menu.RadioItem
              key={item.kind}
              value={item.kind}
              closeOnClick
              data-view-kind={item.kind}
              aria-label={t(item.label)}
              label={t(item.label)}
              title={viewReason ? undefined : withKey(t(item.label), item.key)}
              className={ITEM}
              onClick={() => apply(item.kind)}
            >
              <span className={CHECK}>
                <Menu.RadioItemIndicator>✓</Menu.RadioItemIndicator>
              </span>
              <span className="w-3 font-mono text-muted-foreground">
                {item.letter}
              </span>
              {t(item.label)}
              <KeyHint binding={VIEW_BINDINGS[item.kind]} />
            </Menu.RadioItem>
          ))}
        </Menu.RadioGroup>
        {viewReason ? (
          <div data-reason className={LABEL}>
            {viewReason}
          </div>
        ) : kind === "mixed" ? (
          <div data-reason className={LABEL}>
            {t("wave.view_mixed")}
          </div>
        ) : null}
        {rows.length > 1 ? (
          <Menu.Item
            data-view-scope={hasPartialSelection ? "selected" : "all"}
            closeOnClick={false}
            title={scopeTip}
            className={cn(ITEM, "justify-between gap-4")}
            onClick={toggleScope}
          >
            {t("wave.toolbar.view_scope")}
            <span
              className={
                hasPartialSelection ? "text-accent" : "text-muted-foreground"
              }
            >
              {scopeLabel}
            </span>
          </Menu.Item>
        ) : null}
      </Menu.Group>
    )
  }

  return (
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
              className="h-[calc(var(--control-h)-2px)] w-[calc(var(--control-h)+2px)] px-0 font-mono"
              aria-label={t(item.label)}
              title={viewReason ? undefined : withKey(t(item.label), item.key)}
              onClick={() => apply(item.kind)}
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
                "h-[calc(var(--control-h)-2px)] px-1.5 text-ui-sm",
                hasPartialSelection ? "text-accent" : "text-muted-foreground"
              )}
              title={scopeTip}
              onClick={toggleScope}
            >
              {scopeLabel}
            </Button>
          </>
        ) : null}
      </div>
    </Why>
  )
}

// ------------------------------------------------------- filter, spectrogram

/** The wave pane's filter: the shared control bound to the workspace filter. */
export function WaveFilterControl({
  menu = false,
  onDone,
}: {
  menu?: boolean
  /** In the menu: closes it once a custom filter is applied. */
  onDone?: () => void
}) {
  const actions = useActions()
  const mode = useAppMode()
  const filter = useWorkspace((state) => state.filter)
  const windowKind = useWorkspace((state) => state.window.kind)
  const allowZeroPhase = mode === "manual" || windowKind === "fixed"
  return menu ? (
    <FilterSubmenu
      filter={filter}
      allowZeroPhase={allowZeroPhase}
      onFilter={(next) => actions.setFilter(next)}
      onApplied={() => onDone?.()}
    />
  ) : (
    <FilterControl
      filter={filter}
      allowZeroPhase={allowZeroPhase}
      onFilter={(next) => actions.setFilter(next)}
    />
  )
}

/**
 * The spectrogram's dB and window. In the menu, an entry that opens the same
 * popover at `⋯` (`onOpen`), since the popover is a form, not a menu.
 */
export function SpectroControl({
  menu = false,
  onOpen,
}: {
  menu?: boolean
  onOpen?: () => void
}) {
  const { t } = useLocale()
  const summary = useSpectroDbSummary()
  if (!menu) {
    return <SpectroDbControl />
  }
  return (
    <Menu.Item
      data-spectro-db-trigger
      title={t("wave.spectro_db_tip")}
      className={SUBMENU_TRIGGER}
      onClick={() => onOpen?.()}
    >
      {t("wave.spectro_db")}
      <span
        className={cn(
          "flex items-center gap-1 font-mono",
          summary.customised ? "text-accent" : "text-muted-foreground"
        )}
      >
        {summary.label}
        {summary.soloCount > 0 ? (
          <span
            data-spectro-db-solo-count={summary.soloCount}
            title={fill(t("wave.spectro_db_custom_count"), {
              n: String(summary.soloCount),
            })}
            className="inline-flex items-center gap-1 text-micro leading-none text-accent tabular-nums"
          >
            <span className="size-1.5 rounded-full bg-accent" />
            {summary.soloCount}
          </span>
        ) : null}
      </span>
    </Menu.Item>
  )
}

// -------------------------------------------------------------- pick tools

/** A message as a string the store can compare, `null` for none. */
function messageKey(message: MessageView | null): string | null {
  return message === null ? null : JSON.stringify(message)
}

/**
 * The review desk's 自動挑選: whether it shows (history or files loaded),
 * why it is disabled, whether it is the suggested next step, and the run.
 */
function useAutoPick() {
  const { t } = useLocale()
  const mode = useAppMode()
  const actions = useActions()
  const events = useEventActions()
  const store = useWorkspaceStore()
  const sessions = useSessionStore()
  const now = useEngineNow()
  const rows = useWorkspace((state) => state.rows)
  const timeWindow = useWorkspace((state) => state.window)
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
  const loaded = useSessionSelector(
    (state) => state.mseed !== null || state.history?.state === "ready"
  )
  const show = mode === "manual" && loaded
  const activeRun = runningSection(pending)
  const autoCmd = show
    ? autoPickCommand({ rows, window: timeWindow }, now())
    : null
  const reason = show
    ? disabledReason(
        "picks",
        pending,
        autopickHeld,
        t,
        autoCmd && "reason" in autoCmd ? autoCmd.reason : null
      )
    : null
  const disabled =
    pending !== null ||
    autopickHeld !== null ||
    (autoCmd !== null && "reason" in autoCmd)

  function run() {
    const current = store.getState()
    const next = autoPickCommand(current, now())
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
  }

  return {
    show,
    disabled,
    reason: disabled ? reason : null,
    primary: show && suggestsAutopick,
    running: activeRun === "picks",
    rowCount: rows.length,
    run,
  }
}

/** Whether the review desk is locating or computing magnitudes by itself. */
export function useAutoLocating(): boolean {
  const mode = useAppMode()
  const section = useSessionSelector((state) =>
    runningSection(state.event?.pending ?? null)
  )
  return mode === "manual" && (section === "locate" || section === "magnitude")
}

/** The status label while the review desk locates by itself. */
export function AutoLocating() {
  const { t } = useLocale()
  return (
    <span
      data-ui="label"
      data-auto-locating
      className="inline-flex h-(--control-h) shrink-0 items-center gap-1 rounded-[3px] border border-accent/40 bg-accent/10 px-1.5 text-ui-sm text-accent"
    >
      <Spinner className="size-3 shrink-0" />
      <span>{t("event.auto_locating")}</span>
    </span>
  )
}

/** P and S arm a one-shot placement; 自動挑選 picks the rows and window. */
export function PickTools({ menu = false }: { menu?: boolean }) {
  const { t } = useLocale()
  const actions = useActions()
  const armed = useWorkspace((state) => state.armed)
  const locked = useSessionSelector((state) => state.event?.pending != null)
  const auto = useAutoPick()
  const withKey = (label: string, key: string) =>
    fill(t("wave.with_key"), { label, key })
  const autoTitle = auto.disabled
    ? undefined
    : fill(t("event.autopick_hint"), { rows: String(auto.rowCount) })
  const autoIcon = auto.running ? (
    <Spinner className="size-3 shrink-0" />
  ) : (
    <SparklesIcon className="size-3 shrink-0" />
  )

  if (menu) {
    return (
      <Menu.Group>
        <Menu.GroupLabel className={LABEL}>
          {t("wave.toolbar.pick_tools")}
        </Menu.GroupLabel>
        <Menu.RadioGroup value={armed} disabled={locked}>
          {(["P", "S"] as const).map((phase) => (
            <Menu.RadioItem
              key={phase}
              value={phase}
              closeOnClick
              data-pick-tool={phase}
              aria-label={phase}
              label={phase}
              title={locked ? undefined : withKey(t("waves.arm_tip"), phase)}
              className={ITEM}
              onClick={() => actions.setArmed(armed === phase ? null : phase)}
            >
              <span className={CHECK}>
                <Menu.RadioItemIndicator>✓</Menu.RadioItemIndicator>
              </span>
              <span
                className={cn(
                  "font-mono font-semibold",
                  phase === "P" ? "text-phase-p" : "text-phase-s"
                )}
              >
                {phase}
              </span>
              <KeyHint
                binding={phase === "P" ? "wave.pick_p" : "wave.pick_s"}
              />
            </Menu.RadioItem>
          ))}
        </Menu.RadioGroup>
        {locked ? (
          <div data-busy-reason className={LABEL}>
            {t("events.busy")}
          </div>
        ) : null}
        {auto.show ? (
          <Menu.Item
            data-action="autopick"
            data-running={auto.running ? "" : undefined}
            disabled={auto.disabled}
            title={autoTitle}
            className={cn(
              ITEM,
              auto.reason ? ITEM_WITH_REASON : null,
              auto.primary && !auto.disabled ? "text-accent" : null
            )}
            onClick={auto.run}
          >
            <span className="flex items-center gap-2">
              <span className={CHECK}>{autoIcon}</span>
              {t("inspector.run_auto")}
            </span>
            {auto.reason ? (
              <span
                data-reason
                className="pl-5 text-ui-sm whitespace-normal text-muted-foreground"
              >
                {auto.reason}
              </span>
            ) : null}
          </Menu.Item>
        ) : null}
      </Menu.Group>
    )
  }

  return (
    <>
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
      {auto.show ? (
        <Why reason={auto.reason}>
          <Button
            data-ui="control"
            data-action="autopick"
            data-primary={auto.primary ? "" : undefined}
            data-running={auto.running ? "" : undefined}
            size="xs"
            variant={auto.primary ? "default" : "outline"}
            disabled={auto.disabled}
            title={autoTitle}
            className="ml-0.5 gap-1 px-2 text-ui-sm font-medium"
            onClick={auto.run}
          >
            {autoIcon}
            <span>{t("inspector.run_auto")}</span>
          </Button>
        </Why>
      ) : null}
    </>
  )
}

// ------------------------------------------------------------ pick display

/** 挑選 ▾: the current event's picks only, or every pick (a setting). */
export function PickDisplayControl({ menu = false }: { menu?: boolean }) {
  const { t } = useLocale()
  const prefs = usePrefsActions()
  // The engine keeps it for every window (docs/STATE.md P12).
  const pickDisplay = useConfig((view) => view.display.pick_display)
  const labelOf = (value: "current" | "all") =>
    t(value === "current" ? "wave.picks_current" : "wave.picks_all")
  const items = (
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
            {labelOf(value)}
          </Menu.RadioItem>
        ))}
      </Menu.RadioGroup>
    </Menu.Group>
  )

  if (menu) {
    return (
      <Menu.SubmenuRoot>
        <Menu.SubmenuTrigger
          data-pick-display={pickDisplay}
          title={t("wave.picks_tip")}
          className={SUBMENU_TRIGGER}
        >
          {t("wave.picks")}
          <SubmenuValue>{labelOf(pickDisplay)}</SubmenuValue>
        </Menu.SubmenuTrigger>
        <Menu.Portal>
          <Menu.Positioner {...SUBMENU_POSITIONER}>
            <Menu.Popup className={POPUP} data-pick-display-menu>
              {items}
            </Menu.Popup>
          </Menu.Positioner>
        </Menu.Portal>
      </Menu.SubmenuRoot>
    )
  }

  return (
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
            {items}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  )
}

// -------------------------------------------------------------------- sort

/** 排序 ▾: station code, epicentral distance (needs an origin), P arrival. */
export function SortControl({ menu = false }: { menu?: boolean }) {
  const { t } = useLocale()
  const store = useWorkspaceStore()
  const sessions = useSessionStore()
  const hasEpicentre = useSessionSelector(
    (state) => epicentreOf(state.event) !== null
  )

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

  const items = (
    <>
      <Menu.Item
        data-sort-by="station"
        className={ITEM}
        onClick={() => sort("station")}
      >
        {t("wave.sort_station")}
      </Menu.Item>
      <Menu.Item
        data-sort-by="distance"
        className={cn(ITEM, hasEpicentre ? null : ITEM_WITH_REASON)}
        disabled={!hasEpicentre}
        onClick={() => sort("distance")}
      >
        {t("wave.sort_distance")}
        {hasEpicentre ? null : (
          <span data-reason className="text-ui-sm text-muted-foreground">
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
    </>
  )

  if (menu) {
    return (
      <Menu.SubmenuRoot>
        <Menu.SubmenuTrigger data-sort className={SUBMENU_TRIGGER}>
          {t("wave.sort")}
          <SubmenuValue />
        </Menu.SubmenuTrigger>
        <Menu.Portal>
          <Menu.Positioner {...SUBMENU_POSITIONER}>
            <Menu.Popup className={POPUP} data-sort-menu>
              {items}
            </Menu.Popup>
          </Menu.Positioner>
        </Menu.Portal>
      </Menu.SubmenuRoot>
    )
  }

  return (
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
            {items}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  )
}

// -------------------------------------------------------------- row height

/** The row height setting and its ± steps on the 16 px grid. */
function useRowHeight() {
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
      // Fitted rows are never shorter than the density's `--row-min`.
      const rowMin = rootPx("--row-min", ROW_MIN_PX)
      return clampRowHeightPx(Math.max(rowMin, viewH / rowCount))
    }
    return 96
  }

  function nudge(delta: number) {
    const base = currentEffectivePx()
    const snapped = Math.round(base / ROW_STEP_PX) * ROW_STEP_PX
    const next = clampRowHeightPx(snapped + delta)
    void prefs.setDisplay({ row_height_px: next })
  }

  return {
    rowHeightPx,
    currentEffectivePx,
    nudge,
    set: (px: number | null) => void prefs.setDisplay({ row_height_px: px }),
  }
}

/**
 * Row height: `−`, `自動` or `n px` (a popover with presets and a slider), `+`.
 * In the menu, a submenu with the same steps, 自動 and the presets.
 */
export function RowHeightControl({ menu = false }: { menu?: boolean }) {
  const { t } = useLocale()
  const { rowHeightPx, currentEffectivePx, nudge, set } = useRowHeight()
  const atMin = rowHeightPx !== null && rowHeightPx <= ROW_MIN_PX
  const atMax = rowHeightPx !== null && rowHeightPx >= ROW_MAX_PX
  const value =
    rowHeightPx !== null ? `${rowHeightPx}px` : t("wave.row_height_auto")

  if (menu) {
    return (
      <Menu.SubmenuRoot>
        <Menu.SubmenuTrigger
          data-row-height-trigger
          title={t("wave.row_height_tip")}
          className={SUBMENU_TRIGGER}
        >
          {t("wave.row_height")}
          <SubmenuValue
            className={cn("font-mono", rowHeightPx !== null && "text-accent")}
          >
            {value}
          </SubmenuValue>
        </Menu.SubmenuTrigger>
        <Menu.Portal>
          <Menu.Positioner {...SUBMENU_POSITIONER}>
            <Menu.Popup className={POPUP} data-row-height-menu>
              <Menu.Item
                data-row-height-dec
                closeOnClick={false}
                disabled={atMin}
                className={ITEM}
                onClick={() => nudge(-ROW_STEP_PX)}
              >
                <span className={CHECK}>
                  <MinusIcon className="size-3" />
                </span>
                {t("wave.row_height_decrease")}
              </Menu.Item>
              <Menu.Item
                data-row-height-inc
                closeOnClick={false}
                disabled={atMax}
                className={ITEM}
                onClick={() => nudge(ROW_STEP_PX)}
              >
                <span className={CHECK}>
                  <PlusIcon className="size-3" />
                </span>
                {t("wave.row_height_increase")}
              </Menu.Item>
              <Menu.Separator className="my-1 h-px bg-border" />
              <Menu.RadioGroup value={rowHeightPx}>
                <Menu.RadioItem
                  value={null}
                  closeOnClick
                  data-row-height-auto
                  title={t("wave.row_height_auto_tip")}
                  className={ITEM}
                  onClick={() => set(null)}
                >
                  <span className={CHECK}>
                    <Menu.RadioItemIndicator>✓</Menu.RadioItemIndicator>
                  </span>
                  {t("wave.row_height_auto")}
                </Menu.RadioItem>
                {ROW_HEIGHT_PRESETS.map((px) => (
                  <Menu.RadioItem
                    key={px}
                    value={px}
                    closeOnClick
                    data-row-height-preset={px}
                    className={ITEM}
                    onClick={() => set(px)}
                  >
                    <span className={CHECK}>
                      <Menu.RadioItemIndicator>✓</Menu.RadioItemIndicator>
                    </span>
                    <span className="font-mono">{`${px}px`}</span>
                  </Menu.RadioItem>
                ))}
              </Menu.RadioGroup>
            </Menu.Popup>
          </Menu.Positioner>
        </Menu.Portal>
      </Menu.SubmenuRoot>
    )
  }

  const sliderValue = rowHeightPx ?? currentEffectivePx()

  return (
    <div
      data-row-height-control
      className="inline-flex h-(--control-h) shrink-0 items-center rounded-[3px] border border-border/70 bg-background/40"
    >
      <button
        type="button"
        tabIndex={0}
        data-ui="control"
        data-row-height-dec
        disabled={atMin}
        title={t("wave.row_height_decrease")}
        aria-label={t("wave.row_height_decrease")}
        onClick={() => nudge(-ROW_STEP_PX)}
        className="inline-flex h-full w-[calc(var(--control-h)-2px)] items-center justify-center text-muted-foreground transition-colors hover:bg-raised hover:text-foreground disabled:opacity-35"
      >
        <MinusIcon className="size-3" />
      </button>
      <Popover.Root>
        <Popover.Trigger
          data-ui="control"
          data-row-height-trigger
          title={t("wave.row_height_tip")}
          className={cn(
            "inline-flex h-full items-center gap-1 border-x border-border/70 px-1.5 font-mono text-ui-sm transition-colors hover:bg-raised",
            rowHeightPx !== null
              ? "text-accent"
              : "text-muted-foreground hover:text-foreground"
          )}
        >
          <ArrowUpDownIcon className="size-3 shrink-0" />
          <span>{value}</span>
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
                <span className="text-ui-sm font-medium text-foreground">
                  {t("wave.row_height")}
                </span>
                <button
                  type="button"
                  tabIndex={0}
                  data-ui="control"
                  data-row-height-auto
                  title={t("wave.row_height_auto_tip")}
                  onClick={() => set(null)}
                  className={cn(
                    "rounded-[2px] border px-1.5 py-0.5 text-micro font-medium transition-colors",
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
                    set(clampRowHeightPx(Number(ev.target.value)))
                  }
                  className="h-1.5 flex-1 cursor-pointer accent-[var(--accent)]"
                />
                <span className="w-11 shrink-0 text-right font-mono text-ui-sm text-foreground">
                  {value}
                </span>
              </div>

              <div className="mt-2 flex flex-wrap gap-1 border-t border-border/60 pt-2">
                {ROW_HEIGHT_PRESETS.map((px) => {
                  const active = rowHeightPx === px
                  return (
                    <button
                      key={px}
                      type="button"
                      tabIndex={0}
                      data-ui="control"
                      data-row-height-preset={px}
                      onClick={() => set(px)}
                      className={cn(
                        "rounded-[2px] border px-1.5 py-0.5 font-mono text-micro transition-colors",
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
        tabIndex={0}
        data-ui="control"
        data-row-height-inc
        disabled={atMax}
        title={t("wave.row_height_increase")}
        aria-label={t("wave.row_height_increase")}
        onClick={() => nudge(ROW_STEP_PX)}
        className="inline-flex h-full w-[calc(var(--control-h)-2px)] items-center justify-center text-muted-foreground transition-colors hover:bg-raised hover:text-foreground disabled:opacity-35"
      >
        <PlusIcon className="size-3" />
      </button>
    </div>
  )
}

// ---------------------------------------------------------------- channels

/**
 * The channel combination. In the menu, an entry that opens the same popover
 * at `⋯` (`onOpen`), since the popover is a form, not a menu.
 */
export function ChannelsControl({
  menu = false,
  onOpen,
}: {
  menu?: boolean
  onOpen?: () => void
}) {
  const { t } = useLocale()
  const summary = useChannelPresetSummary()
  if (!menu) {
    return <ChannelPresetMenu variant="ghost" align="start" testId="toolbar" />
  }
  return (
    <Menu.Item
      data-channel-presets="toolbar"
      disabled={summary.disabled}
      title={summary.title}
      className={SUBMENU_TRIGGER}
      onClick={() => onOpen?.()}
    >
      {t("wave.toolbar.channels")}
      <span className="text-muted-foreground">{summary.label}</span>
    </Menu.Item>
  )
}

// ------------------------------------------------------------------ legend

/**
 * P S 未關聯 理論 P 理論 S as they are drawn (docs/DESIGN.md, "Phase
 * colours"): picks solid in their phase colours, unassociated picks grey
 * dashed, theoretical arrivals dashed in their own colours. In the menu it is
 * a footer, not an entry: there is nothing to choose.
 */
export function Legend({ menu = false }: { menu?: boolean }) {
  const { t } = useLocale()
  return (
    <div
      data-ui={menu ? undefined : "label"}
      data-wave-legend
      title={t("wave.legend_tip")}
      className={cn(
        "flex shrink-0 items-center gap-2 font-mono text-micro leading-none text-muted-foreground",
        menu
          ? "px-2 py-1.5"
          : "rounded-[3px] border border-border/60 bg-raised/50 px-1.5 py-0.5"
      )}
    >
      <span className="inline-flex items-center gap-1">
        <span className="inline-block h-2.5 w-[2px] rounded-[1px] bg-phase-p" />
        <span className="font-semibold text-phase-p">P</span>
      </span>
      <span className="inline-flex items-center gap-1">
        <span className="inline-block h-2.5 w-[2px] rounded-[1px] bg-phase-s" />
        <span className="font-semibold text-phase-s">S</span>
      </span>
      <span data-legend-unassociated className="inline-flex items-center gap-1">
        <span className="inline-block h-2.5 border-l-2 border-dashed border-muted-foreground" />
        <span className="font-sans">{t("pick.unassociated")}</span>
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
  )
}
