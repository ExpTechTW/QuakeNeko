import { useEffect, useRef } from "react"
import {
  ChevronDownIcon,
  DatabaseIcon,
  Redo2Icon,
  SaveIcon,
  Undo2Icon,
} from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { ProgressTrack } from "@/components/ProgressBar.tsx"
import { Button } from "@/components/ui/button.tsx"
import { MagnitudeWarning } from "@/event/MagnitudeWarning.tsx"
import { NO_WARNINGS } from "@/event/panel.ts"
import { formatBinding, useKeybindings } from "@/state/keybindings.ts"
import { isMac } from "@/state/keys.ts"
import { noticeHub } from "@/state/hub.ts"
import {
  useActions,
  useEngine,
  useEventActions,
  useLocale,
  useSessionSelector,
} from "@/state/provider.tsx"
import {
  reviewDesk,
  useCloseRequests,
  useDesk,
  useReferenceOrigin,
  useReviewNotices,
} from "@/state/review.ts"
import { cn } from "cn"
import {
  currentMagnitude,
  deskDirty,
  roleChipView,
  scopeChipView,
  windowNumber,
} from "./deskChips.ts"
import { progressPercent } from "./job.ts"

/**
 * The review desk's own parts (docs/DESIGN.md, "Manual window"): its hand-off
 * effects, its role and data scope chips, and its undo, redo and save.
 */

/**
 * What the review desk does by itself, drawing nothing; mounted for as long
 * as the manual window is open (src/shell/AppShell.tsx), so nothing waits on
 * the 資料 tab being shown:
 * - each `review` notice becomes the desk's next hand-off
 *   (`ReviewDesk.request`), which the history query in 資料 loads;
 * - each hand-off, the opening one included, unfolds both side panels, the
 *   left one on 資料 (this window's workspace only);
 * - a catalogue row's time (`qn:history-pick-time`) goes to the history
 *   query, showing 資料; with 檔案 showing it does nothing;
 * - files that load become the desk's data scope;
 * - a catalogue hand-off's earthquake is looked up in the catalogue the
 *   desk mirrors, which may come after the hand-off, and kept as the
 *   desk's reference (`ReviewDesk.resolveReference`);
 * - closing the window with unsaved events asks about them.
 */
export function ReviewDeskEffects() {
  const engine = useEngine()
  const actions = useActions()
  useReviewNotices(engine)
  useCloseRequests(engine, actions.askClose)
  const seq = useDesk(engine, (state) => state.seq)
  const catalog = useSessionSelector((state) => state.catalog)
  const waiting = useDesk(
    engine,
    (state) => state.reference !== null && state.reference.origin === null
  )

  useEffect(() => {
    if (waiting && catalog !== null) {
      reviewDesk(engine).resolveReference(catalog.items)
    }
  }, [catalog, engine, waiting])

  const opened = useRef(0)
  useEffect(() => {
    if (seq === 0 || seq === opened.current) {
      return
    }
    opened.current = seq
    actions.setLeft({ tab: "data", collapsed: false })
    actions.setEventPanel({ collapsed: false })
  }, [actions, seq])

  useEffect(() => {
    const onPickTime = (ev: Event) => {
      const detail = (ev as CustomEvent<{ t0?: unknown; t1?: unknown }>).detail
      const t0 = detail?.t0
      const t1 = detail?.t1
      if (
        typeof t0 !== "number" ||
        typeof t1 !== "number" ||
        !Number.isFinite(t0) ||
        !Number.isFinite(t1) ||
        t1 <= t0
      ) {
        return
      }
      const desk = reviewDesk(engine)
      if (desk.getState().source !== "history") {
        return
      }
      desk.pickTime(t0, t1)
      actions.setLeft({ tab: "data", collapsed: false })
    }
    window.addEventListener("qn:history-pick-time", onPickTime)
    return () => window.removeEventListener("qn:history-pick-time", onPickTime)
  }, [actions, engine])

  useEffect(() => {
    // What the hub replays was loaded before this desk started.
    let replaying = true
    const stop = noticeHub(engine).listen((notice) => {
      if (!replaying && notice.type === "mseed_loaded") {
        reviewDesk(engine).setScope({ kind: "file" })
      }
    })
    replaying = false
    return stop
  }, [engine])

  return null
}

const CHIP =
  "inline-flex h-4 shrink-0 items-center gap-1 rounded-[2px] border px-1 text-micro font-medium whitespace-nowrap"

/** The live window's role chip, `即時`. */
export function LiveRoleChip() {
  const { t } = useLocale()
  return (
    <span
      data-ui="label"
      data-role-chip="live"
      title={t("live.shell.role_tip")}
      className={cn(CHIP, "border-live/50 text-live")}
    >
      {t("waves.live")}
    </span>
  )
}

/**
 * The review desk's role chip, `審閱 #1 ML 3.4 ● 未儲存`: the window's
 * number, the current event's magnitude (else a catalogue hand-off's, as a
 * reference) and the unsaved state, each only when it exists.
 */
export function ReviewRoleChip() {
  const { t } = useLocale()
  const engine = useEngine()
  const label = useDesk(engine, (state) => state.label)
  const reference = useReferenceOrigin(engine, true)
  const value = useSessionSelector(
    (state) => currentMagnitude(state.event)?.value ?? null
  )
  const type = useSessionSelector(
    (state) => currentMagnitude(state.event)?.type ?? null
  )
  const lowerBound = useSessionSelector(
    (state) => currentMagnitude(state.event)?.lower_bound ?? false
  )
  // The engine's own list, or the shared empty one: the same value until
  // the event changes.
  const warnings = useSessionSelector(
    (state) => currentMagnitude(state.event)?.warnings ?? NO_WARNINGS
  )
  const dirty = useSessionSelector((state) => deskDirty(state.event))
  const view = roleChipView(
    {
      number: windowNumber(label),
      magnitude:
        value !== null && type !== null
          ? { value, type, lower_bound: lowerBound, warnings }
          : null,
      reference: reference
        ? { value: reference.magnitude, type: reference.mag_type }
        : null,
      dirty,
    },
    t
  )
  return (
    <span
      data-ui="label"
      data-role-chip="review"
      data-dirty={dirty ? "true" : "false"}
      title={t("review.shell.role_tip")}
      className={cn(CHIP, "border-accent/40 bg-accent/10 text-accent")}
    >
      <span data-role-name>{view.role}</span>{" "}
      {view.magnitude !== null ? (
        <span
          data-role-magnitude={view.fromReference ? "reference" : "event"}
          title={
            view.fromReference
              ? t("review.shell.role_reference")
              : view.lowerBound
                ? t("event.mag_lower_bound")
                : undefined
          }
          className="font-mono"
        >
          {view.magnitude}
        </span>
      ) : null}
      <MagnitudeWarning warnings={view.warnings} t={t} />{" "}
      {view.unsaved !== null ? (
        <span data-role-unsaved className="text-warn">
          <span aria-hidden="true">●</span> {view.unsaved}
        </span>
      ) : null}
    </span>
  )
}

/**
 * The review desk's data scope chip: what it loaded (`自動事件 qn-a · 8 站 ·
 * 03:42:50–03:45:50`) and, while the engine reports the fetch, its real
 * progress. A click shows 資料, where the data is changed.
 */
export function ScopeChip() {
  const { t } = useLocale()
  const engine = useEngine()
  const actions = useActions()
  const { offsetSeconds } = useTimeZone()
  const scope = useDesk(engine, (state) => state.scope)
  const history = useSessionSelector((state) => state.history)
  const mseed = useSessionSelector((state) => state.mseed)
  const view = scopeChipView({ scope, history, mseed, offsetSeconds }, t)
  return (
    <Button
      data-ui="control"
      data-scope-chip
      data-scope-kind={view.kind}
      data-scope-state={view.state}
      variant="outline"
      size="xs"
      title={`${view.text}\n${t("review.shell.scope_tip")}`}
      onClick={() => actions.setLeft({ tab: "data", collapsed: false })}
      className="relative h-[24px] max-w-[34rem] min-w-0 shrink cursor-pointer justify-start gap-1.5 overflow-hidden border-input px-2 text-ui-sm font-normal text-foreground"
    >
      <DatabaseIcon className="size-3.5 shrink-0 text-muted-foreground" />
      <span className="shrink-0 text-muted-foreground">
        {t("review.shell.data_tab")}
      </span>{" "}
      <span data-scope-label className="min-w-0 truncate font-mono">
        {view.label}
      </span>
      {view.status !== null ? (
        <>
          {" "}
          <span aria-hidden="true" className="shrink-0 text-dim">
            ·
          </span>{" "}
          <span
            data-scope-status
            className={cn(
              "shrink-0 font-mono",
              view.state === "error" ? "text-danger" : "text-muted-foreground"
            )}
          >
            {view.status}
          </span>
        </>
      ) : null}
      <ChevronDownIcon className="size-3 shrink-0 text-muted-foreground" />
      {view.state === "loading" ? (
        // The shared progress bar: the engine's fraction, or the track's
        // pulse while it has no total yet.
        <ProgressTrack
          fraction={view.fraction}
          label={view.status ?? view.label}
          className="absolute inset-x-0 bottom-0"
          trackData={{ "data-scope-track": "" }}
          fillData={{
            "data-scope-progress":
              view.fraction === null
                ? undefined
                : String(progressPercent(view.fraction, 1) ?? 0),
          }}
        />
      ) : null}
    </Button>
  )
}

/** The review desk's undo and redo (`⟲ ⟳`) and save (`儲存 ⌘S`). */
export function ReviewActions() {
  const { t } = useLocale()
  const events = useEventActions()
  const keybindings = useKeybindings()
  // The engine refuses edits and saves while a job runs.
  const locked = useSessionSelector((state) => state.event?.pending != null)
  const mac = isMac()
  const undoKey = formatBinding("global.undo", mac, keybindings)
  const redoKey = formatBinding("global.redo", mac, keybindings)
  const saveKey = formatBinding("global.save", mac, keybindings)
  const tip = (label: string, key: string) =>
    locked ? t("event.busy") : key ? `${label} (${key})` : label
  return (
    <div className="flex shrink-0 items-center gap-0.5">
      <Button
        data-ui="control"
        data-top-action="undo"
        size="icon"
        variant="ghost"
        disabled={locked}
        aria-label={t("keys.undo")}
        title={tip(t("keys.undo"), undoKey)}
        onClick={() => events.command({ type: "undo" })}
      >
        <Undo2Icon className="size-3.5" />
      </Button>
      <Button
        data-ui="control"
        data-top-action="redo"
        size="icon"
        variant="ghost"
        disabled={locked}
        aria-label={t("keys.redo")}
        title={tip(t("keys.redo"), redoKey)}
        onClick={() => events.command({ type: "redo" })}
      >
        <Redo2Icon className="size-3.5" />
      </Button>
      <span aria-hidden="true" className="mx-1 h-4 w-px bg-border" />
      <Button
        data-ui="control"
        data-top-action="save"
        size="xs"
        variant="outline"
        disabled={locked}
        title={tip(t("keys.save"), saveKey)}
        onClick={() => events.command({ type: "save_event" })}
      >
        <SaveIcon className="size-3" />
        {t("eventpanel.save")}
        {saveKey ? (
          <span className="font-mono text-micro text-muted-foreground">
            {saveKey}
          </span>
        ) : null}
      </Button>
    </div>
  )
}
