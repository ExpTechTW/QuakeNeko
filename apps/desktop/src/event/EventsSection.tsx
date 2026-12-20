import { useState, type ReactNode } from "react"
import { ContextMenu } from "@base-ui/react/context-menu"
import { Menu } from "@base-ui/react/menu"
import {
  ChevronDownIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  CrosshairIcon,
  EllipsisIcon,
  MapPinIcon,
  PlusIcon,
  Trash2Icon,
  XIcon,
} from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { FOCUS_RING } from "@/components/ui/focus-ring.ts"
import type { EventCommand, EventView } from "@/engine/client.ts"
import { fill } from "@/i18n/index.ts"
import {
  MENU_ITEM,
  MENU_LABEL,
  MENU_POPUP,
  MENU_POSITIONER,
} from "@/shell/menu.ts"
import { isMac, keyCap } from "@/state/keys.ts"
import {
  useActions,
  useEngineNow,
  useEventActions,
  useSessionSelector,
  useWorkspace,
} from "@/state/provider.tsx"
import { probabilityText } from "@/wave/marks.ts"
import { cn } from "cn"
import { clockMs, localStamp } from "./format.ts"
import {
  eventFocusWindow,
  eventListRows,
  magnitudeRowTitle,
  rowDepth,
  unassociatedRows,
  type EventChip,
  type EventListRow,
  type UnassociatedRow,
} from "./list.ts"
import { MagnitudeWarning } from "./MagnitudeWarning.tsx"
import { formatPickMethod, type Section, type Translate } from "./panel.ts"
import { useFocusPick } from "./PicksSection.tsx"

const CHIP_TEXT: Record<EventChip, string> = {
  unlocated: "events.chip_unlocated",
  stale: "events.chip_stale",
  dirty: "eventpanel.unsaved",
  catalog: "events.catalog",
  auto: "events.auto",
}

/**
 * The workspace's event list (清單) in the review inspector's event lists,
 * shown when multiple events or unassociated picks exist. The unassociated
 * picks fold out under 3 挑選 (`PicksTabView`), which is always on screen
 * beside it.
 */
export function EventsTabView({
  event,
  t,
  send,
}: {
  event: EventView
  t: Translate
  send: (section: Section, cmd: EventCommand) => void
}) {
  const actions = useActions()
  const events = useEventActions()
  const now = useEngineNow()
  const mseed = useSessionSelector((state) => state.mseed)
  const history = useSessionSelector((state) => state.history)
  const locked = event.pending !== null
  const rows = eventListRows(event)
  const mod = keyCap("Mod", isMac())

  const bounds =
    history?.state === "ready" && history.t0 !== null && history.t1 !== null
      ? { t0: history.t0, t1: history.t1 }
      : mseed && mseed.t0 !== null && mseed.t1 !== null
        ? { t0: mseed.t0, t1: mseed.t1 }
        : null

  const focusWave = (row: EventListRow) => {
    const win = eventFocusWindow(row.time, bounds)
    if (win) {
      actions.enterEventWindow(
        { kind: "fixed", t0: win.t0, t1: win.t1 },
        { push: true, now: now() }
      )
    }
  }

  const selectAndFocus = (row: EventListRow) => {
    if (!row.current) {
      send("events", { type: "select_event", id: row.id })
    }
    focusWave(row)
  }

  const currentIdx = rows.findIndex((r) => r.current)
  const stepEvent = (delta: number) => {
    if (locked || rows.length <= 1) {
      return
    }
    const base = currentIdx < 0 ? 0 : currentIdx
    const next = rows[(base + delta + rows.length) % rows.length]
    if (next) {
      selectAndFocus(next)
    }
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex h-[calc(var(--control-h)+6px)] shrink-0 items-center justify-between border-b px-2">
        <span className="font-mono text-ui-sm text-muted-foreground tabular-nums">
          {fill(t("events.list_summary"), { events: String(rows.length) })}
        </span>
        <div className="flex items-center gap-0.5">
          {rows.length > 1 ? (
            <>
              <Button
                data-ui="control"
                data-action="prev-event"
                size="icon-xs"
                variant="ghost"
                disabled={locked}
                aria-label={t("events.prev_event")}
                title={t("events.prev_event")}
                onClick={() => stepEvent(-1)}
              >
                <ChevronLeftIcon />
              </Button>
              <Button
                data-ui="control"
                data-action="next-event"
                size="icon-xs"
                variant="ghost"
                disabled={locked}
                aria-label={t("events.next_event")}
                title={t("events.next_event")}
                onClick={() => stepEvent(1)}
              >
                <ChevronRightIcon />
              </Button>
            </>
          ) : null}
          <Button
            data-ui="control"
            data-action="new-event"
            size="icon-xs"
            variant="ghost"
            aria-label={t("eventpanel.new")}
            title={`${t("eventpanel.new")}  ${mod}N`}
            onClick={() => send("events", { type: "new_event" })}
          >
            <PlusIcon />
          </Button>
          <Menu.Root>
            <Menu.Trigger
              data-ui="control"
              data-events-menu
              aria-label={t("events.menu")}
              title={t("events.menu")}
              className="inline-flex size-(--control-h) items-center justify-center rounded-[3px] hover:bg-raised data-popup-open:bg-raised"
            >
              <EllipsisIcon className="size-3.5" />
            </Menu.Trigger>
            <Menu.Portal>
              <Menu.Positioner
                className={MENU_POSITIONER}
                align="end"
                sideOffset={4}
              >
                <Menu.Popup data-events-menu-popup className={MENU_POPUP}>
                  <Menu.Item
                    data-menu="clear-workspace"
                    className={cn(MENU_ITEM, "text-danger")}
                    onClick={() => events.run({ kind: "clear_workspace" })}
                  >
                    {t("events.clear")}
                  </Menu.Item>
                </Menu.Popup>
              </Menu.Positioner>
            </Menu.Portal>
          </Menu.Root>
        </div>
      </div>

      <div
        data-event-list
        data-scroll
        className="min-h-0 flex-1 divide-y overflow-y-auto"
      >
        {rows.map((row) => (
          <EventRow
            key={row.id}
            row={row}
            t={t}
            locked={locked}
            onSelect={() => selectAndFocus(row)}
            onFocusWave={() => focusWave(row)}
            onShowMap={
              row.lat !== null && row.lon !== null
                ? () =>
                    actions.showOnMap({
                      lat: row.lat as number,
                      lon: row.lon as number,
                    })
                : null
            }
            onRemove={(keepPicks) =>
              events.run({
                kind: "remove_event",
                id: row.id,
                keep_picks: keepPicks,
              })
            }
          />
        ))}
      </div>
    </div>
  )
}

/**
 * Collapsible tray of unassociated picks; hidden completely when count is 0
 * so single-event views stay uncluttered.
 */
export function UnassociatedTray({
  event,
  t,
  send,
  defaultOpen = false,
}: {
  event: EventView
  t: Translate
  send: (section: Section, cmd: EventCommand) => void
  defaultOpen?: boolean
}) {
  const events = useEventActions()
  // The fold held for the current event. `defaultOpen` is taken once, when
  // the tray first appears for that event, not when it mounts: the review
  // inspector's 3 挑選 is there, empty, before any pick arrives. Then only
  // the user's toggle moves it; a later `defaultOpen` (a pick landing in the
  // table, or the table emptying) does not, since nothing reorganises itself
  // while the user works (docs/UI_REDESIGN.md, phase 5). Another current
  // event drops it and takes the default again.
  const [held, setHeld] = useState<{ id: string; open: boolean } | null>(null)
  const current = held?.id === event.current_id ? held : null
  const locked = event.pending !== null
  const loose = unassociatedRows(event)
  const count = Math.max(event.unassociated, loose.length)

  if (current === null && count > 0) {
    setHeld({ id: event.current_id, open: defaultOpen })
  } else if (current === null && held !== null) {
    setHeld(null)
  }
  if (count === 0) {
    return null
  }
  const unfolded = current?.open ?? defaultOpen

  return (
    <div className="flex shrink-0 flex-col border-t bg-panel">
      <div className="flex h-[calc(var(--control-h)+6px)] min-w-0 items-center pr-1">
        <button
          type="button"
          tabIndex={0}
          data-ui="control"
          data-unassociated-toggle
          aria-expanded={unfolded}
          className="flex h-full min-w-0 flex-1 items-center gap-1.5 px-2 text-left text-ui-sm text-muted-foreground hover:bg-raised hover:text-foreground"
          onClick={() => setHeld({ id: event.current_id, open: !unfolded })}
        >
          {unfolded ? (
            <ChevronDownIcon className="size-3 shrink-0" />
          ) : (
            <ChevronRightIcon className="size-3 shrink-0" />
          )}
          <span data-unassociated-count={count} className="truncate">
            {fill(t("events.unassociated"), { count: String(count) })}
          </span>
        </button>
        {unfolded && loose.length > 1 ? (
          <Button
            data-ui="control"
            data-associate-all
            size="xs"
            variant="ghost"
            disabled={locked}
            title={locked ? t("events.busy") : t("events.associate_all")}
            className="h-[calc(var(--control-h)-2px)] shrink-0 px-1.5 text-ui-sm text-accent"
            onClick={() => {
              void events.sequence(
                loose.map((row) => ({ type: "associate_pick", id: row.id }))
              )
            }}
          >
            {t("events.associate_all")}
          </Button>
        ) : null}
        {loose.length > 0 ? (
          <Button
            data-ui="control"
            data-clear-unassociated
            size="xs"
            variant="ghost"
            disabled={locked}
            title={locked ? t("events.busy") : t("events.delete_unassociated")}
            className="h-[calc(var(--control-h)-2px)] shrink-0 px-1.5 text-ui-sm text-muted-foreground hover:text-danger"
            onClick={() => {
              void events.sequence(
                loose.map((row) => ({ type: "delete_pick", id: row.id }))
              )
            }}
          >
            <Trash2Icon className="size-3" />
          </Button>
        ) : null}
      </div>
      {unfolded ? (
        <UnassociatedTable
          rows={loose}
          t={t}
          locked={locked}
          onAssociate={(id) => send("events", { type: "associate_pick", id })}
          onDelete={(id) => send("events", { type: "delete_pick", id })}
        />
      ) : null}
    </div>
  )
}

function shortCoords(lat: number | null, lon: number | null): string | null {
  if (lat === null || lon === null) {
    return null
  }
  const ns = lat < 0 ? "S" : "N"
  const ew = lon < 0 ? "W" : "E"
  return `${Math.abs(lat).toFixed(2)}°${ns} ${Math.abs(lon).toFixed(2)}°${ew}`
}

function EventRow({
  row,
  t,
  locked,
  onSelect,
  onFocusWave,
  onShowMap,
  onRemove,
}: {
  row: EventListRow
  t: Translate
  locked: boolean
  onSelect: () => void
  onFocusWave: () => void
  onShowMap: (() => void) | null
  onRemove: (keepPicks: boolean) => void
}) {
  const { offsetSeconds } = useTimeZone()
  const stamp = localStamp(row.time, offsetSeconds)
  const coords = shortCoords(row.lat, row.lon)
  const picksTip = fill(t("events.picks_tip"), {
    picks: String(row.picks),
    stations: String(row.stations),
  })
  const items = (Item: typeof Menu.Item | typeof ContextMenu.Item) => (
    <>
      {locked ? (
        <div data-busy-reason className={MENU_LABEL}>
          {t("events.busy")}
        </div>
      ) : null}
      <Item
        data-menu="remove-keep"
        className={MENU_ITEM}
        disabled={locked}
        onClick={() => onRemove(true)}
      >
        {t("events.remove_keep")}
      </Item>
      <Item
        data-menu="remove-all"
        className={cn(MENU_ITEM, "text-danger")}
        disabled={locked}
        onClick={() => onRemove(false)}
      >
        {t("events.remove_all")}
      </Item>
    </>
  )
  return (
    <ContextMenu.Root>
      <ContextMenu.Trigger
        data-event-row={row.id}
        data-number={row.number}
        data-current={row.current ? "true" : "false"}
        data-dirty={row.dirty ? "true" : "false"}
        role="button"
        tabIndex={-1}
        title={locked && !row.current ? t("events.busy") : stamp}
        className={cn(
          "group relative flex min-w-0 cursor-pointer flex-col gap-0.5 py-1.5 pr-1.5 pl-2.5 text-ui-sm select-none focus-visible:z-10",
          FOCUS_RING,
          row.current ? "bg-raised" : "hover:bg-raised/60"
        )}
        onClick={(click) => {
          if (!locked && click.currentTarget.contains(click.target as Node)) {
            onSelect()
          }
        }}
      >
        {row.current ? (
          <span
            data-event-accent
            className="absolute inset-y-0 left-0 w-[2px] bg-accent"
          />
        ) : null}
        <div className="flex min-w-0 items-center gap-1.5 font-mono tabular-nums">
          <span
            data-event-number
            className={cn(
              "inline-flex h-4 min-w-6 shrink-0 items-center justify-center rounded-[2px] px-1 text-micro font-semibold",
              row.current
                ? "bg-accent text-accent-foreground"
                : "bg-raised text-muted-foreground"
            )}
          >
            {row.label}
          </span>
          <span
            data-event-magnitude
            className={cn(
              "inline-flex h-4 shrink-0 items-center rounded-[2px] px-1 font-semibold",
              row.magnitude === "—"
                ? "text-muted-foreground"
                : "bg-panel text-foreground"
            )}
            title={magnitudeRowTitle(row, t) ?? undefined}
          >
            {row.magnitude}
          </span>
          <MagnitudeWarning warnings={row.magnitudeWarnings} t={t} />
          <span data-event-time className="shrink-0 text-foreground/90">
            {row.time === null ? "—" : stamp.slice(11)}
          </span>
          <span
            data-event-chips
            title={row.chips.map((chip) => t(CHIP_TEXT[chip])).join(" · ")}
            className="flex h-4 min-w-0 flex-1 flex-wrap items-center gap-0.5 overflow-hidden"
          >
            {row.chips.map((chip) => (
              <Chip key={chip} chip={chip}>
                {t(CHIP_TEXT[chip])}
              </Chip>
            ))}
          </span>
          <div className="flex shrink-0 items-center gap-0.5">
            {row.time !== null ? (
              <button
                type="button"
                tabIndex={0}
                data-ui="control"
                data-event-focus-wave
                aria-label={t("events.focus_wave")}
                title={t("events.focus_wave")}
                className="invisible inline-flex size-[18px] items-center justify-center rounded-[3px] text-muted-foreground group-hover:visible hover:bg-panel hover:text-foreground focus-visible:visible"
                onClick={(click) => {
                  click.stopPropagation()
                  onFocusWave()
                }}
              >
                <CrosshairIcon className="size-3" />
              </button>
            ) : null}
            {onShowMap ? (
              <button
                type="button"
                tabIndex={0}
                data-ui="control"
                data-event-show-map
                aria-label={t("inspector.show_on_map")}
                title={t("inspector.show_on_map")}
                className="invisible inline-flex size-[18px] items-center justify-center rounded-[3px] text-muted-foreground group-hover:visible hover:bg-panel hover:text-foreground focus-visible:visible"
                onClick={(click) => {
                  click.stopPropagation()
                  onShowMap()
                }}
              >
                <MapPinIcon className="size-3" />
              </button>
            ) : null}
            <button
              type="button"
              tabIndex={0}
              data-ui="control"
              data-event-remove
              disabled={locked}
              aria-label={t("events.remove_all")}
              title={locked ? t("events.busy") : t("events.remove_all")}
              className="inline-flex size-[18px] shrink-0 cursor-pointer items-center justify-center rounded-[3px] text-muted-foreground/70 transition-colors hover:bg-danger/15 hover:text-danger disabled:opacity-40"
              onClick={(click) => {
                click.stopPropagation()
                onRemove(false)
              }}
            >
              <Trash2Icon className="size-3" />
            </button>
            <Menu.Root>
              <Menu.Trigger
                data-ui="control"
                data-event-row-menu
                aria-label={t("events.row_menu")}
                title={locked ? t("events.busy") : t("events.row_menu")}
                className="invisible inline-flex size-[18px] shrink-0 items-center justify-center rounded-[3px] text-muted-foreground group-hover:visible hover:bg-panel hover:text-foreground focus-visible:visible data-popup-open:visible"
                onClick={(click) => click.stopPropagation()}
              >
                <EllipsisIcon className="size-3" />
              </Menu.Trigger>
              <Menu.Portal>
                <Menu.Positioner
                  className={MENU_POSITIONER}
                  align="end"
                  sideOffset={2}
                >
                  <Menu.Popup data-event-row-popup className={MENU_POPUP}>
                    {items(Menu.Item)}
                  </Menu.Popup>
                </Menu.Positioner>
              </Menu.Portal>
            </Menu.Root>
          </div>
        </div>
        <div className="flex min-w-0 items-center justify-between gap-2 pl-7 font-mono text-micro text-muted-foreground tabular-nums">
          <span className="min-w-0 truncate">
            {coords ? `${coords} · ` : ""}
            <span data-event-depth>{rowDepth(row, t)}</span>
          </span>
          <span className="flex shrink-0 items-center gap-1.5">
            <span data-event-quality>{row.quality}</span>
            <span data-event-picks title={picksTip}>
              {row.picks}/{row.stations}
            </span>
          </span>
        </div>
      </ContextMenu.Trigger>
      <ContextMenu.Portal>
        <ContextMenu.Positioner className={MENU_POSITIONER}>
          <ContextMenu.Popup data-event-row-popup className={MENU_POPUP}>
            {items(ContextMenu.Item)}
          </ContextMenu.Popup>
        </ContextMenu.Positioner>
      </ContextMenu.Portal>
    </ContextMenu.Root>
  )
}

function Chip({ chip, children }: { chip: EventChip; children: ReactNode }) {
  return (
    <span
      data-event-chip={chip}
      className={cn(
        "flex h-4 shrink-0 items-center gap-0.5 rounded-[3px] px-1 font-sans text-micro leading-none",
        chip === "dirty"
          ? "bg-panel text-foreground"
          : chip === "stale"
            ? "border border-accent/60 text-accent"
            : "border text-muted-foreground"
      )}
    >
      {children}
      {chip === "dirty" ? (
        <span className="size-1.5 rounded-full bg-accent" />
      ) : null}
    </span>
  )
}

function UnassociatedTable({
  rows,
  t,
  locked,
  onAssociate,
  onDelete,
}: {
  rows: UnassociatedRow[]
  t: Translate
  locked: boolean
  onAssociate: (id: string) => void
  onDelete: (id: string) => void
}) {
  const { offsetSeconds } = useTimeZone()
  const selectedPick = useWorkspace((state) => state.selectedPick)
  const focus = useFocusPick()
  if (rows.length === 0) {
    return (
      <p
        data-ui="label"
        data-unassociated-empty
        className="px-2 py-2 text-center text-ui-sm text-muted-foreground"
      >
        {t("events.unassociated_none")}
      </p>
    )
  }
  return (
    <div
      data-unassociated-table
      data-scroll
      className="max-h-[192px] min-w-0 overflow-y-auto border-t px-1"
    >
      <table className="w-full table-fixed border-collapse">
        <colgroup>
          <col />
          <col className="w-[24px]" />
          <col className="w-[100px]" />
          <col className="w-[54px]" />
          <col className="w-[34px]" />
          <col className="w-[38px]" />
        </colgroup>
        <thead className="sticky top-0 z-10 bg-panel">
          <tr className="h-5 border-b text-micro text-muted-foreground">
            <th className="truncate px-1 text-left font-normal">
              {t("event.col_station")}
            </th>
            <th className="truncate text-left font-normal">
              {t("event.col_phase")}
            </th>
            <th className="truncate px-1 text-left font-normal">
              {t("event.col_time")}
            </th>
            <th className="truncate px-1 text-left font-normal">
              {t("events.col_method")}
            </th>
            <th className="truncate px-1 text-right font-normal">
              {t("events.col_probability")}
            </th>
            <th />
          </tr>
        </thead>
        <tbody>
          {rows.map((row) => {
            const active = selectedPick === row.id
            return (
              <tr
                key={row.id}
                data-unassociated-row={row.id}
                data-active={active ? "true" : "false"}
                title={row.nslc}
                className={cn(
                  "group h-(--list-row) cursor-default border-b border-border/30 font-mono text-ui-sm tabular-nums hover:bg-raised",
                  active && "bg-raised shadow-[inset_2px_0_0_var(--accent)]"
                )}
                onClick={() => focus(row)}
              >
                <td className="truncate px-1">
                  {row.code}
                  <span className="ml-0.5 text-muted-foreground">
                    {row.component}
                  </span>
                </td>
                <td
                  className={cn(
                    "font-semibold",
                    row.phase === "P"
                      ? "text-phase-p"
                      : row.phase === "S"
                        ? "text-phase-s"
                        : "text-muted-foreground"
                  )}
                >
                  {row.phase}
                </td>
                <td className="truncate px-1">
                  {clockMs(row.time, offsetSeconds)}
                </td>
                <td className="truncate px-1 font-sans text-muted-foreground">
                  {formatPickMethod(row.method, t)}
                </td>
                <td className="truncate px-1 text-right">
                  {probabilityText(row.probability)}
                </td>
                <td className="text-right whitespace-nowrap">
                  <button
                    type="button"
                    tabIndex={0}
                    data-ui="control"
                    data-associate={row.id}
                    disabled={locked}
                    aria-label={t("pick.associate")}
                    title={locked ? t("events.busy") : t("pick.associate")}
                    className="inline-flex size-[18px] items-center justify-center rounded-[3px] text-muted-foreground hover:bg-panel hover:text-accent disabled:opacity-50"
                    onClick={(click) => {
                      click.stopPropagation()
                      onAssociate(row.id)
                    }}
                  >
                    <PlusIcon className="size-3" />
                  </button>
                  <button
                    type="button"
                    tabIndex={0}
                    data-ui="control"
                    data-unassociated-delete={row.id}
                    disabled={locked}
                    aria-label={t("inspector.pick_delete")}
                    title={
                      locked ? t("events.busy") : t("inspector.pick_delete")
                    }
                    className="invisible inline-flex size-[18px] items-center justify-center rounded-[3px] text-muted-foreground group-hover:visible hover:bg-panel hover:text-danger focus-visible:visible disabled:opacity-50"
                    onClick={(click) => {
                      click.stopPropagation()
                      onDelete(row.id)
                    }}
                  >
                    <XIcon className="size-3" />
                  </button>
                </td>
              </tr>
            )
          })}
        </tbody>
      </table>
    </div>
  )
}
