import { useEffect, useRef, useState, type ReactNode } from "react"
import { Dialog } from "@base-ui/react/dialog"
import { Menu } from "@base-ui/react/menu"
import { Tooltip } from "@base-ui/react/tooltip"
import {
  DatabaseIcon,
  LibraryIcon,
  MenuIcon,
  RadioIcon,
  ScrollTextIcon,
  SettingsIcon,
} from "lucide-react"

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

type Drawer = "sources" | "catalog" | "log"
type Modal = "about" | "settings"
type Mode = "monitor" | "analyze"

const ZONES: TimeZone[] = ["utc", "taipei"]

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
  children: ReactNode
}) {
  const t = (key: string) => translate(locale, key)
  const { theme, setTheme } = useTheme()
  const { zone, setZone, offsetSeconds } = useTimeZone()
  const [drawer, setDrawer] = useState<Drawer | null>(null)
  const [modal, setModal] = useState<Modal | null>(null)
  const [stationQuery, setStationQuery] = useState("")
  const [collapsed, setCollapsed] = useState<Set<string>>(() => new Set())
  const seenMode = useRef(mode)

  function openDrawer(next: Drawer) {
    setModal(null)
    setDrawer((current) => (current === next ? null : next))
  }

  function openModal(next: Modal) {
    setDrawer(null)
    setModal(next)
  }

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setDrawer(null)
        setModal(null)
      }
    }
    window.addEventListener("keydown", onKey)
    return () => window.removeEventListener("keydown", onKey)
  }, [])

  useEffect(() => {
    if (mode === "analyze" && seenMode.current !== "analyze") {
      setDrawer(null)
    }
    seenMode.current = mode
  }, [mode])

  const phaseKey = `status.${session.phase}`
  const phaseText = translate(locale, phaseKey)
  const phase = phaseText === phaseKey ? session.phase : phaseText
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

  return (
    <Tooltip.Provider>
      <div className="flex h-svh flex-col overflow-hidden bg-background text-foreground">
        <header className="grid h-10 shrink-0 grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] items-center gap-2 border-b px-2">
          <div className="flex min-w-0 items-center gap-1">
            <Menu.Root key={modal ?? "menu"}>
              <Menu.Trigger
                data-ui="control"
                aria-label="QuakeNeko"
                className={buttonVariants({ variant: "ghost", size: "icon-sm" })}
              >
                <MenuIcon />
              </Menu.Trigger>
              <Menu.Portal>
                <Menu.Positioner>
                  <Menu.Popup className="z-50 min-w-36 rounded-lg border bg-popover p-1 text-popover-foreground shadow-md">
                    <Menu.Item
                      className="cursor-default rounded-md px-2 py-1.5 text-sm outline-none data-highlighted:bg-muted"
                      onClick={() => openModal("about")}
                    >
                      {t("action.about")}
                    </Menu.Item>
                    <Menu.Item
                      className="cursor-default rounded-md px-2 py-1.5 text-sm outline-none data-highlighted:bg-muted"
                      onClick={onQuit}
                    >
                      {t("action.quit")}
                    </Menu.Item>
                  </Menu.Popup>
                </Menu.Positioner>
              </Menu.Portal>
            </Menu.Root>
            <span data-ui="label" className="px-1 text-sm font-medium whitespace-nowrap">
              QuakeNeko
            </span>
            <div className="flex items-center rounded-lg border p-0.5">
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
          </div>
          <div />
          <div className="flex items-center justify-end gap-1">
            <Button
              data-ui="control"
              size="sm"
              variant="outline"
              onClick={() => openDrawer("sources")}
            >
              <RadioIcon />
              <span className="whitespace-nowrap">{phase}</span>
            </Button>
            <Button
              data-ui="control"
              size="icon-sm"
              variant="ghost"
              aria-label={t("action.settings")}
              onClick={() => openModal("settings")}
            >
              <SettingsIcon />
            </Button>
          </div>
        </header>
        <div className="flex min-h-0 flex-1">
          <nav className="flex w-12 shrink-0 flex-col items-center gap-1 border-r py-2">
            <RailButton
              label={t("action.show_sources")}
              pressed={drawer === "sources"}
              onClick={() => openDrawer("sources")}
              rail="sources"
            >
              <DatabaseIcon />
            </RailButton>
            <RailButton
              label={t("action.show_catalog")}
              pressed={drawer === "catalog"}
              onClick={() => openDrawer("catalog")}
              rail="catalog"
            >
              <LibraryIcon />
            </RailButton>
            <RailButton
              label={t("action.show_log")}
              pressed={drawer === "log"}
              onClick={() => openDrawer("log")}
              rail="log"
            >
              <ScrollTextIcon />
            </RailButton>
          </nav>
          <div className="relative flex min-w-0 flex-1 flex-col">
            {children}
            {drawer ? (
              <aside
                data-overlay="drawer"
                data-drawer={drawer}
                className="absolute top-0 bottom-0 left-0 z-20 flex w-80 flex-col border-r bg-background"
              >
                <div className="flex h-8 shrink-0 items-center justify-between gap-2 border-b pr-1 pl-3 text-sm font-medium">
                  <span className="truncate">{t(`panel.${drawer}`)}</span>
                  <Button
                    data-ui="control"
                    size="icon-xs"
                    variant="ghost"
                    aria-label={t("action.close")}
                    onClick={() => setDrawer(null)}
                  >
                    ✕
                  </Button>
                </div>
                {drawer === "sources" ? (
                  <div className="flex min-h-0 flex-1 flex-col gap-2 p-2">
                    <div className="flex gap-1">
                      <Button
                        data-ui="control"
                        size="sm"
                        onClick={
                          sourceUp(session.phase) ? onDisconnect : onConnect
                        }
                      >
                        {sourceUp(session.phase)
                          ? t("action.disconnect")
                          : t("action.connect")}
                      </Button>
                    </div>
                    <p className="text-xs text-muted-foreground">
                      {session.source || "—"}
                      {session.detail ? ` · ${session.detail}` : ""}
                    </p>
                    <Input
                      data-ui="control"
                      value={stationQuery}
                      placeholder={t("sources.search_hint")}
                      onChange={(event) => setStationQuery(event.target.value)}
                    />
                    <div className="min-h-0 flex-1 overflow-y-auto">
                      {stations.length === 0 ? (
                        <p className="px-1 text-sm text-muted-foreground">
                          {stationQuery
                            ? t("sources.no_match")
                            : t("sources.no_stations")}
                        </p>
                      ) : (
                        stations.map((station) => {
                          const id = `${station.id.net}.${station.id.sta}`
                          const open = !collapsed.has(id)
                          return (
                            <div key={id} className="border-b">
                              <button
                                type="button"
                                data-ui="control"
                                data-station={id}
                                aria-expanded={open}
                                className="flex h-8 w-full min-w-0 items-center gap-2 px-1 text-left text-sm"
                                onClick={() =>
                                  setCollapsed((current) => {
                                    const next = new Set(current)
                                    if (next.has(id)) {
                                      next.delete(id)
                                    } else {
                                      next.add(id)
                                    }
                                    return next
                                  })
                                }
                              >
                                <span className="shrink-0 whitespace-nowrap">
                                  {station.id.net}.{station.id.sta}
                                </span>
                                {station.name ? (
                                  <span
                                    data-ui="label"
                                    className="min-w-0 flex-1 truncate text-muted-foreground"
                                  >
                                    {station.name}
                                  </span>
                                ) : null}
                              </button>
                              {open
                                ? station.channels.map((channel) => {
                                    const nslc = {
                                      net: station.id.net,
                                      sta: station.id.sta,
                                      loc: channel.loc,
                                      cha: channel.cha,
                                    }
                                    const shown = channels.some((row) =>
                                      sameNslc(row, nslc)
                                    )
                                    const key = `${id}.${channel.loc}.${channel.cha}`
                                    return (
                                      <div
                                        key={key}
                                        data-channel={key}
                                        className="flex h-7 min-w-0 items-center gap-2 pr-1 pl-4"
                                      >
                                        <span
                                          data-ui="label"
                                          className="min-w-0 flex-1 truncate text-xs"
                                        >
                                          {channel.loc
                                            ? `${channel.loc} ${channel.cha}`
                                            : channel.cha}
                                        </span>
                                        <Button
                                          data-ui="control"
                                          size="icon-xs"
                                          variant="outline"
                                          aria-label={
                                            shown
                                              ? t("sources.remove_channel")
                                              : t("sources.add_channel")
                                          }
                                          onClick={() =>
                                            shown
                                              ? onRemoveChannel(nslc)
                                              : onAddChannel(nslc)
                                          }
                                        >
                                          {shown ? "✓" : "+"}
                                        </Button>
                                      </div>
                                    )
                                  })
                                : null}
                            </div>
                          )
                        })
                      )}
                    </div>
                  </div>
                ) : null}
                {drawer === "catalog" ? (
                  <CatalogDrawer
                    locale={locale}
                    catalog={session.catalog}
                    channels={channels}
                    onEvent={onEvent}
                  />
                ) : null}
                {drawer === "log" ? (
                  <div className="min-h-0 flex-1 overflow-y-auto p-2 text-xs">
                    {session.problems.length === 0 ? (
                      <p className="text-muted-foreground">{t("log.empty")}</p>
                    ) : (
                      session.problems.map((message, index) => (
                        <p key={`${index}-${message}`} className="py-0.5">
                          {message}
                        </p>
                      ))
                    )}
                  </div>
                ) : null}
              </aside>
            ) : null}
          </div>
        </div>
        <footer className="flex h-7 shrink-0 items-center gap-4 overflow-hidden border-t px-3 text-xs text-muted-foreground">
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
          <span className="flex shrink-0 items-center gap-4">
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
        {modal === "about" ? (
          <ModalShell
            name="about"
            title={t("about.title")}
            closeLabel={t("action.close")}
            onClose={() => setModal(null)}
          >
            <p className="text-sm text-muted-foreground">
              {t("about.version")} {version || "—"}
            </p>
          </ModalShell>
        ) : null}
        {modal === "settings" ? (
          <ModalShell
            name="settings"
            title={t("action.settings")}
            closeLabel={t("action.close")}
            onClose={() => setModal(null)}
          >
            <p className="text-xs text-muted-foreground">{t("settings.theme")}</p>
            <div className="flex gap-1">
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
            <p className="mt-3 text-xs text-muted-foreground">{t("settings.language")}</p>
            <div className="flex flex-wrap gap-1">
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
            <p data-ui="label" className="mt-3 text-xs text-muted-foreground">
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
                  {t(item === "utc" ? "settings.timezone_utc" : "settings.timezone_taipei")}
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
          </ModalShell>
        ) : null}
      </div>
    </Tooltip.Provider>
  )
}

function sourceUp(phase: string): boolean {
  return (
    phase === "connected" || phase === "connecting" || phase === "reconnecting"
  )
}

function CatalogDrawer({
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
      <div className="flex items-start gap-2 border-b px-3 py-2">
        <p
          data-ui="label"
          className="min-w-0 flex-1 text-xs break-words text-muted-foreground"
        >
          {t("catalog.source")}
        </p>
        <Button
          data-ui="control"
          size="xs"
          variant="outline"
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
            ? "px-3 py-1.5 text-xs break-words text-destructive"
            : "px-3 py-1.5 text-xs break-words text-muted-foreground"
        }
      >
        {status}
      </p>
      <div className="min-h-0 flex-1 overflow-y-auto">
        {catalog?.state === "ready" && catalog.items.length === 0 ? (
          <p data-ui="label" className="px-3 py-2 text-sm text-muted-foreground">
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
      ? "\u2014"
      : fill(t("catalog.depth"), { km: fixed(item.depth_km, 1) })
  return (
    <span
      title={disabled ? t("catalog.need_channels") : undefined}
      className="block min-w-0"
    >
      <button
        type="button"
        data-ui="control"
        data-catalog={item.id}
        disabled={disabled}
        className="flex w-full min-w-0 flex-col gap-0.5 border-b px-3 py-2 text-left disabled:opacity-50"
        onClick={onOpen}
      >
        <span className="flex min-w-0 items-baseline gap-2 text-sm">
          <span className="tabular-nums">{magnitude}</span>
          <span className="whitespace-nowrap text-muted-foreground">
            {localStamp(item.time, offsetSeconds)}
          </span>
        </span>
        <span className="min-w-0 text-sm break-words">{item.place}</span>
        <span className="text-xs text-muted-foreground">{depth}</span>
      </button>
    </span>
  )
}

function RailButton({
  label,
  pressed,
  onClick,
  rail,
  children,
}: {
  label: string
  pressed: boolean
  onClick: () => void
  rail: string
  children: ReactNode
}) {
  return (
    <Button
      data-ui="control"
      data-rail={rail}
      size="icon-sm"
      variant={pressed ? "secondary" : "ghost"}
      aria-label={label}
      aria-pressed={pressed}
      onClick={onClick}
    >
      {children}
    </Button>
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
      <p data-ui="label" className="text-xs text-muted-foreground">
        {t("settings.ntp")}
      </p>
      <div className="flex min-w-0 items-center gap-2">
        <Input
          data-ui="control"
          data-ntp-host
          aria-label={t("settings.ntp")}
          className="h-7 min-w-0 flex-1"
          value={host}
          onChange={(event) => {
            setInvalid(false)
            setHost(event.target.value)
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
        <p data-ui="label" data-ntp-error className="text-xs text-destructive">
          {t("settings.ntp_invalid")}
        </p>
      ) : null}
      <p data-ui="label" data-ntp-status className="text-xs text-muted-foreground">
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
        data-ui="label"
        aria-label={t("clock.ntp")}
        className={cn(
          "size-2 rounded-full",
          synced ? "bg-primary" : "bg-muted-foreground"
        )}
      />
    </>
  )
}

function ModalShell({
  name,
  title,
  closeLabel,
  onClose,
  children,
}: {
  name: string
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
          data-modal={name}
          className="fixed top-1/2 left-1/2 z-50 w-96 max-w-[calc(100vw-2rem)] -translate-x-1/2 -translate-y-1/2 rounded-lg border bg-popover p-4 text-popover-foreground shadow-lg"
        >
          <div className="mb-3 flex items-center justify-between gap-2">
            <Dialog.Title className="text-sm font-medium">{title}</Dialog.Title>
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
