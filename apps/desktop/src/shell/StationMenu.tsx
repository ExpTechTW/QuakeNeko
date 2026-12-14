import { ContextMenu } from "@base-ui/react/context-menu"

import type { Station } from "@/engine/client.ts"
import {
  useActions,
  useEngine,
  useLocale,
  useSessionSelector,
  useWorkspace,
} from "@/state/provider.tsx"
import {
  channelsOf,
  stationId,
  threeComponentsOf,
  verticalsOf,
} from "./channels.ts"
import { MENU_ITEM, MENU_LABEL, MENU_SEPARATOR } from "./menu.ts"

/**
 * The station menu (DESIGN.md: 加入垂直分量, 加入三分量, 全部移除, 在連續記錄圖顯示,
 * 在地圖上顯示). The Channels tree uses it; the map reuses it.
 */
export function StationMenuItems({ station }: { station: Station }) {
  const { t } = useLocale()
  const actions = useActions()
  const engine = useEngine()
  const rows = useWorkspace((state) => state.rows)
  const isLive = useSessionSelector((state) => state.sources.length > 0)
  const verticals = verticalsOf(station)
  const three = threeComponentsOf(station)
  const all = channelsOf(station)
  const shown = rows
    .filter((row) => all.includes(row.nslc))
    .map((row) => row.nslc)
  const located =
    typeof station.lat === "number" && typeof station.lon === "number"
  return (
    <>
      <div className={MENU_LABEL}>
        <span className="font-mono">{stationId(station)}</span>
        {station.name ? ` ${station.name}` : ""}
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
      <ContextMenu.Item
        data-menu="helicorder"
        className={MENU_ITEM}
        disabled={all.length === 0}
        onClick={() => {
          const nslc = verticals[0] ?? all[0]
          if (nslc) {
            void engine.openHelicorderWindow(nslc).catch(() => undefined)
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
      {isLive && all.length > 0 ? (
        <>
          <ContextMenu.Separator className={MENU_SEPARATOR} />
          <ContextMenu.Item
            data-menu="unsubscribe"
            className={MENU_ITEM}
            onClick={() => {
              void engine
                .unsubscribeChannels(all)
                .then(() => {
                  if (shown.length > 0) {
                    actions.removeRows(shown)
                  }
                })
                .catch(() => undefined)
            }}
          >
            {t("station.unsubscribe")}
          </ContextMenu.Item>
        </>
      ) : null}
    </>
  )
}
