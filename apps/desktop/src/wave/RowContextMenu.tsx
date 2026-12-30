import type { RefObject } from "react"
import { ContextMenu } from "@base-ui/react/context-menu"
import { ChevronRightIcon, InfoIcon, SlidersHorizontalIcon } from "lucide-react"

import type { EngineClient, RowKind, Station } from "@/engine/client.ts"
import type { Frame } from "@/engine/frame.ts"
import type { ChannelPrefsPrefs } from "@/state/sections.ts"
import type { BoundActions } from "@/state/workspace.ts"
import { cn } from "cn"
import { reportOperationFailure } from "@/state/operationError.tsx"
import type { PickCommands } from "./commands.ts"
import { rowLabel } from "./interact.ts"
import { CHECK, ITEM, LABEL, POPUP, POSITIONER, SEPARATOR } from "./menu.ts"
import { VIEW_KINDS } from "./rows.ts"
import { stationCoords, type Edges } from "./stageGeometry.ts"

/** The row a wave context menu opened on; `time` is where, in the plot. */
export type RowMenuTarget = {
  kind: "row"
  nslc: string
  time: number | null
  timeAxis: boolean
}

/**
 * The row context menu's items (inside the stage's `ContextMenu.Popup`):
 * channel details and settings, view kind, picks or the manual window, row
 * order, analysis, helicorder, map and remove. The two items that open
 * something after the menu closes call back into the stage.
 */
export function RowContextMenu({
  menu,
  t,
  frame,
  rowCount,
  menuIndex,
  menuKind,
  menuStation,
  manualMode,
  locked,
  channelSpectroDb,
  channelSpectroWindowS,
  edgesRef,
  actions,
  engine,
  picks,
  onChannelDetails,
  onChannelSettings,
}: {
  menu: RowMenuTarget
  t: (key: string) => string
  frame: Frame | null
  /** Rows in the workspace. */
  rowCount: number
  /** The row's index in the workspace; -1 when it is not there. */
  menuIndex: number
  menuKind: RowKind
  menuStation: Station | undefined
  manualMode: boolean
  locked: boolean
  channelSpectroDb: ChannelPrefsPrefs["channelSpectroDb"]
  channelSpectroWindowS: ChannelPrefsPrefs["channelSpectroWindowS"]
  edgesRef: RefObject<Edges>
  actions: BoundActions
  engine: EngineClient
  picks: PickCommands
  /**
   * Channel details: once the menu closes the stage opens them in the store's
   * one modal slot (`workspace.modal`).
   */
  onChannelDetails: () => void
  /** Channel settings: the stage opens the popover once the menu closes. */
  onChannelSettings: () => void
}) {
  return (
    <>
      <div className={cn(LABEL, "font-mono")}>{rowLabel(menu.nslc)}</div>
      <ContextMenu.Item
        data-menu="channel-details"
        className={ITEM}
        onClick={onChannelDetails}
      >
        <InfoIcon className="size-3 text-muted-foreground" />
        <span>{t("wave.channel_details_menu")}</span>
      </ContextMenu.Item>
      <ContextMenu.Item
        data-menu="channel-settings"
        className={ITEM}
        onClick={onChannelSettings}
      >
        <SlidersHorizontalIcon className="size-3 text-muted-foreground" />
        <span>{t("wave.channel_settings_menu")}</span>
        {channelSpectroDb[menu.nslc] !== undefined ||
        channelSpectroWindowS[menu.nslc] !== undefined ? (
          <span className="ml-auto rounded-[2px] border border-accent/40 bg-accent/15 px-1 py-px text-micro font-medium text-accent">
            {t("wave.channel_settings_customized")}
          </span>
        ) : null}
      </ContextMenu.Item>
      <ContextMenu.SubmenuRoot>
        <ContextMenu.SubmenuTrigger
          data-menu="view"
          className={cn(ITEM, "justify-between")}
        >
          {t("wave.view")}
          <ChevronRightIcon className="size-3 text-muted-foreground" />
        </ContextMenu.SubmenuTrigger>
        <ContextMenu.Portal>
          <ContextMenu.Positioner
            className={POSITIONER}
            alignOffset={-4}
            sideOffset={2}
          >
            <ContextMenu.Popup className={POPUP}>
              <ContextMenu.RadioGroup
                value={menuKind}
                onValueChange={(value: RowKind) =>
                  actions.setKind([menu.nslc], value)
                }
              >
                {VIEW_KINDS.map((item) => (
                  <ContextMenu.RadioItem
                    key={item.kind}
                    value={item.kind}
                    closeOnClick
                    data-kind={item.kind}
                    className={ITEM}
                  >
                    <span className={CHECK}>
                      <ContextMenu.RadioItemIndicator>
                        ✓
                      </ContextMenu.RadioItemIndicator>
                    </span>
                    {t(item.label)}
                    <span className="ml-auto pl-4 font-mono text-muted-foreground">
                      {item.letter}
                    </span>
                  </ContextMenu.RadioItem>
                ))}
              </ContextMenu.RadioGroup>
            </ContextMenu.Popup>
          </ContextMenu.Positioner>
        </ContextMenu.Portal>
      </ContextMenu.SubmenuRoot>
      {rowCount > 1 ? (
        <ContextMenu.Item
          data-menu="view-apply-all"
          className={ITEM}
          onClick={() => actions.setAllKind(menuKind)}
        >
          {t("wave.view_apply_all")}
        </ContextMenu.Item>
      ) : null}
      <ContextMenu.Separator className={SEPARATOR} />
      {manualMode ? (
        (["P", "S"] as const).map((phase) => (
          <ContextMenu.Item
            key={phase}
            data-menu={`place-${phase}`}
            className={ITEM}
            disabled={menu.time === null || !menu.timeAxis || locked}
            title={locked ? t("events.busy") : undefined}
            onClick={() => {
              if (menu.time !== null) {
                picks.place(menu.nslc, phase, menu.time)
              }
            }}
          >
            {t(phase === "P" ? "wave.place_p" : "wave.place_s")}
          </ContextMenu.Item>
        ))
      ) : (
        <ContextMenu.Item
          data-menu="open-manual-window"
          className={ITEM}
          onClick={() => {
            const t0 = edgesRef.current.left
            const span = Math.min(Math.max(edgesRef.current.span, 300), 7200)
            const t1 = t0 + span
            void engine
              .openManualWindow({
                tab: "history",
                t0: Number.isFinite(t0) ? t0 : undefined,
                t1: Number.isFinite(t1) ? t1 : undefined,
              })
              .catch((error: unknown) =>
                reportOperationFailure("open_window", error)
              )
          }}
        >
          {t("mode.analyze_window_manual")}
        </ContextMenu.Item>
      )}
      <ContextMenu.Separator className={SEPARATOR} />
      <ContextMenu.Item
        data-menu="up"
        className={ITEM}
        disabled={menuIndex <= 0}
        onClick={() => actions.moveRow(menu.nslc, -1)}
      >
        {t("wave.move_up")}
      </ContextMenu.Item>
      <ContextMenu.Item
        data-menu="down"
        className={ITEM}
        disabled={menuIndex < 0 || menuIndex >= rowCount - 1}
        onClick={() => actions.moveRow(menu.nslc, 1)}
      >
        {t("wave.move_down")}
      </ContextMenu.Item>
      <ContextMenu.Separator className={SEPARATOR} />
      <ContextMenu.Item
        data-menu="analysis"
        className={ITEM}
        onClick={() => {
          void engine
            .openAnalysisWindow(menu.nslc, frame?.t0, frame?.t1)
            .catch((error: unknown) =>
              reportOperationFailure("analysis", error)
            )
        }}
      >
        {t("wave.open_analysis")}
      </ContextMenu.Item>
      <ContextMenu.Item
        data-menu="helicorder"
        className={ITEM}
        onClick={() => {
          void engine
            .openHelicorderWindow(menu.nslc)
            .catch((error: unknown) =>
              reportOperationFailure("helicorder", error)
            )
        }}
      >
        {t("wave.show_helicorder")}
      </ContextMenu.Item>
      <ContextMenu.Item
        data-menu="map"
        className={ITEM}
        onClick={() => actions.showOnMap(stationCoords(menuStation))}
      >
        {t("wave.show_map")}
      </ContextMenu.Item>
      <ContextMenu.Separator className={SEPARATOR} />
      <ContextMenu.Item
        data-menu="remove"
        className={ITEM}
        onClick={() => actions.removeRows([menu.nslc])}
      >
        {t("wave.remove_row")}
      </ContextMenu.Item>
    </>
  )
}
