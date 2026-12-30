import { ContextMenu } from "@base-ui/react/context-menu"

import type { Station } from "@/engine/client.ts"
import { fill } from "@/i18n/index.ts"
import {
  useActions,
  useAppMode,
  useEngine,
  useLocale,
  useSessionSelector,
  useWorkspace,
} from "@/state/provider.tsx"
import {
  channelsOf,
  instrumentsOf,
  stationId,
  threeComponentsOf,
  verticalsOf,
  type Instrument,
} from "./channels.ts"
import { reportOperationFailure } from "@/state/operationError.tsx"
import { MENU_ITEM, MENU_LABEL, MENU_SEPARATOR } from "./menu.ts"

export interface StationMenuTarget {
  station: Station
  instrument?: Instrument
  channel?: string
}

function preferredNslcOf(inst: Instrument): string | undefined {
  return (
    inst.components.find((c) => c.code === "Z")?.nslc ?? inst.components[0]?.nslc
  )
}

/**
 * Context menu for a station, an instrument group (e.g. `00 EH` vs `00 EN`),
 * or an individual component chip. The Channels tree and Map share it.
 */
export function StationMenuItems({
  station,
  instrument,
  channel,
}: StationMenuTarget) {
  const { t } = useLocale()
  const actions = useActions()
  const engine = useEngine()
  const rows = useWorkspace((state) => state.rows)
  // A manual window's engine holds a loaded dataset: removing a station
  // edits that dataset, never the live subscriptions (docs/STATE.md,
  // "Subscriptions").
  const manual = useAppMode() === "manual"
  const hasSources = useSessionSelector((state) => state.sources.length > 0)
  const isLive = !manual && hasSources
  const allInstruments = instrumentsOf(station)

  // Scope add/remove-row actions to the right-clicked instrument when present.
  const instNslcs = instrument
    ? instrument.components.map((c) => c.nslc)
    : null
  const instVertical = instrument
    ? instrument.components.filter((c) => c.code === "Z").map((c) => c.nslc)
    : null

  const verticals = instVertical ?? verticalsOf(station)
  const three = instNslcs ?? threeComponentsOf(station)
  const scopedAll = instNslcs ?? channelsOf(station)
  const stationAll = channelsOf(station)
  const shown = rows
    .filter((row) => scopedAll.includes(row.nslc))
    .map((row) => row.nslc)
  const stationShown = rows
    .filter((row) => stationAll.includes(row.nslc))
    .map((row) => row.nslc)
  const located =
    typeof station.lat === "number" && typeof station.lon === "number"

  const targetAnalysisNslc =
    channel ??
    (instrument ? preferredNslcOf(instrument) : undefined) ??
    verticals[0] ??
    stationAll[0]

  const multiInstrumentAtStation = !instrument && allInstruments.length > 1

  // The window's own engine: the live one unpins the channels in the
  // settings (docs/STATE.md, "Subscriptions"), a manual one drops them from its
  // dataset.
  const removeFromWorkspace = (nslcs: string[], shownToDrop: string[]) => {
    void engine
      .unsubscribeChannels(nslcs)
      .then(() => {
        if (shownToDrop.length > 0) {
          actions.removeRows(shownToDrop)
        }
      })
      .catch(() => undefined)
  }

  return (
    <>
      <div className={MENU_LABEL}>
        <span className="font-mono">
          {channel ??
            (instrument
              ? `${stationId(station)} · ${instrument.label}`
              : stationId(station))}
        </span>
        {!channel && !instrument && station.name ? ` ${station.name}` : ""}
      </div>
      <ContextMenu.Item
        data-menu="add-vertical"
        className={MENU_ITEM}
        disabled={verticals.length === 0}
        onClick={() => actions.addRows(verticals)}
      >
        {t("station.add_vertical")}
      </ContextMenu.Item>
      <ContextMenu.Item
        data-menu="add-three"
        className={MENU_ITEM}
        disabled={three.length === 0}
        onClick={() => actions.addRows(three)}
      >
        {t("station.add_three")}
      </ContextMenu.Item>
      <ContextMenu.Item
        data-menu="remove-all"
        className={MENU_ITEM}
        disabled={shown.length === 0}
        onClick={() => actions.removeRows(shown)}
      >
        {t("station.remove_all")}
      </ContextMenu.Item>
      <ContextMenu.Separator className={MENU_SEPARATOR} />
      {multiInstrumentAtStation ? (
        allInstruments.map((inst) => {
          const nslc = preferredNslcOf(inst)
          return (
            <ContextMenu.Item
              key={`${inst.loc}.${inst.band}`}
              data-menu={`analysis-${inst.loc}-${inst.band}`}
              className={MENU_ITEM}
              disabled={!nslc}
              onClick={() => {
                if (nslc) {
                  void engine
                    .openAnalysisWindow(nslc)
                    .catch((error: unknown) =>
                      reportOperationFailure("analysis", error)
                    )
                }
              }}
            >
              {fill(t("station.open_analysis_band"), { band: inst.label })}
            </ContextMenu.Item>
          )
        })
      ) : (
        <ContextMenu.Item
          data-menu="analysis"
          className={MENU_ITEM}
          disabled={!targetAnalysisNslc}
          onClick={() => {
            if (targetAnalysisNslc) {
              void engine
                .openAnalysisWindow(targetAnalysisNslc)
                .catch((error: unknown) =>
                  reportOperationFailure("analysis", error)
                )
            }
          }}
        >
          {instrument
            ? fill(t("station.open_analysis_band"), { band: instrument.label })
            : t("wave.open_analysis")}
        </ContextMenu.Item>
      )}
      <ContextMenu.Item
        data-menu="helicorder"
        className={MENU_ITEM}
        disabled={!targetAnalysisNslc}
        onClick={() => {
          if (targetAnalysisNslc) {
            void engine
              .openHelicorderWindow(targetAnalysisNslc)
              .catch((error: unknown) =>
                reportOperationFailure("helicorder", error)
              )
          }
        }}
      >
        {t("station.show_helicorder")}
      </ContextMenu.Item>
      <ContextMenu.Item
        data-menu="map"
        className={MENU_ITEM}
        onClick={() =>
          actions.showOnMap(
            located ? { lat: station.lat ?? 0, lon: station.lon ?? 0 } : null
          )
        }
      >
        {t("station.show_map")}
      </ContextMenu.Item>
      {stationAll.length > 0 ? (
        <>
          <ContextMenu.Separator className={MENU_SEPARATOR} />
          {instrument && instNslcs && allInstruments.length > 1 ? (
            <ContextMenu.Item
              data-menu="remove-instrument"
              className={MENU_ITEM}
              onClick={() => removeFromWorkspace(instNslcs, shown)}
            >
              {fill(
                isLive
                  ? t("station.unsubscribe_band")
                  : t("station.remove_imported_band"),
                { band: instrument.label }
              )}
            </ContextMenu.Item>
          ) : null}
          <ContextMenu.Item
            data-menu="unsubscribe"
            className={MENU_ITEM}
            onClick={() => removeFromWorkspace(stationAll, stationShown)}
          >
            {isLive ? t("station.unsubscribe") : t("station.remove_imported")}
          </ContextMenu.Item>
        </>
      ) : null}
    </>
  )
}
