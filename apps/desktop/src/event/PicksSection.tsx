import { Redo2Icon, Undo2Icon, XIcon } from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { Kbd } from "@/components/ui/kbd.tsx"
import type { EventCommand, EventView } from "@/engine/client.ts"
import { fill } from "@/i18n/index.ts"
import { useSection } from "@/state/config.ts"
import { isMac, keyCap } from "@/state/keys.ts"
import { usePrefsActions } from "@/state/prefs.ts"
import {
  useActions,
  useAppMode,
  useEngineNow,
  useSessionSelector,
  useWorkspace,
  useWorkspaceStore,
} from "@/state/provider.tsx"
import { probabilityText } from "@/wave/marks.ts"
import { cn } from "cn"
import { ChoiceMenu } from "./controls.tsx"
import { UnassociatedTray } from "./EventsSection.tsx"
import { clockMs, signed } from "./format.ts"
import {
  formatPickMethod,
  isManual,
  isPhase,
  METHODS,
  nextPolarity,
  nextWeight,
  pickRows,
  pickSummary,
  polarityGlyph,
  rowForPick,
  type PickRow,
  type Section,
  type Translate,
} from "./panel.ts"

/** Full-height Picks sub-tab: pick table, undo/redo, method selector, and unassociated tray. */
export function PicksTabView({
  event,
  t,
  send,
}: {
  event: EventView
  t: Translate
  send: (section: Section, cmd: EventCommand) => void
}) {
  const mode = useAppMode()
  const readOnly = mode !== "manual"
  const mseed = useSessionSelector((state) => state.mseed)
  const history = useSessionSelector((state) => state.history)
  const showAutoPick =
    mode === "manual" && (mseed !== null || history?.state === "ready")
  // The engine keeps it for every window (docs/STATE.md P12).
  const method = useSection("locate").method
  const prefs = usePrefsActions()
  const selectedPick = useWorkspace((state) => state.selectedPick)
  const locked = event.pending !== null
  const rows = pickRows(event)
  const mac = isMac()
  const mod = keyCap("Mod", mac)
  const shift = keyCap("Shift", mac)

  const focus = useFocusPick()

  const edit = (row: PickRow, cmd: "polarity" | "weight" | "delete") => {
    const id = row.id
    if (cmd === "polarity") {
      send("picks", {
        type: "set_polarity",
        id,
        polarity: nextPolarity(row.polarity),
      })
    } else if (cmd === "weight") {
      send("picks", {
        type: "set_weight",
        id,
        weight: nextWeight(row.weight),
      })
    } else {
      send("picks", { type: "delete_pick", id })
    }
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {/* Compact toolbar */}
      <div
        data-picks-toolbar
        className="flex h-[calc(var(--control-h)+6px)] shrink-0 items-center justify-between gap-2 border-b px-2"
      >
        <span className="truncate font-mono text-ui-sm text-muted-foreground tabular-nums">
          {pickSummary(event.picks, t)}
        </span>
        {!readOnly ? (
          <div className="flex shrink-0 items-center gap-1">
            {showAutoPick ? (
              <ChoiceMenu
                data="method"
                value={method}
                choices={METHODS.map((item) => ({
                  value: item.value,
                  label:
                    item.value === "phasenet"
                      ? t("event.method_ai")
                      : item.label,
                }))}
                disabled={locked}
                title={t("inspector.auto_method")}
                onChange={(value) => void prefs.setLocate({ method: value })}
              />
            ) : null}
            <Button
              data-ui="control"
              data-action="undo"
              size="icon-xs"
              variant="ghost"
              disabled={locked}
              aria-label={t("keys.undo")}
              title={locked ? t("event.busy") : `${t("keys.undo")}  ${mod}Z`}
              onClick={() => send("picks", { type: "undo" })}
            >
              <Undo2Icon />
            </Button>
            <Button
              data-ui="control"
              data-action="redo"
              size="icon-xs"
              variant="ghost"
              disabled={locked}
              aria-label={t("keys.redo")}
              title={
                locked ? t("event.busy") : `${t("keys.redo")}  ${shift}${mod}Z`
              }
              onClick={() => send("picks", { type: "redo" })}
            >
              <Redo2Icon />
            </Button>
          </div>
        ) : null}
      </div>

      {/* Main pick list or clean getting-started card */}
      {rows.length === 0 ? (
        <div className="flex min-h-0 flex-1 flex-col items-center justify-center gap-2.5 px-4 py-6 text-center">
          <div className="flex items-center gap-2">
            <Kbd className="h-6 min-w-6 rounded-[4px] border-phase-p/40 bg-phase-p/10 px-1.5 font-semibold text-phase-p">
              P
            </Kbd>
            <Kbd className="h-6 min-w-6 rounded-[4px] border-phase-s/40 bg-phase-s/10 px-1.5 font-semibold text-phase-s">
              S
            </Kbd>
          </div>
          <p
            data-ui="label"
            data-picks-empty
            className="max-w-[240px] text-ui-sm leading-relaxed break-words text-muted-foreground"
          >
            {t(showAutoPick ? "event.empty_picks" : "event.empty_picks_manual")}
          </p>
        </div>
      ) : (
        <div
          data-pick-table
          data-scroll
          className="min-h-0 flex-1 overflow-y-auto px-1.5 py-1"
        >
          <table className="w-full table-fixed border-collapse">
            {/* The time (HH:MM:SS.mmm) and residual (−12.34) columns are
                measured in the rows' own font, so they widen with the
                density instead of cutting the figures. */}
            <colgroup>
              <col />
              <col className="w-[24px]" />
              <col className="w-[calc(12ch+12px)] font-mono text-ui-sm" />
              <col className="w-[24px]" />
              <col className="w-[24px]" />
              <col className="w-[calc(6ch+10px)] font-mono text-ui-sm" />
              <col className="w-[20px]" />
            </colgroup>
            <thead className="sticky top-0 z-10 bg-panel">
              <tr className="h-6 border-b text-micro text-muted-foreground">
                <th className="truncate px-1 text-left font-normal">
                  {t("event.col_station")}
                </th>
                <th className="truncate text-left font-normal">
                  {t("event.col_phase")}
                </th>
                <th className="truncate px-1 text-left font-normal">
                  {t("event.col_time")}
                </th>
                <th className="truncate text-center font-normal">
                  {t("event.col_polarity")}
                </th>
                <th className="truncate text-center font-normal">
                  {t("event.col_weight")}
                </th>
                <th className="truncate px-1 text-right font-normal">
                  {t("event.col_residual")}
                </th>
                <th />
              </tr>
            </thead>
            <tbody>
              {rows.map((row) => (
                <PickTableRow
                  key={row.id}
                  row={row}
                  t={t}
                  locked={locked}
                  readOnly={readOnly}
                  stale={event.origin_stale}
                  active={selectedPick === row.id}
                  onFocus={() => focus(row)}
                  onEdit={(cmd) => edit(row, cmd)}
                />
              ))}
            </tbody>
          </table>
        </div>
      )}

      {!readOnly ? (
        <UnassociatedTray
          event={event}
          t={t}
          send={send}
          defaultOpen={rows.length === 0}
        />
      ) : null}
    </div>
  )
}

function PickTableRow({
  row,
  t,
  locked,
  readOnly,
  stale,
  active,
  onFocus,
  onEdit,
}: {
  row: PickRow
  t: Translate
  locked: boolean
  readOnly: boolean
  stale: boolean
  active: boolean
  onFocus: () => void
  onEdit: (cmd: "polarity" | "weight" | "delete") => void
}) {
  const { offsetSeconds } = useTimeZone()
  const editable = !readOnly && !locked && isPhase(row.phase)
  const busy = locked ? t("events.busy") : null
  const glyph = polarityGlyph(row.polarity)
  const automatic = !isManual(row)
  return (
    <tr
      data-pick-row={row.id}
      data-station={row.station}
      data-phase={row.phase}
      data-active={active ? "true" : "false"}
      className={cn(
        "group h-(--list-row) cursor-default border-b border-border/30 font-mono text-ui-sm tabular-nums hover:bg-raised",
        active && "bg-raised shadow-[inset_2px_0_0_var(--accent)]"
      )}
      title={
        automatic
          ? `${row.nslc} · ${t("inspector.pick_auto")} (${formatPickMethod(row.method, t)} ${probabilityText(row.probability)})`
          : row.nslc
      }
      onClick={onFocus}
    >
      <td className="truncate px-1">
        {row.code}
        <span className="ml-0.5 text-muted-foreground">{row.component}</span>
      </td>
      <td
        className={cn(
          "font-semibold",
          row.phase === "P" && "text-phase-p",
          row.phase === "S" && "text-phase-s"
        )}
      >
        {row.phase}
      </td>
      <td data-col="time" className="truncate px-1">
        {clockMs(row.time, offsetSeconds)}
      </td>
      <td className="text-center">
        {readOnly ? (
          <span
            className={
              row.polarity === "unknown"
                ? "text-muted-foreground"
                : "text-foreground"
            }
          >
            {glyph}
          </span>
        ) : (
          <button
            type="button"
            tabIndex={0}
            data-ui="control"
            data-polarity={row.polarity}
            disabled={!editable}
            title={busy ?? fill(t("event.polarity_cycle"), { value: glyph })}
            className={cn(
              "inline-flex h-[18px] w-[20px] items-center justify-center rounded-[3px] border border-transparent hover:border-border disabled:opacity-50",
              row.polarity === "unknown"
                ? "text-muted-foreground"
                : "text-foreground"
            )}
            onClick={(click) => {
              click.stopPropagation()
              onEdit("polarity")
            }}
          >
            {glyph}
          </button>
        )}
      </td>
      <td className="text-center">
        {readOnly ? (
          <span>{row.weight}</span>
        ) : (
          <button
            type="button"
            tabIndex={0}
            data-ui="control"
            data-weight={row.weight}
            disabled={!editable}
            title={
              busy ??
              fill(t("event.weight_cycle"), { value: String(row.weight) })
            }
            className="inline-flex h-[18px] w-[20px] items-center justify-center rounded-[3px] border border-transparent hover:border-border disabled:opacity-50"
            onClick={(click) => {
              click.stopPropagation()
              onEdit("weight")
            }}
          >
            {row.weight}
          </button>
        )}
      </td>
      <td
        data-col="residual"
        className={cn(
          "truncate px-1 text-right",
          row.residual === null ? "text-dim" : stale && "opacity-50"
        )}
      >
        {signed(row.residual, 2)}
      </td>
      <td className="text-center">
        {!readOnly ? (
          <button
            type="button"
            tabIndex={0}
            data-ui="control"
            data-pick-delete
            disabled={!editable}
            aria-label={t("inspector.pick_delete")}
            title={busy ?? t("inspector.pick_delete")}
            className="invisible inline-flex size-[18px] items-center justify-center rounded-[3px] text-muted-foreground group-hover:visible hover:text-danger focus-visible:visible disabled:opacity-50"
            onClick={(click) => {
              click.stopPropagation()
              onEdit("delete")
            }}
          >
            <XIcon className="size-3" />
          </button>
        ) : null}
      </td>
    </tr>
  )
}

/**
 * Centres a pick in a fixed window of the current span, selects its row
 * (adding the channel when its station has none) and selects the pick. The
 * picks table and the unassociated table share it.
 */
export function useFocusPick(): (pick: {
  id: string
  nslc: string
  time: number
}) => void {
  const actions = useActions()
  const store = useWorkspaceStore()
  const now = useEngineNow()
  return (pick) => {
    let target = rowForPick(
      store.getState().rows.map((item) => item.nslc),
      pick.nslc
    )
    if (target === null) {
      actions.addRows([pick.nslc])
      target = pick.nslc
    }
    if (Number.isFinite(pick.time)) {
      actions.goTo(pick.time, now(), 0.5)
    }
    actions.select(target, "only")
    actions.setSelectedPick(pick.id)
  }
}
