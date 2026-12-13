import { Redo2Icon, Undo2Icon, XIcon } from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import type { EventCommand, EventView, MessageView } from "@/engine/client.ts"
import { fill } from "@/i18n/index.ts"
import { isMac, keyCap } from "@/state/keys.ts"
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
import {
  ActionButton,
  ChoiceMenu,
  MessageLine,
  PanelSection,
  ReasonLine,
} from "./controls.tsx"
import { clockMs, signed } from "./format.ts"
import {
  autoPickCommand,
  disabledReason,
  isManual,
  isPhase,
  METHODS,
  nextPolarity,
  nextWeight,
  pickRows,
  pickSummary,
  polarityGlyph,
  rowForPick,
  runningSection,
  type PickRow,
  type Section,
  type Translate,
} from "./panel.ts"

/** 1 挑選: the pick table, undo/redo, and auto-pick over what is on screen. */
export function PicksSection({
  event,
  t,
  open,
  primary,
  message,
  send,
}: {
  event: EventView
  t: Translate
  open: boolean
  primary: boolean
  message: MessageView | null
  send: (section: Section, cmd: EventCommand) => void
}) {
  const actions = useActions()
  const mode = useAppMode()
  const mseed = useSessionSelector((state) => state.mseed)
  const history = useSessionSelector((state) => state.history)
  const store = useWorkspaceStore()
  const now = useEngineNow()
  const showAutoPick =
    (mode === "file" && mseed !== null) ||
    (mode === "history" && history?.state === "ready")
  const waveRows = useWorkspace((state) => state.rows)
  const waveWindow = useWorkspace((state) => state.window)
  const method = useWorkspace((state) => state.prefs.method)
  const selectedPick = useWorkspace((state) => state.selectedPick)
  const locked = event.pending !== null
  const rows = pickRows(event)
  const mac = isMac()
  const mod = keyCap("Mod", mac)
  const shift = keyCap("Shift", mac)

  const auto = autoPickCommand(
    { rows: waveRows, window: waveWindow },
    method,
    now()
  )
  const autoReason = disabledReason(
    "picks",
    event.pending,
    event.prerequisites.autopick,
    t,
    "reason" in auto ? auto.reason : null
  )
  const autoDisabled =
    locked || event.prerequisites.autopick !== null || "reason" in auto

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

  const tools = (
    <>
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
        title={locked ? t("event.busy") : `${t("keys.redo")}  ${shift}${mod}Z`}
        onClick={() => send("picks", { type: "redo" })}
      >
        <Redo2Icon />
      </Button>
    </>
  )

  return (
    <PanelSection
      id="picks"
      index={1}
      title={t("inspector.step_pick")}
      open={open}
      summary={pickSummary(event.picks, t)}
      tools={tools}
      onToggle={() => actions.setEventPanel({ open: { picks: !open } })}
    >
      {rows.length === 0 ? (
        <p
          data-ui="label"
          data-picks-empty
          className="px-2 py-3 text-center break-words text-muted-foreground"
        >
          {t(showAutoPick ? "event.empty_picks" : "event.empty_picks_manual")}
        </p>
      ) : (
        <div
          data-pick-table
          data-scroll
          className="max-h-[264px] min-w-0 overflow-y-auto"
        >
          <table className="w-full table-fixed border-collapse">
            <colgroup>
              <col />
              <col className="w-[18px]" />
              <col className="w-[100px]" />
              <col className="w-[24px]" />
              <col className="w-[24px]" />
              <col className="w-[46px]" />
              <col className="w-[20px]" />
            </colgroup>
            <thead className="sticky top-0 z-10 bg-panel">
              <tr className="h-5 text-[11px] text-muted-foreground">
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
      {showAutoPick ? (
        <>
          <div className="flex min-w-0 items-center gap-1.5">
            <ChoiceMenu
              data="method"
              value={method}
              choices={METHODS}
              disabled={locked}
              title={t("inspector.auto_method")}
              onChange={(value) => actions.setPrefs({ method: value })}
            />
            <ActionButton
              data="autopick"
              label={t("inspector.run_auto")}
              primary={primary}
              running={runningSection(event.pending) === "picks"}
              disabled={autoDisabled}
              reason={autoReason}
              title={fill(t("event.autopick_hint"), {
                rows: String(waveRows.length),
              })}
              onClick={() => {
                const next = autoPickCommand(
                  store.getState(),
                  store.getState().prefs.method,
                  now()
                )
                if ("cmd" in next) {
                  send("picks", next.cmd)
                }
              }}
            />
          </div>
          <ReasonLine
            data="autopick"
            reason={autoDisabled ? autoReason : null}
          />
        </>
      ) : null}
      <MessageLine message={message} t={t} />
    </PanelSection>
  )
}

function PickTableRow({
  row,
  t,
  locked,
  stale,
  active,
  onFocus,
  onEdit,
}: {
  row: PickRow
  t: Translate
  locked: boolean
  stale: boolean
  active: boolean
  onFocus: () => void
  onEdit: (cmd: "polarity" | "weight" | "delete") => void
}) {
  const { offsetSeconds } = useTimeZone()
  const editable = !locked && isPhase(row.phase)
  // While a job runs the engine refuses pick edits: say why.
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
        "group h-6 cursor-default font-mono tabular-nums hover:bg-raised",
        active && "bg-raised shadow-[inset_2px_0_0_var(--accent)]"
      )}
      title={
        automatic
          ? `${row.nslc} · ${t("inspector.pick_auto")} (${row.method} ${probabilityText(row.probability)})`
          : row.nslc
      }
      onClick={onFocus}
    >
      <td className="truncate px-1">
        {row.code}
        <span className="ml-0.5 text-dim">{row.component}</span>
      </td>
      <td
        className={cn(
          row.phase === "P" && "text-phase-p",
          row.phase === "S" && "text-phase-s"
        )}
      >
        {row.phase}
      </td>
      <td className="truncate px-1">{clockMs(row.time, offsetSeconds)}</td>
      <td className="text-center">
        <button
          type="button"
          data-ui="control"
          data-polarity={row.polarity}
          disabled={!editable}
          title={busy ?? fill(t("event.polarity_cycle"), { value: glyph })}
          className={cn(
            "inline-flex h-[18px] w-[20px] items-center justify-center rounded-[3px] border border-transparent hover:border-border disabled:opacity-50",
            row.polarity === "unknown" ? "text-dim" : "text-foreground"
          )}
          onClick={(click) => {
            click.stopPropagation()
            onEdit("polarity")
          }}
        >
          {glyph}
        </button>
      </td>
      <td className="text-center">
        <button
          type="button"
          data-ui="control"
          data-weight={row.weight}
          disabled={!editable}
          title={
            busy ?? fill(t("event.weight_cycle"), { value: String(row.weight) })
          }
          className="inline-flex h-[18px] w-[20px] items-center justify-center rounded-[3px] border border-transparent hover:border-border disabled:opacity-50"
          onClick={(click) => {
            click.stopPropagation()
            onEdit("weight")
          }}
        >
          {row.weight}
        </button>
      </td>
      <td
        className={cn(
          "truncate px-1 text-right",
          row.residual === null ? "text-dim" : stale && "opacity-50"
        )}
      >
        {signed(row.residual, 2)}
      </td>
      <td className="text-center">
        <button
          type="button"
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
