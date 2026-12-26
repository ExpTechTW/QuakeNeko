import { Menu } from "@base-ui/react/menu"
import { ChevronDownIcon } from "lucide-react"

import { reportToEngine } from "@/engine/report.ts"
import { protocolLabel, type SourceStatusView } from "@/engine/sources.ts"
import { fill } from "@/i18n/index.ts"
import { configActions, useSourceRows } from "@/state/config.ts"
import { useActions, useEngine, useLocale } from "@/state/provider.tsx"
import { cn } from "cn"
import { MENU_ITEM, MENU_POPUP, MENU_POSITIONER } from "./menu.ts"

/**
 * LED, source name(s) and link state; the menu controls each enabled source
 * individually and opens source settings. It reads the engine's configured
 * sources and their statuses, and sends source commands (docs/STATE.md,
 * "Connecting sources").
 */
export function SourceControl() {
  const { t } = useLocale()
  const actions = useActions()
  const engine = useEngine()
  const { rows, status } = useSourceRows()
  const phase = status?.phase ?? "starting"
  const source = status?.source ?? ""
  const detail = status?.detail ?? ""
  const up =
    phase === "connected" || phase === "connecting" || phase === "reconnecting"
  const failed = phase === "error"
  const state =
    phase === "error"
      ? fill(t("source.error"), { detail: detail || "—" })
      : t(`source.${phase}`) === `source.${phase}`
        ? phase
        : t(`source.${phase}`)

  // The enabled configured sources, then sources the engine still runs
  // that are not (or no longer) enabled in the settings.
  const menuRows = rows.flatMap((row) => {
    const live = row.status ?? undefined
    const cfg = row.config?.enabled ? row.config : null
    if (!cfg && !isRowActive(live)) {
      return []
    }
    const protocol =
      cfg &&
      cfg.protocol === "seedlink" &&
      !cfg.use_seedlink &&
      cfg.use_fdsn &&
      cfg.fdsn.trim() !== ""
        ? ("fdsn" as const)
        : (cfg?.protocol ?? live?.protocol ?? "seedlink")
    return [
      {
        id: row.id,
        name: cfg?.name ?? live?.name ?? row.id,
        protocol,
        cfg,
        live,
      },
    ]
  })

  function isRowActive(live?: SourceStatusView): boolean {
    return live !== undefined && live.phase !== "disconnected"
  }

  function command(name: string, run: Promise<unknown>) {
    void run.catch((error: unknown) =>
      reportToEngine("error", `${name}: ${String(error)}`)
    )
  }

  function toggleOneSource(id: string, connect: boolean) {
    const config = configActions(engine)
    if (connect) {
      command("source_connect", config.connectSource(id))
    } else {
      command("source_disconnect", config.disconnectSource(id))
    }
  }

  const hasActive = menuRows.some((row) => isRowActive(row.live))
  const hasDisconnected = menuRows.some(
    (row) => row.cfg !== null && !isRowActive(row.live)
  )

  return (
    <Menu.Root>
      <Menu.Trigger
        data-ui="control"
        data-source-control
        data-phase={phase}
        className="flex h-[22px] min-w-0 items-center gap-1.5 rounded-[3px] px-1.5 hover:bg-raised"
      >
        <span
          data-led="source"
          data-state={phase === "connected" ? "live" : failed ? "error" : "off"}
          className={cn(
            "size-1.5 shrink-0 rounded-full",
            phase === "connected"
              ? "bg-live"
              : failed
                ? "bg-danger"
                : up
                  ? "animate-pulse bg-accent"
                  : "bg-dim"
          )}
        />
        <span data-source className="max-w-36 truncate font-mono">
          {source || "—"}
        </span>
        <span
          data-source-state
          className={cn(
            "max-w-72 truncate",
            failed ? "text-danger" : "text-muted-foreground"
          )}
        >
          {state}
        </span>
        <ChevronDownIcon className="size-3 shrink-0 text-muted-foreground" />
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner
          className={MENU_POSITIONER}
          align="start"
          sideOffset={4}
        >
          <Menu.Popup
            className={cn(MENU_POPUP, "max-w-[24rem] min-w-72 overflow-hidden")}
          >
            {menuRows.length > 0 ? (
              <div className="flex flex-col gap-1.5 px-2 py-1">
                {menuRows.map((row) => {
                  const active = isRowActive(row.live)
                  const rowPhase = row.live?.phase ?? "disconnected"
                  const subStations =
                    row.live?.streams && row.live.streams.length > 0
                      ? new Set(
                          row.live.streams.map((s) => {
                            const [net = "", sta = ""] = s.split(".")
                            return `${net}.${sta}`
                          })
                        ).size
                      : 0
                  const statusLabel =
                    active && row.live
                      ? row.live.channels > 0
                        ? subStations > 0
                          ? fill(t("sources.subscribed_summary"), {
                              stations: String(subStations),
                              channels: String(row.live.channels),
                            })
                          : fill(t("sources.channel_count"), {
                              n: String(row.live.channels),
                            })
                        : rowPhase === "connecting"
                          ? t("source.connecting")
                          : rowPhase === "reconnecting"
                            ? t("source.reconnecting")
                            : rowPhase === "connected"
                              ? t("source.connected")
                              : rowPhase === "error"
                                ? t("monitor.state_error")
                                : rowPhase
                      : t("source.disconnected")
                  const rowDetail =
                    active && row.live && row.live.channels === 0
                      ? row.live.detail.trim()
                      : ""
                  return (
                    <div
                      key={row.id}
                      data-topbar-source={row.id}
                      className="flex min-w-0 flex-col gap-0.5"
                    >
                      <div className="flex min-w-0 items-center gap-1.5 text-ui-sm">
                        <span
                          className={cn(
                            "size-1.5 shrink-0 rounded-full",
                            rowPhase === "connected"
                              ? "bg-live"
                              : rowPhase === "error"
                                ? "bg-danger"
                                : rowPhase === "disconnected"
                                  ? "bg-dim"
                                  : "bg-accent"
                          )}
                        />
                        <span
                          className={cn(
                            "min-w-0 truncate font-medium",
                            !active && "text-muted-foreground"
                          )}
                        >
                          {row.name}
                        </span>
                        <span className="shrink-0 rounded-[2px] border px-1 font-mono text-micro text-muted-foreground">
                          {protocolLabel(row.protocol)}
                        </span>
                        <span
                          className={cn(
                            "ml-auto shrink-0 font-mono text-micro",
                            rowPhase === "error"
                              ? "text-danger"
                              : "text-muted-foreground"
                          )}
                        >
                          {statusLabel}
                        </span>
                        {row.cfg || active ? (
                          <button
                            type="button"
                            tabIndex={0}
                            data-ui="control"
                            data-topbar-source-action={row.id}
                            onClick={() => toggleOneSource(row.id, !active)}
                            className={cn(
                              "shrink-0 cursor-pointer rounded-[2px] border px-1.5 py-0.5 text-micro leading-none transition-colors",
                              active
                                ? "border-border/80 text-muted-foreground hover:border-danger/60 hover:bg-danger/10 hover:text-danger"
                                : "border-live/50 bg-live/10 text-live hover:bg-live/20"
                            )}
                          >
                            {active
                              ? t("sources.disconnect_one")
                              : t("action.connect")}
                          </button>
                        ) : null}
                      </div>
                      {rowDetail ? (
                        <p
                          title={rowDetail}
                          className={cn(
                            "line-clamp-2 pl-3 font-mono text-micro leading-snug break-all",
                            rowPhase === "error"
                              ? "text-danger/90"
                              : "text-muted-foreground"
                          )}
                        >
                          {rowDetail}
                        </p>
                      ) : null}
                    </div>
                  )
                })}
              </div>
            ) : (
              <div className="px-2 py-1 text-ui-sm break-words text-muted-foreground">
                {detail || source || "—"}
              </div>
            )}
            <Menu.Separator className="my-1 h-px bg-border" />
            {hasDisconnected ? (
              <Menu.Item
                data-menu="connect"
                className={MENU_ITEM}
                onClick={() =>
                  command(
                    "sources_connect_all",
                    configActions(engine).connectAllSources()
                  )
                }
              >
                {menuRows.length > 1
                  ? t("sources.connect_all")
                  : t("action.connect")}
              </Menu.Item>
            ) : null}
            {hasActive ? (
              <Menu.Item
                data-menu="disconnect"
                className={MENU_ITEM}
                onClick={() =>
                  command(
                    "sources_disconnect_all",
                    configActions(engine).disconnectAllSources()
                  )
                }
              >
                {menuRows.length > 1
                  ? t("sources.disconnect_all")
                  : t("action.disconnect")}
              </Menu.Item>
            ) : null}
            {!hasActive && !hasDisconnected ? (
              <Menu.Item
                data-menu="connect"
                className={MENU_ITEM}
                onClick={() =>
                  actions.openModal({ kind: "settings", tab: "sources" })
                }
              >
                {t("action.connect")}
              </Menu.Item>
            ) : null}
            <Menu.Item
              data-menu="manage-sources"
              className={MENU_ITEM}
              onClick={() =>
                actions.openModal({ kind: "settings", tab: "sources" })
              }
            >
              {t("sources.manage")}
            </Menu.Item>
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  )
}
