import { useEffect, useRef, useState, type ReactNode } from "react"
import { Dialog } from "@base-ui/react/dialog"
import { ChevronLeftIcon, ChevronRightIcon, SettingsIcon } from "lucide-react"

import { useTheme } from "@/components/theme-provider.tsx"
import { useTimeZone, type TimeZone } from "@/components/timezone-provider.tsx"
import { Button, buttonVariants } from "@/components/ui/button.tsx"
import { Input } from "@/components/ui/input.tsx"
import { fixed, localStamp, preferredMagnitude, signed } from "@/event/format.ts"
import type {
  CatalogItem,
  CatalogView,
  EventCommand,
  EventView,
  Nslc,
  Station,
} from "@/engine/client.ts"
import { sameNslc, type SessionState } from "@/engine/session.ts"
import {
  LOCALES,
  fill,
  translate,
  writeLocale,
  type Locale,
} from "@/i18n/index.ts"
import { formatClock } from "@/wave/interact.ts"
import { cn } from "cn"

export type StageView = "waves" | "helicorder" | "map"

type PanelTab = "stations" | "catalog" | "log"
type Mode = "monitor" | "analyze"

const ZONES: TimeZone[] = ["utc", "taipei"]
const VIEWS: StageView[] = ["waves", "helicorder", "map"]

export function Shell({
  session,
  clockAt,
  locale,
  onLocale,
  version,
  onConnect,
  onDisconnect,
  onQuit,
  onAddChannel,
  onRemoveChannel,
  channels,
  onEvent,
  mode,
  event,
  onMonitor,
  onAnalyze,
  onSetNtp,
  view,
  onView,
  children,
}: {
  session: SessionState
  clockAt: number
  locale: Locale
  onLocale: (locale: Locale) => void
  version: string
  onConnect: () => void
  onDisconnect: () => void
  onQuit: () => void
  onAddChannel: (nslc: Nslc) => void
  onRemoveChannel: (nslc: Nslc) => void
  channels: Nslc[]
  onEvent: (command: EventCommand) => void
  mode: Mode
  event: EventView | null
  onMonitor: () => void
  onAnalyze: () => void
  onSetNtp: (host: string) => Promise<void>
  view: StageView
  onView: (view: StageView) => void
  children: ReactNode
}) {
  const t = (key: string) => translate(locale, key)
  const { theme, setTheme } = useTheme()
  const { zone, setZone, offsetSeconds } = useTimeZone()
  const [tab, setTab] = useState<PanelTab>("stations")
  const [collapsed, setCollapsed] = useState(false)
  const [settingsOpen, setSettingsOpen] = useState(false)
  const [stationQuery, setStationQuery] = useState("")

  useEffect(() => {
    const onKey = (keyEvent: KeyboardEvent) => {
      if (keyEvent.key === "Escape") {
        setSettingsOpen(false)
      }
    }
    window.addEventListener("keydown", onKey)
    return () => window.removeEventListener("keydown", onKey)
  }, [])

  const packets = fill(t("status.packets"), {
    n: session.packetsPerS.toFixed(1),
  })
  const latency = fill(t("status.latency"), {
    t:
      session.medianLatencyS === null
        ? "—"
        : `${session.medianLatencyS.toFixed(1)} s`,
  })
  const stations = filterStations(session.stations, stationQuery)
  const linked = session.phase === "connected"
  const sourceUp =
    linked || session.phase === "connecting" || session.phase === "reconnecting"
  const tabs: { id: PanelTab; label: string }[] = [
    { id: "stations", label: t("panel.stations") },
    { id: "catalog", label: t("panel.catalog_short") },
    { id: "log", label: t("panel.log") },
  ]

  return (
    <div className="flex h-svh flex-col overflow-hidden bg-background text-[12px] text-foreground">
      <header className="flex h-9 shrink-0 items-center gap-3 border-b bg-panel px-2">
        <span data-ui="label" className="shrink-0 font-medium whitespace-nowrap">
          QuakeNeko
        </span>
        <div className="flex items-center">
          <Button
            data-ui="control"
            size="xs"
            variant={mode === "monitor" ? "secondary" : "ghost"}
            aria-pressed={mode === "monitor"}
            onClick={() => {
              if (mode === "analyze") {
                onMonitor()
              }
            }}
          >
            {t("layout.monitor")}
          </Button>
          <Button
            data-ui="control"
            size="xs"
            variant={mode === "analyze" ? "secondary" : "ghost"}
            aria-pressed={mode === "analyze"}
            title={t("waves.analyze_tip")}
            onClick={() => {
              if (mode === "monitor") {
                onAnalyze()
              }
            }}
          >
            {t("layout.analyze")}
          </Button>
        </div>
        <div className="flex items-center">
          {VIEWS.map((item) => (
            <Button
              key={item}
              data-ui="control"
              size="xs"
              variant={view === item ? "secondary" : "ghost"}
              aria-pressed={view === item}
              onClick={() => onView(item)}
            >
              {t(`panel.${item}`)}
            </Button>
          ))}
        </div>
        <div className="min-w-0 flex-1" />
        <span className="flex min-w-0 items-center gap-1.5">
          <span
            data-led="source"
            data-state={linked ? "live" : "off"}
            className={cn(
              "size-1.5 shrink-0 rounded-full",
              linked ? "bg-live" : "bg-dim"
            )}
          />
          <span
            data-ui="label"
            data-source
            className="max-w-40 truncate font-mono"
          >
            {session.source || "—"}
          </span>
        </span>
        <Button
          data-ui="control"
          size="icon"
          variant="ghost"
          aria-label={t("action.settings")}
          onClick={() => setSettingsOpen(true)}
        >
          <SettingsIcon />
        </Button>
      </header>
      <div className="flex min-h-0 flex-1">
        <aside
          data-panel-collapsed={collapsed ? "true" : "false"}
          className="flex shrink-0 flex-col overflow-hidden border-r bg-panel transition-[width] duration-[120ms]"
          style={{ width: collapsed ? 28 : 232 }}
        >
          <div className="flex h-[30px] shrink-0 items-center gap-0.5 border-b px-1">
            {collapsed
              ? null
              : tabs.map((item) => (
                  <Button
                    key={item.id}
                    data-ui="control"
                    data-tab={item.id}
                    size="xs"
                    variant={tab === item.id ? "secondary" : "ghost"}
                    aria-pressed={tab === item.id}
                    onClick={() => setTab(item.id)}
                  >
                    {item.label}
                  </Button>
                ))}
            <div className="min-w-0 flex-1" />
            <Button
              data-ui="control"
              data-panel-toggle
              size="icon"
              variant="ghost"
              aria-label={collapsed ? t("panel.expand") : t("panel.collapse")}
              onClick={() => setCollapsed((current) => !current)}
            >
              {collapsed ? <ChevronRightIcon /> : <ChevronLeftIcon />}
            </Button>
          </div>
          {collapsed ? null : (
            <div data-panel={tab} className="flex min-h-0 flex-1 flex-col">
              {tab === "stations" ? (
                <StationsPanel
                  locale={locale}
                  session={session}
                  stations={stations}
                  query={stationQuery}
                  onQuery={setStationQuery}
                  channels={channels}
                  sourceUp={sourceUp}
                  linked={linked}
                  onConnect={onConnect}
                  onDisconnect={onDisconnect}
                  onAddChannel={onAddChannel}
                  onRemoveChannel={onRemoveChannel}
                />
              ) : null}
              {tab === "catalog" ? (
                <CatalogPanel
                  locale={locale}
                  catalog={session.catalog}
                  channels={channels}
                  onEvent={onEvent}
                />
              ) : null}
              {tab === "log" ? (
                <LogPanel locale={locale} problems={session.problems} />
              ) : null}
            </div>
          )}
        </aside>
        <div className="flex min-h-0 min-w-0 flex-1 flex-col">{children}</div>
      </div>
      <footer className="flex h-[22px] shrink-0 items-center gap-3 overflow-hidden border-t bg-panel px-2 font-mono text-muted-foreground">
        <span data-ui="label" className="shrink-0 whitespace-nowrap">
          {packets}
        </span>
        <span data-ui="label" className="shrink-0 whitespace-nowrap">
          {latency}
        </span>
        {mode === "analyze" ? (
          <span
            data-ui="label"
            data-event-summary
            title={eventSummary(event, t)}
            className="min-w-0 flex-1 truncate whitespace-nowrap"
          >
            {eventSummary(event, t)}
          </span>
        ) : (
          <span className="flex-1" />
        )}
        <span className="flex shrink-0 items-center gap-3">
          <Clocks
            now={session.now}
            at={clockAt}
            offset={offsetSeconds}
            locale={locale}
            synced={session.ntp.synced}
            showLocal={zone !== "utc"}
          />
        </span>
      </footer>
      {settingsOpen ? (
        <ModalShell
          title={t("action.settings")}
          closeLabel={t("action.close")}
          onClose={() => setSettingsOpen(false)}
        >
          <p className="text-[11px] font-medium text-muted-foreground">
            {t("settings.theme")}
          </p>
          <div className="mt-1 flex gap-1">
            {(["dark", "light", "system"] as const).map((item) => (
              <Button
                key={item}
                data-ui="control"
                size="xs"
                variant={theme === item ? "secondary" : "ghost"}
                aria-pressed={theme === item}
                onClick={() => setTheme(item)}
              >
                {t(`settings.theme_${item}`)}
              </Button>
            ))}
          </div>
          <p className="mt-3 text-[11px] font-medium text-muted-foreground">
            {t("settings.language")}
          </p>
          <div className="mt-1 flex flex-wrap gap-1">
            {LOCALES.map((item) => (
              <Button
                key={item}
                data-ui="control"
                size="xs"
                variant={locale === item ? "secondary" : "ghost"}
                aria-pressed={locale === item}
                onClick={() => {
                  writeLocale(item)
                  onLocale(item)
                }}
              >
                {t(`lang.${item}`)}
              </Button>
            ))}
          </div>
          <p
            data-ui="label"
            className="mt-3 text-[11px] font-medium text-muted-foreground"
          >
            {t("settings.timezone")}
          </p>
          <div
            role="group"
            aria-label={t("settings.timezone")}
            data-timezone={zone}
            className="mt-1 flex flex-wrap gap-1"
          >
            {ZONES.map((item) => (
              <Button
                key={item}
                data-ui="control"
                size="xs"
                variant={zone === item ? "secondary" : "ghost"}
                aria-pressed={zone === item}
                onClick={() => setZone(item)}
              >
                {t(
                  item === "utc"
                    ? "settings.timezone_utc"
                    : "settings.timezone_taipei"
                )}
              </Button>
            ))}
          </div>
          <NtpServer
            server={session.ntp.server}
            synced={session.ntp.synced}
            offsetS={session.ntp.offset_s}
            locale={locale}
            onSet={onSetNtp}
          />
          <div className="mt-3 border-t pt-3">
            <p className="text-[11px] font-medium text-muted-foreground">
              {t("about.title")}
            </p>
            <p className="mt-1 font-mono">
              {t("about.version")} {version || "—"}
            </p>
            <Button
              data-ui="control"
              size="xs"
              variant="ghost"
              className="mt-2"
              onClick={onQuit}
            >
              {t("action.quit")}
            </Button>
          </div>
        </ModalShell>
      ) : null}
    </div>
  )
}

function sourceName(session: SessionState): string {
  return session.source || "—"
}

function StationsPanel({
  locale,
  session,
  stations,
  query,
  onQuery,
  channels,
  sourceUp,
  linked,
  onConnect,
  onDisconnect,
  onAddChannel,
  onRemoveChannel,
}: {
  locale: Locale
  session: SessionState
  stations: Station[]
  query: string
  onQuery: (value: string) => void
  channels: Nslc[]
  sourceUp: boolean
  linked: boolean
  onConnect: () => void
  onDisconnect: () => void
  onAddChannel: (nslc: Nslc) => void
  onRemoveChannel: (nslc: Nslc) => void
}) {
  const t = (key: string) => translate(locale, key)
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex h-6 shrink-0 items-center gap-1.5 px-2">
        <span
          className={cn(
            "size-1.5 shrink-0 rounded-full",
            linked ? "bg-live" : "bg-dim"
          )}
        />
        <span
          data-ui="label"
          className="min-w-0 flex-1 truncate font-mono"
          title={session.detail || undefined}
        >
          {sourceName(session)}
        </span>
        <Button
          data-ui="control"
          size="xs"
          variant={sourceUp ? "ghost" : "default"}
          onClick={sourceUp ? onDisconnect : onConnect}
        >
          {sourceUp ? t("action.disconnect") : t("action.connect")}
        </Button>
      </div>
      <div className="px-2 pb-1">
        <Input
          data-ui="control"
          value={query}
          placeholder={t("sources.search_hint")}
          onChange={(change) => onQuery(change.target.value)}
        />
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto">
        {stations.length === 0 ? (
          <p className="flex h-full items-center justify-center px-3 text-center text-muted-foreground">
            {query ? t("sources.no_match") : t("sources.no_stations")}
          </p>
        ) : (
          stations.map((station) => {
            const id = `${station.id.net}.${station.id.sta}`
            return (
              <div
                key={id}
                data-station={id}
                className="flex h-6 min-w-0 items-center gap-1 border-b px-2"
              >
                <span className="shrink-0 font-mono whitespace-nowrap">
                  {id}
                </span>
                {station.name ? (
                  <span
                    data-ui="label"
                    className="min-w-0 flex-1 truncate text-muted-foreground"
                  >
                    {station.name}
                  </span>
                ) : (
                  <span className="min-w-0 flex-1" />
                )}
                <span className="flex shrink-0 items-center gap-0.5">
                  {station.channels.map((channel) => {
                    const nslc = {
                      net: station.id.net,
                      sta: station.id.sta,
                      loc: channel.loc,
                      cha: channel.cha,
                    }
                    const shown = channels.some((row) => sameNslc(row, nslc))
                    const key = `${id}.${channel.loc}.${channel.cha}`
                    const full = channel.loc
                      ? `${channel.loc} ${channel.cha}`
                      : channel.cha
                    return (
                      <button
                        key={key}
                        type="button"
                        data-ui="control"
                        data-channel={key}
                        title={full}
                        aria-pressed={shown}
                        aria-label={
                          shown
                            ? t("sources.remove_channel")
                            : t("sources.add_channel")
                        }
                        className={cn(
                          "inline-flex h-4 min-w-4 items-center justify-center rounded-[2px] px-0.5 font-mono text-[11px] leading-none",
                          shown
                            ? "bg-accent text-accent-foreground"
                            : "border border-border text-muted-foreground hover:bg-raised"
                        )}
                        onClick={() =>
                          shown ? onRemoveChannel(nslc) : onAddChannel(nslc)
                        }
                      >
                        {channel.cha.slice(-1) || "?"}
                      </button>
                    )
                  })}
                </span>
              </div>
            )
          })
        )}
      </div>
    </div>
  )
}

function CatalogPanel({
  locale,
  catalog,
  channels,
  onEvent,
}: {
  locale: Locale
  catalog: CatalogView | null
  channels: Nslc[]
  onEvent: (command: EventCommand) => void
}) {
  const t = (key: string) => translate(locale, key)
  const { offsetSeconds } = useTimeZone()
  const loadingEmpty = catalog?.state === "loading" && catalog.items.length === 0
  const status = loadingEmpty
    ? t("catalog.loading")
    : catalog?.message
      ? fill(t(catalog.message.key), catalog.message.args)
      : fill(t("catalog.updated_at"), {
          time: localStamp(catalog?.fetched_at ?? null, offsetSeconds),
        })
  const noChannels = channels.length === 0
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex h-[22px] shrink-0 items-center gap-1 border-b px-2">
        <p
          data-ui="label"
          className="min-w-0 flex-1 truncate text-[11px] text-muted-foreground"
        >
          {t("catalog.source")}
        </p>
        <Button
          data-ui="control"
          size="xs"
          variant="ghost"
          className="shrink-0"
          disabled={catalog?.state === "loading"}
          onClick={() => onEvent({ type: "refresh_catalog" })}
        >
          {t("catalog.refresh")}
        </Button>
      </div>
      <p
        data-ui="label"
        data-catalog-status
        className={
          catalog?.message
            ? "px-2 py-1 text-[11px] break-words text-destructive"
            : "px-2 py-1 text-[11px] break-words text-muted-foreground"
        }
      >
        {status}
      </p>
      <div className="min-h-0 flex-1 overflow-y-auto">
        {catalog?.state === "ready" && catalog.items.length === 0 ? (
          <p className="flex h-full items-center justify-center px-3 text-center text-muted-foreground">
            {t("catalog.none")}
          </p>
        ) : (
          catalog?.items.map((item) => (
            <CatalogRow
              key={item.id}
              item={item}
              locale={locale}
              disabled={noChannels}
              onOpen={() => {
                onEvent({
                  type: "analyze_catalog_event",
                  id: item.id,
                  channels,
                })
              }}
            />
          ))
        )}
      </div>
    </div>
  )
}

function CatalogRow({
  item,
  locale,
  disabled,
  onOpen,
}: {
  item: CatalogItem
  locale: Locale
  disabled: boolean
  onOpen: () => void
}) {
  const t = (key: string) => translate(locale, key)
  const { offsetSeconds } = useTimeZone()
  const magnitude =
    item.magnitude === null || !Number.isFinite(item.magnitude)
      ? "\u2014"
      : `M${item.magnitude.toFixed(1)}`
  const depth =
    item.depth_km === null || !Number.isFinite(item.depth_km)
      ? null
      : fill(t("catalog.depth"), { km: fixed(item.depth_km, 1) })
  return (
    <span
      title={disabled ? t("catalog.need_channels") : item.place}
      className="block min-w-0"
    >
      <button
        type="button"
        data-ui="control"
        data-catalog={item.id}
        disabled={disabled}
        className="flex w-full min-w-0 flex-col gap-0.5 border-b px-2 py-1 text-left hover:bg-raised disabled:opacity-50"
        onClick={onOpen}
      >
        <span className="flex min-w-0 items-center gap-1.5">
          <span className="inline-flex h-4 w-10 shrink-0 items-center justify-center rounded-[2px] bg-raised font-mono">
            {magnitude}
          </span>
          <span className="shrink-0 font-mono whitespace-nowrap text-muted-foreground">
            {localStamp(item.time, offsetSeconds).slice(5)}
          </span>
          {depth ? (
            <span className="min-w-0 flex-1 truncate text-right font-mono text-muted-foreground">
              {depth}
            </span>
          ) : null}
        </span>
        <span className="block truncate">{item.place}</span>
      </button>
    </span>
  )
}

function LogPanel({
  locale,
  problems,
}: {
  locale: Locale
  problems: string[]
}) {
  const t = (key: string) => translate(locale, key)
  if (problems.length === 0) {
    return (
      <p className="flex flex-1 items-center justify-center px-3 text-center text-muted-foreground">
        {t("log.empty")}
      </p>
    )
  }
  const newest = [...problems].reverse()
  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      {newest.map((message, index) => (
        <p key={`${index}-${message}`} className="border-b px-2 py-1 break-words">
          {message}
        </p>
      ))}
    </div>
  )
}

function NtpServer({
  server,
  synced,
  offsetS,
  locale,
  onSet,
}: {
  server: string
  synced: boolean
  offsetS: number
  locale: Locale
  onSet: (host: string) => Promise<void>
}) {
  const t = (key: string) => translate(locale, key)
  const [host, setHost] = useState(server)
  const [invalid, setInvalid] = useState(false)
  const followed = useRef(server)
  useEffect(() => {
    setHost((current) => (current === followed.current ? server : current))
    followed.current = server
  }, [server])
  const trimmed = host.trim()
  const unchanged = trimmed === "" || trimmed === server
  const status = synced
    ? fill(t("settings.ntp_synced"), {
        ms: signed(Math.round(offsetS * 1000), 0),
      })
    : t("settings.ntp_unsynced")
  return (
    <div className="mt-3 flex min-w-0 flex-col gap-1">
      <p data-ui="label" className="text-[11px] font-medium text-muted-foreground">
        {t("settings.ntp")}
      </p>
      <div className="flex min-w-0 items-center gap-1">
        <Input
          data-ui="control"
          data-ntp-host
          aria-label={t("settings.ntp")}
          className="min-w-0 flex-1"
          value={host}
          onChange={(change) => {
            setInvalid(false)
            setHost(change.target.value)
          }}
        />
        <Button
          data-ui="control"
          size="xs"
          className="shrink-0"
          disabled={unchanged}
          onClick={() => {
            setInvalid(false)
            void onSet(host)
              .then(() => {
                const next = host.trim()
                followed.current = next
                setHost(next)
              })
              .catch(() => setInvalid(true))
          }}
        >
          {t("settings.ntp_set")}
        </Button>
      </div>
      {invalid ? (
        <p data-ui="label" data-ntp-error className="text-[11px] text-destructive">
          {t("settings.ntp_invalid")}
        </p>
      ) : null}
      <p
        data-ui="label"
        data-ntp-status
        className="text-[11px] text-muted-foreground"
      >
        {status}
      </p>
    </div>
  )
}

function eventSummary(
  event: EventView | null,
  t: (key: string) => string
): string {
  const parts = [
    fill(t("status.event_picks"), { picks: String(event?.picks.length ?? 0) }),
  ]
  const magnitude = preferredMagnitude(event?.magnitudes ?? [])
  if (magnitude) {
    parts.push(`M${magnitude.value.toFixed(1)}`)
  }
  const origin = event?.origin
  if (origin) {
    parts.push(
      fill(t("status.event_origin"), {
        lat: fixed(origin.lat, 2),
        lon: fixed(origin.lon, 2),
        depth: fixed(origin.depth_km, 1),
      })
    )
  }
  return parts.join(" · ")
}

function Clocks({
  now,
  at,
  offset,
  locale,
  synced,
  showLocal,
}: {
  now: number | null
  at: number
  offset: number
  locale: Locale
  synced: boolean
  showLocal: boolean
}) {
  const t = (key: string) => translate(locale, key)
  const [tick, setTick] = useState(0)
  useEffect(() => {
    if (now === null) {
      return undefined
    }
    let raf = 0
    const loop = () => {
      setTick((value) => value + 1)
      raf = requestAnimationFrame(loop)
    }
    raf = requestAnimationFrame(loop)
    return () => cancelAnimationFrame(raf)
  }, [now])
  const epoch =
    now === null ? null : now + (at === 0 ? 0 : (performance.now() - at) / 1000)
  void tick
  const local = epoch === null ? "—" : formatClock(epoch, offset)
  const utc = epoch === null ? "—" : formatClock(epoch, 0)
  return (
    <>
      {showLocal ? (
        <span data-ui="label" data-clock="local" className="whitespace-nowrap">
          {t("clock.local")} {local}
        </span>
      ) : null}
      <span data-ui="label" data-clock="utc" className="whitespace-nowrap">
        {t("clock.utc")} {utc}
      </span>
      <span
        data-led="ntp"
        data-state={synced ? "live" : "off"}
        aria-label={t("clock.ntp")}
        className={cn(
          "size-1.5 rounded-full",
          synced ? "bg-live" : "bg-dim"
        )}
      />
    </>
  )
}

function ModalShell({
  title,
  closeLabel,
  onClose,
  children,
}: {
  title: string
  closeLabel: string
  onClose: () => void
  children: ReactNode
}) {
  return (
    <Dialog.Root
      open
      onOpenChange={(open) => {
        if (!open) {
          onClose()
        }
      }}
    >
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-40 bg-black/40" />
        <Dialog.Popup
          data-overlay="modal"
          data-modal="settings"
          className="fixed top-1/2 left-1/2 z-50 max-h-[calc(100vh-2rem)] w-96 max-w-[calc(100vw-2rem)] -translate-x-1/2 -translate-y-1/2 overflow-y-auto rounded-[3px] border bg-panel p-3 text-foreground shadow-[0_8px_24px_rgb(0_0_0/0.35)]"
        >
          <div className="mb-3 flex items-center justify-between gap-2">
            <Dialog.Title className="text-[12px] font-medium">{title}</Dialog.Title>
            <Dialog.Close
              data-ui="control"
              aria-label={closeLabel}
              className={buttonVariants({ variant: "ghost", size: "xs" })}
            >
              {closeLabel}
            </Dialog.Close>
          </div>
          {children}
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  )
}

function filterStations(stations: Station[], query: string): Station[] {
  const needle = query.trim().toLowerCase()
  if (!needle) {
    return stations
  }
  return stations.filter((station) => {
    const id = `${station.id.net}.${station.id.sta}`.toLowerCase()
    if (id.includes(needle) || station.name.toLowerCase().includes(needle)) {
      return true
    }
    return station.channels.some((channel) =>
      `${channel.loc} ${channel.cha}`.toLowerCase().includes(needle)
    )
  })
}
