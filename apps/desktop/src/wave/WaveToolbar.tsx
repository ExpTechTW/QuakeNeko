import {
  Fragment,
  memo,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react"
import { Menu } from "@base-ui/react/menu"
import {
  ChevronDownIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  EllipsisIcon,
  MinusIcon,
  PlusIcon,
  Undo2Icon,
} from "lucide-react"

import { Button, buttonVariants } from "@/components/ui/button.tsx"
import { ChannelPresetMenu } from "@/shell/ChannelPresetMenu.tsx"
import {
  useActions,
  useAppMode,
  useEngineNow,
  useLocale,
  useWorkspace,
  useWorkspaceStore,
} from "@/state/provider.tsx"
import { windowSpan } from "@/state/workspace.ts"
import { cn } from "cn"
import { CHECK, ITEM, POPUP, POSITIONER, SEPARATOR } from "./menu.ts"
import { formatSpan, presetIndex, SPAN_PRESETS } from "./span.ts"
import { SpectroDbControl } from "./SpectroDbControl.tsx"
import type { ToolbarGroupId } from "./toolbarFit.ts"
import {
  AutoLocating,
  AutoPickButton,
  ChannelsControl,
  Legend,
  LiveControl,
  PickDisplayControl,
  PickTools,
  RowHeightControl,
  Separator,
  SortControl,
  SpectroControl,
  useAutoLocating,
  useAutoPickShown,
  useLiveVariant,
  ViewControl,
  WaveFilterControl,
  Why,
} from "./toolbarGroups.tsx"
import { useToolbarFit } from "./useToolbarFit.ts"

/**
 * The groups in reading order, left to right, on the line and in `⋯`.
 * 自動挑選 (review desk) sits right after `picks`, on the line whether or
 * not P S are.
 */
const LINE_ORDER: readonly ToolbarGroupId[] = [
  "live",
  "view",
  "filter",
  "spectro",
  "picks",
  "pickDisplay",
  "sort",
  "rowHeight",
  "channels",
  "legend",
]

/** A popover a `⋯` entry opens at `⋯`: its control is a form, not a menu. */
type Panel = "spectro" | "channels"

/**
 * The wave pane toolbar (docs/DESIGN.md, "Wave pane"; docs/UI_REDESIGN.md
 * 3.1): one line in both windows. Time, live or fit, view, filter, the
 * spectrogram's dB, P S and 自動挑選 (review desk), display and rows, the
 * legend, then the overflow `⋯`. What does not fit moves into `⋯` from the
 * least essential end (`TOOLBAR_PRIORITY` in `./toolbarFit.ts`); the time
 * group, 自動挑選 and `⋯` always stay. Keys act through the pane
 * (`src/panes/WavePane.tsx`), whether their control is on the line or in
 * `⋯`.
 *
 * It takes no props and reads only the slices it shows, so the pane redrawing
 * for each event push leaves it be.
 */
export const WaveToolbar = memo(function WaveToolbar() {
  const { t } = useLocale()
  const mode = useAppMode()
  const liveVariant = useLiveVariant()
  const hasSpectro = useWorkspace((state) =>
    state.rows.some((row) => row.kind === "spectrogram")
  )
  const locating = useAutoLocating()
  const hasAutopick = useAutoPickShown()
  const hasLive = liveVariant !== null
  const hasPicks = mode === "manual"
  const present = useMemo(
    () =>
      LINE_ORDER.filter((id) => {
        switch (id) {
          case "live":
            return hasLive
          case "picks":
            return hasPicks
          case "spectro":
            return hasSpectro
          default:
            return true
        }
      }),
    [hasLive, hasPicks, hasSpectro]
  )
  const fit = useToolbarFit(present, locating, hasAutopick)
  // Only groups still offered: a fit is a render behind a group withdrawn.
  const moved = fit.moved.filter((id) => present.includes(id))
  const inMenu = new Set(moved)
  const onLine = (id: ToolbarGroupId) => present.includes(id) && !inMenu.has(id)

  // `⋯` and the popovers its entries open in its place.
  const moreRef = useRef<HTMLButtonElement>(null)
  const [menuOpen, setMenuOpen] = useState(false)
  const [panel, setPanel] = useState<Panel | null>(null)
  // Chosen in the menu, opened once the menu has closed, so the menu does
  // not take the focus back from the popover.
  const pendingPanel = useRef<Panel | null>(null)
  const openPanel = (next: Panel) => {
    pendingPanel.current = next
  }

  function group(id: ToolbarGroupId, children: ReactNode, className?: string) {
    return (
      <div
        ref={fit.partRef(id)}
        data-toolbar-part={id}
        className={cn("flex shrink-0 items-center gap-x-0.5", className)}
      >
        {children}
      </div>
    )
  }

  function entry(id: ToolbarGroupId): ReactNode {
    switch (id) {
      case "live":
        return <LiveControl menu />
      case "view":
        return <ViewControl menu />
      case "filter":
        return <WaveFilterControl menu onDone={() => setMenuOpen(false)} />
      case "spectro":
        return <SpectroControl menu onOpen={() => openPanel("spectro")} />
      case "picks":
        return <PickTools menu />
      case "pickDisplay":
        return <PickDisplayControl menu />
      case "sort":
        return <SortControl menu />
      case "rowHeight":
        return <RowHeightControl menu />
      case "channels":
        return <ChannelsControl menu onOpen={() => openPanel("channels")} />
      case "legend":
        return null
    }
  }

  const entries = LINE_ORDER.filter((id) => inMenu.has(id) && id !== "legend")
  const legendInMenu = inMenu.has("legend")
  const empty = moved.length === 0
  // Everything fits again: the menu closes and stays closed.
  useEffect(() => {
    if (empty) {
      setMenuOpen(false)
    }
  }, [empty])

  return (
    <div
      role="toolbar"
      aria-label={t("wave.toolbar")}
      data-wave-toolbar
      className="flex h-(--toolbar-h) shrink-0 items-center border-b bg-panel pr-2 pl-2.5"
    >
      <div
        ref={fit.lineRef}
        data-toolbar-line
        className="flex h-full min-w-0 flex-1 items-center overflow-hidden"
      >
        <div
          ref={fit.partRef("time")}
          data-toolbar-part="time"
          data-squeezed={fit.primaryIcon ? "" : undefined}
          className={cn(
            "flex items-center gap-x-0.5",
            fit.primaryIcon && "min-w-0"
          )}
        >
          <TimeControls squeeze={fit.primaryIcon} />
        </div>
        {onLine("live")
          ? group(
              "live",
              <>
                <Separator />
                <LiveControl />
              </>
            )
          : null}
        {onLine("view")
          ? group(
              "view",
              <>
                <Separator />
                <ViewControl />
              </>
            )
          : null}
        {onLine("filter")
          ? group(
              "filter",
              <>
                <Separator />
                <WaveFilterControl />
              </>
            )
          : null}
        {onLine("spectro")
          ? group("spectro", <SpectroControl />, "pl-0.5")
          : null}
        {onLine("picks")
          ? group(
              "picks",
              <>
                <Separator />
                <PickTools />
              </>
            )
          : null}
        {hasAutopick ? (
          <div
            ref={fit.partRef("autopick")}
            data-toolbar-part="autopick"
            data-icon-only={fit.primaryIcon ? "" : undefined}
            className={cn(
              "flex shrink-0 items-center",
              fit.primaryIcon && "pl-0.5"
            )}
          >
            {/* Its icon alone sits by the time group: no separator, so the
                span label gives way as little as it can. */}
            {fit.primaryIcon ? null : <Separator />}
            <AutoPickButton iconOnly={fit.primaryIcon} />
          </div>
        ) : null}
        {locating && fit.status ? (
          <div
            ref={fit.partRef("status")}
            data-toolbar-part="status"
            className="flex shrink-0 items-center pl-1"
          >
            <AutoLocating />
          </div>
        ) : null}
        {onLine("pickDisplay")
          ? group(
              "pickDisplay",
              <>
                <Separator />
                <PickDisplayControl />
              </>
            )
          : null}
        {onLine("sort")
          ? group(
              "sort",
              <>
                <Separator />
                <SortControl />
              </>
            )
          : null}
        {onLine("rowHeight")
          ? group(
              "rowHeight",
              <>
                <Separator />
                <RowHeightControl />
              </>
            )
          : null}
        {onLine("channels")
          ? group(
              "channels",
              <>
                <Separator />
                <ChannelsControl />
              </>
            )
          : null}
        {onLine("legend") ? group("legend", <Legend />, "ml-auto pl-2") : null}
        <div
          ref={fit.partRef("more")}
          data-toolbar-part="more"
          className={cn(
            "flex shrink-0 items-center pl-0.5",
            onLine("legend") ? null : "ml-auto"
          )}
        >
          <Menu.Root
            open={menuOpen && !empty}
            onOpenChange={setMenuOpen}
            onOpenChangeComplete={(open) => {
              if (!open && pendingPanel.current !== null) {
                setPanel(pendingPanel.current)
                pendingPanel.current = null
              }
            }}
          >
            <Menu.Trigger
              ref={moreRef}
              data-ui="control"
              data-toolbar-more
              data-moved={moved.join(" ")}
              disabled={empty}
              aria-hidden={empty ? true : undefined}
              aria-label={t("wave.toolbar.more")}
              title={t("wave.toolbar.more")}
              className={cn(
                buttonVariants({ variant: "ghost", size: "icon" }),
                // Nothing waits in it: hidden, its room kept, so the line
                // does not move when a group starts to wait.
                empty && "invisible"
              )}
            >
              <EllipsisIcon />
            </Menu.Trigger>
            <Menu.Portal>
              <Menu.Positioner
                align="end"
                sideOffset={2}
                className={POSITIONER}
              >
                <Menu.Popup
                  aria-label={t("wave.toolbar.more")}
                  data-toolbar-menu
                  className={cn(POPUP, "min-w-52")}
                  finalFocus={() => pendingPanel.current === null}
                >
                  {entries.map((id, i) => (
                    <Fragment key={id}>
                      {i > 0 ? <Menu.Separator className={SEPARATOR} /> : null}
                      {entry(id)}
                    </Fragment>
                  ))}
                  {legendInMenu ? (
                    <>
                      {entries.length > 0 ? (
                        <Menu.Separator className={SEPARATOR} />
                      ) : null}
                      <Legend menu />
                    </>
                  ) : null}
                </Menu.Popup>
              </Menu.Positioner>
            </Menu.Portal>
          </Menu.Root>
        </div>
      </div>
      {panel === "channels" ? (
        <ChannelPresetMenu
          anchor={moreRef}
          align="end"
          testId="toolbar"
          onClose={() => setPanel(null)}
        />
      ) : null}
      {panel === "spectro" ? (
        <SpectroDbControl anchor={moreRef} onClose={() => setPanel(null)} />
      ) : null}
    </div>
  )
})

/**
 * ◀ ▶ − span + ⟲: always on the line. The span label truncates when even
 * the fixed parts do not fit; `squeeze` (自動挑選 down to its icon) lets it
 * give way below its usual 64 px.
 */
function TimeControls({ squeeze }: { squeeze: boolean }) {
  const { t } = useLocale()
  const actions = useActions()
  const store = useWorkspaceStore()
  const now = useEngineNow()
  const timeWindow = useWorkspace((state) => state.window)
  const canBack = useWorkspace((state) => state.history.length > 0)
  const live = timeWindow.kind === "live"
  const span = windowSpan(timeWindow)
  const preset = presetIndex(span)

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

  return (
    <>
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
            "shrink justify-between font-mono",
            squeeze ? "min-w-7" : "min-w-[64px]"
          )}
        >
          {/* The one part of the line that gives way when even the time
              controls and ⋯ do not fit (useToolbarFit reads its full width). */}
          <span data-toolbar-shrink className="min-w-0 truncate">
            {formatSpan(span, t)}
          </span>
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
    </>
  )
}
